use crate::cache::{
    CachedCodexDb, CachedCodexHistory, CachedCodexRollout, CachedCodexThread, DbStamp,
};
use crate::model::{
    day_key_from_epoch_ms, model_key_from_parts, DayKey, Harness, SessionRecord,
};
use crate::parsers::json::{project, Object};
use crate::parsers::{
    first_positive_number, for_each_line_bytes, has_unicode_escape, open_sqlite_readonly, ScanStatus,
    WalkedFile,
};
use crate::pricing::{traces_root, PricingCatalog};
use memchr::memmem;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Remember the requested path as well as the chosen leaf. A newly created
/// plain file overrides a compressed copy, even if the latter hasn't changed.
#[derive(Serialize, Deserialize)]
pub struct RolloutSource {
    requested: String,
    resolved: Option<WalkedFile>,
}

pub fn rollouts_match(sources: &[RolloutSource], traces: &Path) -> bool {
    sources.par_iter().all(|source| {
        resolve_codex_rollout_file(&source.requested, traces) == source.resolved
    })
}

pub fn parse_codex(
    start_cutoff_day: DayKey,
    dbs: &[(PathBuf, DbStamp)],
    histories: &[WalkedFile],
    pricing: &PricingCatalog,
    db_cache: &mut HashMap<String, CachedCodexDb>,
    history_cache: &mut HashMap<String, CachedCodexHistory>,
    rollout_cache: &mut HashMap<String, CachedCodexRollout>,
    thread_splits_cache: &mut HashMap<String, [f64; 5]>,
) -> (Vec<SessionRecord>, ScanStatus, Vec<RolloutSource>) {
    let mut dirty = false;
    let mut failed = false;
    let traces = traces_root();

    let mut threads_by_id: HashMap<String, CachedCodexThread> = HashMap::new();
    for (db_path, stamp) in dbs {
        let stamp = *stamp;
        let key = db_path.to_string_lossy().into_owned();
        let threads = if let Some(hit) = db_cache.get(&key).filter(|c| c.stamp == stamp) {
            hit.threads.clone()
        } else if let Some(loaded) = read_codex_sqlite_threads(db_path) {
            db_cache.insert(
                key,
                CachedCodexDb {
                    stamp,
                    threads: loaded.clone(),
                },
            );
            dirty = true;
            loaded
        } else {
            failed = true;
            continue;
        };

        for t in threads {
            let replace = match threads_by_id.get(&t.id) {
                None => true,
                Some(prev) => t.tokens_used >= prev.tokens_used,
            };
            if replace {
                threads_by_id.insert(t.id.clone(), t);
            }
        }
    }

    let mut prompts_by_session: HashMap<String, Vec<i64>> = HashMap::new();
    let mut seen_prompts: HashSet<(String, u64)> = HashSet::new();
    for WalkedFile { path: hp, stamp } in histories {
        let stamp = *stamp;
        let key = hp.to_string_lossy().into_owned();
        let prompts = if let Some(hit) = history_cache.get(&key).filter(|c| c.stamp == stamp) {
            hit.prompts.clone()
        } else if let Some(loaded) = read_codex_history(hp) {
            history_cache.insert(
                key,
                CachedCodexHistory {
                    stamp,
                    prompts: loaded.clone(),
                },
            );
            dirty = true;
            loaded
        } else {
            failed = true;
            continue;
        };

        for (sid, ms, ts_bits) in prompts {
            if seen_prompts.insert((sid.clone(), ts_bits)) {
                prompts_by_session.entry(sid).or_default().push(ms);
            }
        }
    }

    // Filter active threads matching JS logic.
    let mut active_threads: Vec<CachedCodexThread> = Vec::new();
    for (id, thread) in threads_by_id {
        let end_ms = thread.created_ms.max(thread.updated_ms);
        let end_day = day_key_from_epoch_ms(end_ms).unwrap_or(0);
        if end_day < start_cutoff_day && !prompts_by_session.contains_key(&id) {
            continue;
        }
        active_threads.push(thread);
    }
    active_threads.sort_by(|a, b| a.id.cmp(&b.id));

    // Use the very same resolution and stamp for the scan and its dependencies.
    let rollouts: Vec<_> = active_threads
        .iter_mut()
        .map(|thread| {
            let requested = if thread.tokens_used > 0.0 {
                std::mem::take(&mut thread.rollout_path)
            } else {
                String::new()
            };
            let resolved = resolve_codex_rollout_file(&requested, &traces);
            RolloutSource { requested, resolved }
        })
        .collect();
    let mut missing = Vec::new();
    let mut seen_paths = HashSet::new();
    for (thread, source) in active_threads.iter().zip(&rollouts) {
        let Some(file) = &source.resolved else { continue };
        let key = file.path.to_string_lossy();
        if !rollout_cache.get(key.as_ref()).is_some_and(|c| c.stamp == file.stamp)
            && seen_paths.insert(file.path.as_os_str())
        {
            missing.push((thread, file));
        }
    }

    let scanned: Vec<_> = missing
        .into_par_iter()
        .map(|(thread, file)| {
            let split = scan_codex_rollout_split(&file.path, thread.tokens_used);
            (thread, file, split)
        })
        .collect();
    for (thread, file, split) in scanned {
        let key = file.path.to_string_lossy();
        if let Some(split) = split {
            thread_splits_cache.insert(thread.id.clone(), split);
            rollout_cache.insert(key.into_owned(), CachedCodexRollout { stamp: file.stamp, split });
            dirty = true;
        } else {
            dirty |= rollout_cache.remove(key.as_ref()).is_some();
            failed = true;
        }
    }

    let mut sessions = Vec::with_capacity(active_threads.len());
    for (thread, source) in active_threads.into_iter().zip(&rollouts) {
        let Some(start_day) = day_key_from_epoch_ms(thread.created_ms) else {
            continue;
        };
        let split_opt = if let Some(file) = &source.resolved {
            rollout_cache
                .get(file.path.to_string_lossy().as_ref())
                .filter(|c| c.stamp == file.stamp)
                .map(|c| c.split)
        } else if thread.tokens_used > 0.0 {
            // Fall back only if no rollout file exists, never after a failed scan.
            thread_splits_cache.get(&thread.id).copied()
        } else {
            None
        };

        let thread_cost = estimate_codex_thread_cost(&thread, split_opt, pricing);
        let mut session = SessionRecord::new(Harness::Codex, start_day);
        session.note_model(&thread.model_key);

        if let Some(prompt_times) = prompts_by_session.get(&thread.id) {
            if !prompt_times.is_empty() {
                let mut per_day_counts: HashMap<DayKey, u64> = HashMap::new();
                for &ms in prompt_times {
                    if let Some(dk) = day_key_from_epoch_ms(ms) {
                        *per_day_counts.entry(dk).or_insert(0) += 1;
                    }
                }
                let total_prompts = prompt_times.len() as f64;
                for (dk, count) in per_day_counts {
                    let frac = count as f64 / total_prompts;
                    session.add(
                        dk,
                        &thread.model_key,
                        count * 2,
                        (thread.tokens_used * frac).round() as u64,
                        thread_cost * frac,
                    );
                }
            }
        } else {
            let msg_count = if thread.tokens_used > 0.0 { 2 } else { 0 };
            session.add(
                start_day,
                &thread.model_key,
                msg_count,
                thread.tokens_used.round() as u64,
                thread_cost,
            );
        }

        sessions.push(session);
    }

    (sessions, ScanStatus { dirty, failed }, rollouts)
}

fn read_codex_sqlite_threads(db_path: &Path) -> Option<Vec<CachedCodexThread>> {
    let conn = open_sqlite_readonly(db_path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, rollout_path, created_at, created_at_ms, updated_at, model_provider, model, tokens_used FROM threads",
        )
        .ok()?;
    let rows = stmt
        .query_map([], |row| {
            let id: Option<String> = row.get(0)?;
            let rollout_path: Option<String> = row.get(1)?;
            let created_at: Option<i64> = row.get(2)?;
            let created_at_ms: Option<i64> = row.get(3)?;
            let updated_at: Option<i64> = row.get(4)?;
            let model_provider: Option<String> = row.get(5)?;
            let model: Option<String> = row.get(6)?;
            let tokens_used: Option<f64> = row.get(7)?;
            Ok((
                id,
                rollout_path,
                created_at,
                created_at_ms,
                updated_at,
                model_provider,
                model,
                tokens_used,
            ))
        })
        .ok()?;

    let mut out = Vec::new();
    for item in rows {
        let (
            Some(id),
            rollout_path,
            created_at,
            created_at_ms,
            updated_at,
            model_provider,
            model,
            tokens_used,
        ) = item.ok()?
        else {
            continue;
        };
        let created_ms = match created_at_ms {
            Some(ms) if ms > 0 => ms,
            _ => match created_at {
                Some(sec) if sec > 0 => sec.checked_mul(1000)?,
                _ => continue,
            },
        };
        let updated_ms = updated_at
            .and_then(|s| s.checked_mul(1000))
            .unwrap_or(created_ms);
        let tok = tokens_used.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
        let provider = model_provider
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("openai");
        let mdl = model
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("codex");
        let model_key = model_key_from_parts(Some(provider), Some(mdl))
            .unwrap_or_else(|| "openai/codex".to_string());
        out.push(CachedCodexThread {
            id,
            rollout_path: rollout_path.unwrap_or_default(),
            created_ms,
            updated_ms,
            tokens_used: tok,
            model_key,
        });
    }
    Some(out)
}

fn read_codex_history(path: &Path) -> Option<Vec<(String, i64, u64)>> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Prompt {
        session_id: Value,
        ts: Value,
    }

    let mut out = Vec::new();
    let f_sid = memmem::Finder::new(b"\"session_id\"");
    let read_res = for_each_line_bytes(path, |line| {
        if f_sid.find(line).is_none() && !has_unicode_escape(line) {
            return;
        }
        let Some(obj) = project::<Prompt>(line) else {
            return;
        };
        let Value::String(sid) = obj.session_id else {
            return;
        };
        let Some(ts) = obj.ts.as_f64() else {
            return;
        };
        if !ts.is_finite() {
            return;
        }
        let ms = if ts > 1e12 { ts } else { ts * 1000.0 } as i64;
        out.push((sid, ms, ts.to_bits()));
    });
    read_res.ok()?;
    Some(out)
}

fn resolve_codex_rollout_file(rollout_path: &str, traces_root: &Path) -> Option<WalkedFile> {
    if rollout_path.is_empty() {
        return None;
    }
    WalkedFile::stat(PathBuf::from(rollout_path))
        .or_else(|| WalkedFile::stat(PathBuf::from(format!("{rollout_path}.zst"))))
        .or_else(|| {
            let base = Path::new(rollout_path).file_name()?.to_str()?;
            WalkedFile::stat(traces_root.join("codex/sessions").join(format!("{base}.zst")))
        })
}

fn scan_codex_rollout_split(path: &Path, expected_tokens: f64) -> Option<[f64; 5]> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Rollout {
        payload: Object<Payload>,
    }

    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Payload {
        info: Object<Info>,
    }

    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Info {
        total_token_usage: Value,
    }

    let finder = memmem::Finder::new(b"\"total_token_usage\"");
    let mut latest: Option<[f64; 5]> = None;

    let read_res = for_each_line_bytes(path, |line| {
        if finder.find(line).is_none() && !has_unicode_escape(line) {
            return;
        }
        let Some(info) = project::<Rollout>(line)
            .and_then(|r| r.payload.0)
            .and_then(|p| p.info.0)
        else {
            return;
        };
        let Some(tc) = info.total_token_usage.as_object() else {
            return;
        };
        let total = tc
            .get("total_tokens")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        if total <= 0.0 || !total.is_finite() {
            return;
        }
        let cached = first_positive_number(&[tc.get("cached_input_tokens")]);
        let cw = first_positive_number(&[tc.get("cache_write_input_tokens")]);
        let inp = first_positive_number(&[tc.get("input_tokens")]);
        let uncached = (inp - cached - cw).max(0.0);
        let output = first_positive_number(&[tc.get("output_tokens")]);
        latest = Some([total, uncached, cached, cw, output]);
    });

    read_res.ok()?;
    Some(match latest {
        Some(t) => [expected_tokens.max(t[0]), t[1], t[2], t[3], t[4]],
        None => [expected_tokens, -1.0, 0.0, 0.0, 0.0],
    })
}

fn estimate_codex_thread_cost(
    thread: &CachedCodexThread,
    split_opt: Option<[f64; 5]>,
    pricing: &PricingCatalog,
) -> f64 {
    if thread.tokens_used <= 0.0 {
        return 0.0;
    }
    if let Some(split) = split_opt {
        if split[1] >= 0.0 {
            // Note: JS passes allowTiers = false for Codex.
            return pricing.estimate_api_cost(
                &thread.model_key,
                split[1],
                split[2],
                split[3],
                split[4],
                false,
            );
        }
    }
    // Empirical fallback when rollout file has no token_count event.
    if thread.tokens_used <= 35_000.0 {
        pricing.estimate_api_cost(
            &thread.model_key,
            thread.tokens_used * 0.8,
            thread.tokens_used * 0.19,
            0.0,
            thread.tokens_used * 0.01,
            false,
        )
    } else {
        pricing.estimate_api_cost(
            &thread.model_key,
            thread.tokens_used * 0.06,
            thread.tokens_used * 0.937,
            0.0,
            thread.tokens_used * 0.003,
            false,
        )
    }
}
