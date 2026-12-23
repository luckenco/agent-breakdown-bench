use crate::cache::CachedSessionFile;
use crate::model::{day_key_from_rfc3339, DayActivity, DayKey, Harness, SessionRecord};
use crate::parsers::{file_stamp, for_each_line_bytes, has_unicode_escape, stamp_day_key};
use crate::pricing::PricingCatalog;
use memchr::memmem;
use rayon::prelude::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub fn parse_antigravity(
    roots: &[PathBuf],
    start_cutoff_day: DayKey,
    pricing: &PricingCatalog,
    cache: &mut HashMap<String, CachedSessionFile>,
) -> (Vec<SessionRecord>, bool) {
    let mut seen_convs = HashSet::new();
    let mut ordered = Vec::new();

    for root in roots {
        let Ok(dirs) = fs::read_dir(root) else {
            continue;
        };
        let mut dir_entries: Vec<(String, PathBuf)> = dirs
            .flatten()
            .filter_map(|ent| {
                let ft = ent.file_type().ok()?;
                if !ft.is_dir() {
                    return None;
                }
                let name = ent.file_name().into_string().ok()?;
                Some((name, ent.path()))
            })
            .collect();
        dir_entries.sort_by(|a, b| a.0.cmp(&b.0));

        for (conv_id, conv_dir) in dir_entries {
            // Prefer compact transcript.jsonl when transcript_full.jsonl is absent or not newer
            // (verified 100% identical usage fields on 670/670 conversations, ~54% smaller on disk),
            // guarding against stale/truncated compact transcripts.
            let logs_dir = conv_dir.join(".system_generated/logs");
            let compact = logs_dir.join("transcript.jsonl");
            let full = logs_dir.join("transcript_full.jsonl");
            let zst_full = conv_dir.join("transcript_full.jsonl.zst");
            let plain_full = conv_dir.join("transcript_full.jsonl");

            let chosen = match (file_stamp(&compact), file_stamp(&full)) {
                (Some(cs), Some(fs)) if cs.size > 0 && cs.mtime_nanos.saturating_add(2_000_000_000) >= fs.mtime_nanos => {
                    Some((compact, cs))
                }
                (_, Some(fs)) => Some((full, fs)),
                (Some(cs), None) if cs.size > 0 => Some((compact, cs)),
                _ => file_stamp(&zst_full)
                    .map(|s| (zst_full, s))
                    .or_else(|| file_stamp(&plain_full).map(|s| (plain_full, s))),
            };

            if let Some((cand, stamp)) = chosen {
                if let Some(dk) = stamp_day_key(stamp) {
                    if dk >= start_cutoff_day && seen_convs.insert(conv_id.clone()) {
                        ordered.push((cand, stamp));
                    }
                }
            }
        }
    }

    let mut to_parse = Vec::new();
    for (path, stamp) in &ordered {
        let key = path.to_string_lossy();
        let hit = cache.get(key.as_ref()).map(|c| c.stamp == *stamp).unwrap_or(false);
        if !hit {
            to_parse.push((path.clone(), *stamp));
        }
    }

    let mut dirty = false;
    let mut failed_keys: HashSet<String> = HashSet::new();
    if !to_parse.is_empty() {
        let parsed: Vec<(String, Option<CachedSessionFile>)> = to_parse
            .par_iter()
            .map(|(path, stamp)| {
                let res = parse_single_antigravity_file(path, pricing).map(|session| {
                    CachedSessionFile {
                        stamp: *stamp,
                        session,
                    }
                });
                (path.to_string_lossy().into_owned(), res)
            })
            .collect();
        for (k, v) in parsed {
            if let Some(cf) = v {
                cache.insert(k, cf);
                dirty = true;
            } else {
                if cache.remove(&k).is_some() {
                    dirty = true;
                }
                failed_keys.insert(k);
            }
        }
    }

    let mut sessions = Vec::with_capacity(ordered.len());
    for (path, stamp) in &ordered {
        let key = path.to_string_lossy();
        if failed_keys.contains(key.as_ref()) {
            continue;
        }
        if let Some(CachedSessionFile {
            stamp: cached_stamp,
            session: Some(s),
        }) = cache.get(key.as_ref())
        {
            if cached_stamp == stamp {
                sessions.push(s.clone());
            }
        }
    }

    (sessions, dirty)
}

struct RawTurn {
    day: Option<DayKey>,
    model: Option<String>,
    in_tok: f64,
    cache_tok: f64,
    out_tok: f64,
    tok: f64,
}

/// Returns `None` on I/O or decompression error (never cache failures);
/// returns `Some(None)` for a validly read transcript with no messages/timestamps.
fn parse_single_antigravity_file(
    path: &Path,
    pricing: &PricingCatalog,
) -> Option<Option<SessionRecord>> {
    let f_user = memmem::Finder::new(b"USER_INPUT");
    let f_plan = memmem::Finder::new(b"PLANNER_RESPONSE");
    let f_in = memmem::Finder::new(b"\"input_tokens\"");
    let f_cr = memmem::Finder::new(b"\"cache_read_tokens\"");
    let f_out = memmem::Finder::new(b"\"output_tokens\"");
    let f_model = memmem::Finder::new(b"\"model\"");
    let f_created = memmem::Finder::new(b"\"created_at\"");

    let mut started_day: Option<DayKey> = None;
    let mut last_model: Option<String> = None;
    let mut raw_turns: Vec<RawTurn> = Vec::new();

    let read_res = for_each_line_bytes(path, |line| {
        let relevant = f_user.find(line).is_some()
            || f_plan.find(line).is_some()
            || f_in.find(line).is_some()
            || f_cr.find(line).is_some()
            || f_out.find(line).is_some()
            || f_model.find(line).is_some()
            || (started_day.is_none() && f_created.find(line).is_some())
            || has_unicode_escape(line);
        if !relevant {
            return;
        }

        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(line) else {
            return;
        };

        let day = obj
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(day_key_from_rfc3339);
        if started_day.is_none() {
            if let Some(d) = day {
                started_day = Some(d);
            }
        }

        let raw_model = obj
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("antigravity/{s}"));
        if let Some(ref m) = raw_model {
            last_model = Some(m.clone());
        }

        let in_tok = obj
            .get("input_tokens")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let cache_tok = obj
            .get("cache_read_tokens")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let out_tok = obj
            .get("output_tokens")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let tok = in_tok + cache_tok + out_tok;
        let typ = obj.get("type").and_then(Value::as_str);
        let is_msg = typ == Some("USER_INPUT") || typ == Some("PLANNER_RESPONSE") || tok > 0.0;
        if !is_msg {
            return;
        }

        raw_turns.push(RawTurn {
            day,
            model: raw_model,
            in_tok,
            cache_tok,
            out_tok,
            tok,
        });
    });

    read_res.ok()?;
    let Some(start_day) = started_day else {
        return Some(None);
    };
    if raw_turns.is_empty() {
        return Some(None);
    }

    let fallback_model = last_model.unwrap_or_else(|| "antigravity/unknown".to_string());
    let mut models_used = HashSet::new();
    let mut activity_by_day: HashMap<DayKey, DayActivity> = HashMap::new();

    for turn in raw_turns {
        let mk = turn.model.as_deref().unwrap_or(&fallback_model);
        models_used.insert(mk.to_string());
        let cost = if turn.tok > 0.0 {
            pricing.estimate_api_cost(mk, turn.in_tok, turn.cache_tok, 0.0, turn.out_tok, true)
        } else {
            0.0
        };
        let d = turn.day.unwrap_or(start_day);
        activity_by_day
            .entry(d)
            .or_default()
            .add(mk, 1, turn.tok.round() as u64, cost);
    }

    Some(Some(SessionRecord {
        harness: Harness::Antigravity,
        start_day,
        models_used,
        activity_by_day,
    }))
}
