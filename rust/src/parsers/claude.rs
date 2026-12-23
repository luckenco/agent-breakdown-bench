use crate::cache::{CachedClaudeAssistant, CachedClaudeFile, CachedClaudeUser};
use crate::model::{
    day_key_from_rfc3339, hash_key_128, model_key_from_parts, DayActivity, DayKey, Harness,
    SessionRecord,
};
use crate::parsers::json::{project, Object};
use crate::parsers::{
    canonical_session_stem, first_positive_number, for_each_line_bytes, has_unicode_escape,
    walk_matching_files,
};
use crate::pricing::PricingCatalog;
use memchr::memmem;
use rayon::prelude::*;
use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub fn parse_claude(
    roots: &[PathBuf],
    start_cutoff_day: DayKey,
    pricing: &PricingCatalog,
    cache: &mut HashMap<String, CachedClaudeFile>,
) -> (Vec<SessionRecord>, bool) {
    let mut seen_stems = HashSet::new();
    let mut ordered_files = Vec::new();
    for root in roots {
        for wf in walk_matching_files(root, start_cutoff_day, &[".jsonl", ".jsonl.zst"]) {
            let stem = canonical_session_stem(&wf.path);
            if seen_stems.insert(stem.clone()) {
                ordered_files.push((wf, stem));
            }
        }
    }

    let mut to_parse = Vec::new();
    for (wf, stem) in &ordered_files {
        let key = wf.path.to_string_lossy();
        let hit = cache.get(key.as_ref()).map(|c| c.stamp == wf.stamp).unwrap_or(false);
        if !hit {
            to_parse.push((wf.clone(), stem.clone()));
        }
    }

    let mut dirty = false;
    let mut failed_keys: HashSet<String> = HashSet::new();
    if !to_parse.is_empty() {
        let parsed: Vec<(String, Option<CachedClaudeFile>)> = to_parse
            .par_iter()
            .map(|(wf, stem)| {
                let res = parse_single_claude_file(&wf.path, stem, wf.stamp, pricing);
                (wf.path.to_string_lossy().into_owned(), res)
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

    let mut seen_assistant_ids: HashSet<u128> = HashSet::new();
    let mut seen_user_keys: HashSet<u128> = HashSet::new();
    let mut sessions = Vec::with_capacity(ordered_files.len());

    for (wf, _) in &ordered_files {
        let key = wf.path.to_string_lossy();
        if failed_keys.contains(key.as_ref()) {
            continue;
        }
        let Some(cf) = cache.get(key.as_ref()).filter(|c| c.stamp == wf.stamp) else {
            continue;
        };
        let Some(start_day) = cf.started_day else {
            continue;
        };
        if cf.assistant_entries.is_empty() && cf.user_entries.is_empty() {
            continue;
        }
        let fallback_model = cf
            .models
            .get(cf.fallback_model_idx as usize)
            .map(String::as_str)
            .unwrap_or("anthropic/claude");

        let mut models_used = HashSet::new();
        let mut activity_by_day: HashMap<DayKey, DayActivity> = HashMap::new();

        for a in &cf.assistant_entries {
            if !seen_assistant_ids.insert(a.msg_id_hash) {
                continue;
            }
            let Some(mk) = cf.models.get(a.model_idx as usize) else {
                continue;
            };
            models_used.insert(mk.clone());
            activity_by_day
                .entry(a.day)
                .or_default()
                .add(mk, 1, a.tokens, a.cost);
        }

        for u in &cf.user_entries {
            if !seen_user_keys.insert(u.user_key_hash) {
                continue;
            }
            models_used.insert(fallback_model.to_string());
            activity_by_day
                .entry(u.day)
                .or_default()
                .add(fallback_model, 1, 0, 0.0);
        }

        if activity_by_day.is_empty() {
            continue;
        }
        sessions.push(SessionRecord {
            harness: Harness::Claude,
            start_day,
            models_used,
            activity_by_day,
        });
    }

    (sessions, dirty)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeEntry {
    #[serde(rename = "type")]
    kind: Value,
    #[serde(rename = "isMeta")]
    is_meta: Value,
    uuid: Value,
    timestamp: Value,
    message: Object<ClaudeMessage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeMessage {
    id: Value,
    model: Value,
    usage: Value,
    #[serde(rename = "content", deserialize_with = "has_text")]
    has_text: bool,
}

// User messages may be plain strings or arrays interleaving text and large
// tool results. Only the part type matters, not the text or tool payload.
fn has_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    #[derive(Default, Deserialize)]
    struct Part {
        #[serde(rename = "type", default)]
        kind: Value,
    }

    struct Content;
    impl<'de> Visitor<'de> for Content {
        type Value = bool;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("message content")
        }

        fn visit_str<E>(self, text: &str) -> Result<bool, E> {
            Ok(!text.trim().is_empty())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
            while let Some(Object(part)) = seq.next_element::<Object<Part>>()? {
                if part.is_some_and(|p| p.kind == "text") {
                    while seq.next_element::<IgnoredAny>()?.is_some() {}
                    return Ok(true);
                }
            }
            Ok(false)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(false)
        }

        fn visit_unit<E>(self) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_bool<E>(self, _: bool) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_i64<E>(self, _: i64) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_u64<E>(self, _: u64) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_f64<E>(self, _: f64) -> Result<bool, E> {
            Ok(false)
        }
    }

    deserializer.deserialize_any(Content)
}

fn parse_single_claude_file(
    path: &Path,
    stem: &str,
    stamp: crate::cache::FileStamp,
    pricing: &PricingCatalog,
) -> Option<CachedClaudeFile> {
    let f_user = memmem::Finder::new(b"\"user\"");
    let f_usage = memmem::Finder::new(b"\"usage\"");
    let f_ts = memmem::Finder::new(b"\"timestamp\"");

    let mut started_day: Option<DayKey> = None;
    let mut model_map: HashMap<String, u16> = HashMap::new();
    let mut models: Vec<String> = Vec::new();
    let mut intern = |mk: &str| -> u16 {
        if let Some(&idx) = model_map.get(mk) {
            return idx;
        }
        let idx = models.len().min(u16::MAX as usize) as u16;
        if (idx as usize) == models.len() {
            model_map.insert(mk.to_string(), idx);
            models.push(mk.to_string());
        }
        idx
    };

    let mut first_model_idx: Option<u16> = None;
    let mut assistant_map: HashMap<u128, CachedClaudeAssistant> = HashMap::new();
    let mut assistant_order: Vec<u128> = Vec::new();
    let mut user_entries: Vec<CachedClaudeUser> = Vec::new();
    let mut file_seen_user: HashSet<u128> = HashSet::new();

    let read_res = for_each_line_bytes(path, |line| {
        if f_user.find(line).is_none()
            && f_usage.find(line).is_none()
            && (started_day.is_some() || f_ts.find(line).is_none())
            && !has_unicode_escape(line)
        {
            return;
        }

        let Some(obj) = project::<ClaudeEntry>(line) else {
            return;
        };

        let valid_day = obj.timestamp.as_str().and_then(day_key_from_rfc3339);
        if started_day.is_none() {
            if let Some(d) = valid_day {
                started_day = Some(d);
            }
        }

        let Some(msg) = obj.message.0 else {
            return;
        };
        if obj.kind == "user" && obj.is_meta.as_bool() != Some(true) && msg.has_text {
            let u_key = if let Some(uuid) = obj.uuid.as_str() {
                hash_key_128(uuid.as_bytes())
            } else {
                let ts = obj.timestamp.as_str().unwrap_or("undefined");
                let mut buf = String::with_capacity(stem.len() + 1 + ts.len());
                buf.push_str(stem);
                buf.push(':');
                buf.push_str(ts);
                hash_key_128(buf.as_bytes())
            };
            if file_seen_user.insert(u_key) {
                user_entries.push(CachedClaudeUser {
                    user_key_hash: u_key,
                    day: valid_day.or(started_day).unwrap_or(0),
                });
            }
            return;
        }

        let Some(u) = msg.usage.as_object() else {
            return;
        };
        let raw_model = msg.model.as_str().map(str::trim).unwrap_or("");
        if raw_model.is_empty() || raw_model == "<synthetic>" {
            return;
        }
        let mk = model_key_from_parts(Some("anthropic"), Some(raw_model))
            .unwrap_or_else(|| "anthropic/claude".to_string());
        let model_idx = intern(&mk);
        if first_model_idx.is_none() {
            first_model_idx = Some(model_idx);
        }

        let in_tok = first_positive_number(&[u.get("input_tokens")]);
        let cw_tok = first_positive_number(&[u.get("cache_creation_input_tokens")]);
        let cr_tok = first_positive_number(&[u.get("cache_read_input_tokens")]);
        let out_tok = first_positive_number(&[u.get("output_tokens")]);
        let tok = in_tok + cw_tok + cr_tok + out_tok;
        let cost = pricing.estimate_api_cost(&mk, in_tok, cr_tok, cw_tok, out_tok, true);

        let msg_id_hash = if let Some(mid) = msg.id.as_str() {
            hash_key_128(mid.as_bytes())
        } else {
            let fallback = format!("{}:{}", stem, assistant_map.len());
            hash_key_128(fallback.as_bytes())
        };

        let entry = CachedClaudeAssistant {
            msg_id_hash,
            day: valid_day.or(started_day).unwrap_or(0),
            model_idx,
            tokens: tok.round() as u64,
            cost,
        };
        if !assistant_map.contains_key(&msg_id_hash) {
            assistant_order.push(msg_id_hash);
        }
        // Last write wins within a file (matches streaming partial -> final usage updates).
        assistant_map.insert(msg_id_hash, entry);
    });

    let fallback_model_idx = first_model_idx.unwrap_or_else(|| intern("anthropic/claude"));
    let start_fallback = started_day.unwrap_or(0);
    let assistant_entries: Vec<CachedClaudeAssistant> = assistant_order
        .into_iter()
        .filter_map(|id| {
            let mut e = assistant_map.remove(&id)?;
            if e.day == 0 {
                e.day = start_fallback;
            }
            Some(e)
        })
        .collect();
    let user_entries: Vec<CachedClaudeUser> = user_entries
        .into_iter()
        .map(|mut u| {
            if u.day == 0 {
                u.day = start_fallback;
            }
            u
        })
        .collect();

    read_res.ok()?;

    Some(CachedClaudeFile {
        stamp,
        started_day,
        models,
        fallback_model_idx,
        assistant_entries,
        user_entries,
    })
}
