use crate::cache::{CachedPiEvent, CachedPiFile};
use crate::model::{
    day_key_from_rfc3339, hash_key_128, model_key_from_parts, DayActivity, DayKey, Harness,
    SessionRecord,
};
use crate::parsers::json::{project, Object};
use crate::parsers::{
    canonical_session_stem, first_positive_number, for_each_line_bytes, has_unicode_escape,
    parse_json_value_date, walk_matching_files,
};
use crate::pricing::PricingCatalog;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use memchr::memmem;
use rayon::prelude::*;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub fn parse_pi_family(
    harness: Harness,
    roots: &[PathBuf],
    start_cutoff_day: DayKey,
    pricing: &PricingCatalog,
    cache: &mut HashMap<String, CachedPiFile>,
) -> (Vec<SessionRecord>, bool) {
    let mut seen_stems = HashSet::new();
    let mut ordered_files = Vec::new();
    for root in roots {
        for wf in walk_matching_files(root, start_cutoff_day, &[".jsonl", ".jsonl.zst"]) {
            let stem = canonical_session_stem(&wf.path);
            if seen_stems.insert(stem) {
                ordered_files.push(wf);
            }
        }
    }

    let mut to_parse = Vec::new();
    for wf in &ordered_files {
        let key = wf.path.to_string_lossy();
        let hit = cache
            .get(key.as_ref())
            .map(|c| c.stamp == wf.stamp)
            .unwrap_or(false);
        if !hit {
            to_parse.push(wf.clone());
        }
    }

    let mut dirty = false;
    let mut failed_keys: HashSet<String> = HashSet::new();
    if !to_parse.is_empty() {
        let parsed: Vec<(String, Option<CachedPiFile>)> = to_parse
            .par_iter()
            .map(|wf| {
                let res = parse_single_pi_file(harness, &wf.path, wf.stamp, pricing).map(|(cf, _)| cf);
                (wf.path.to_string_lossy().into_owned(), res)
            })
            .collect();
        for (k, v) in parsed {
            if let Some(cf) = v {
                cache.insert(k, cf);
                dirty = true;
            } else {
                // Evict stale entry and never replay obsolete data on failed reparse.
                if cache.remove(&k).is_some() {
                    dirty = true;
                }
                failed_keys.insert(k);
            }
        }
    }

    let mut seen_entries: HashSet<u128> = HashSet::new();
    let mut sessions = Vec::with_capacity(ordered_files.len());

    for wf in &ordered_files {
        let key = wf.path.to_string_lossy();
        if failed_keys.contains(key.as_ref()) {
            continue;
        }
        let Some(cf) = cache.get(key.as_ref()).filter(|c| c.stamp == wf.stamp) else {
            continue;
        };
        // Replay identity-only hashes (non-event lines and undated files) so cross-file dedup matches JS.
        for &h in &cf.seen_only_hashes {
            seen_entries.insert(h);
        }
        let Some(start_day) = cf.started_day else {
            // Still record event head identities from undated files before skipping output.
            for ev in &cf.events {
                if !ev.is_child && ev.entry_hash != 0 {
                    seen_entries.insert(ev.entry_hash);
                }
            }
            continue;
        };

        let mut models_used = HashSet::new();
        for &idx in &cf.model_change_models {
            if let Some(m) = cf.models.get(idx as usize) {
                models_used.insert(m.clone());
            }
        }
        let mut activity_by_day: HashMap<DayKey, DayActivity> = HashMap::new();
        let mut skip_children = false;

        for ev in &cf.events {
            if ev.is_child {
                if skip_children {
                    continue;
                }
            } else if ev.entry_hash != 0 {
                skip_children = !seen_entries.insert(ev.entry_hash);
                if skip_children {
                    continue;
                }
            } else {
                skip_children = false;
            }
            let Some(mk) = cf.models.get(ev.model_idx as usize) else {
                continue;
            };
            models_used.insert(mk.clone());
            if ev.msgs == 0 && ev.tokens == 0 && ev.cost == 0.0 {
                continue;
            }
            if ev.day > 0 {
                activity_by_day.entry(ev.day).or_default().add(
                    mk,
                    ev.msgs as u64,
                    ev.tokens,
                    ev.cost,
                );
            }
        }

        sessions.push(SessionRecord {
            harness,
            start_day,
            models_used,
            activity_by_day,
        });
    }

    (sessions, dirty)
}

fn parse_pi_filename_day(path: &Path) -> Option<DayKey> {
    let name = path.file_name()?.to_str()?;
    if name.len() < 25 || name.as_bytes()[24] != b'_' || name.as_bytes()[23] != b'Z' {
        return None;
    }
    let y: i32 = name.get(0..4)?.parse().ok()?;
    let m: u32 = name.get(5..7)?.parse().ok()?;
    let d: u32 = name.get(8..10)?.parse().ok()?;
    if name.as_bytes()[4] != b'-' || name.as_bytes()[7] != b'-' || name.as_bytes()[10] != b'T' {
        return None;
    }
    let hh: u32 = name.get(11..13)?.parse().ok()?;
    let mm: u32 = name.get(14..16)?.parse().ok()?;
    let ss: u32 = name.get(17..19)?.parse().ok()?;
    let ms: u32 = name.get(20..23)?.parse().ok()?;
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    let time = NaiveTime::from_hms_milli_opt(hh, mm, ss, ms)?;
    let dt_utc = Utc.from_utc_datetime(&NaiveDateTime::new(date, time));
    let local = dt_utc.with_timezone(&chrono::Local);
    Some(crate::model::day_key_from_date(local.date_naive()))
}

struct ModelInterner {
    map: HashMap<String, u16>,
    list: Vec<String>,
}

impl ModelInterner {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            list: Vec::new(),
        }
    }

    fn intern(&mut self, model: &str) -> u16 {
        if let Some(&idx) = self.map.get(model) {
            return idx;
        }
        let idx = self.list.len().min(u16::MAX as usize) as u16;
        if (idx as usize) == self.list.len() {
            self.map.insert(model.to_string(), idx);
            self.list.push(model.to_string());
        }
        idx
    }
}

// Keep flexible scalar and usage fields, but never materialize message.content,
// tool output, or unrelated details. Only subagent results need nested records.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PiEntry {
    #[serde(rename = "type")]
    kind: Value,
    id: Value,
    timestamp: Value,
    provider: Value,
    model: Value,
    model_id: Value,
    usage: Value,
    message: Object<PiMessage>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PiMessage {
    role: Value,
    tool_name: Value,
    timestamp: Value,
    provider: Value,
    model: Value,
    model_id: Value,
    usage: Value,
    details: Object<ToolDetails>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ToolDetails {
    results: Value,
}

impl PiEntry {
    fn meta(&self) -> PiEntryMeta<'_> {
        let msg = self.message.0.as_ref();
        PiEntryMeta {
            provider: nullish(Some(&self.provider), msg.map(|m| &m.provider)).and_then(Value::as_str),
            model: nullish(Some(&self.model), msg.map(|m| &m.model)).and_then(Value::as_str),
            model_id: nullish(Some(&self.model_id), msg.map(|m| &m.model_id)).and_then(Value::as_str),
            usage: nullish(Some(&self.usage), msg.map(|m| &m.usage)).and_then(Value::as_object),
        }
    }

    fn day(&self, fallback: Option<DayKey>) -> Option<DayKey> {
        parse_json_value_date(self.message.0.as_ref().map(|m| &m.timestamp))
            .or_else(|| parse_json_value_date(Some(&self.timestamp)))
            .or(fallback)
    }
}

struct PiEntryMeta<'a> {
    provider: Option<&'a str>,
    model: Option<&'a str>,
    model_id: Option<&'a str>,
    usage: Option<&'a Map<String, Value>>,
}

/// Nullish coalescing (`??`) matching JS: skips `None` AND `Some(Value::Null)`.
#[inline]
fn nullish<'a>(primary: Option<&'a Value>, fallback: Option<&'a Value>) -> Option<&'a Value> {
    match primary {
        Some(v) if !v.is_null() => Some(v),
        _ => fallback.filter(|v| !v.is_null()),
    }
}

fn extract_provider_model_usage<'a>(obj: &'a Map<String, Value>) -> PiEntryMeta<'a> {
    let msg = obj.get("message").and_then(Value::as_object);
    let provider = nullish(
        obj.get("provider"),
        msg.and_then(|m| m.get("provider")),
    )
    .and_then(Value::as_str);
    let model = nullish(obj.get("model"), msg.and_then(|m| m.get("model"))).and_then(Value::as_str);
    let model_id = nullish(
        obj.get("modelId"),
        msg.and_then(|m| m.get("modelId")),
    )
    .and_then(Value::as_str);
    let usage = nullish(obj.get("usage"), msg.and_then(|m| m.get("usage"))).and_then(Value::as_object);
    PiEntryMeta {
        provider,
        model,
        model_id,
        usage,
    }
}

fn extract_entry_day(obj: &Map<String, Value>, fallback: Option<DayKey>) -> Option<DayKey> {
    let msg = obj.get("message").and_then(Value::as_object);
    if let Some(dk) = parse_json_value_date(msg.and_then(|m| m.get("timestamp"))) {
        return Some(dk);
    }
    if let Some(dk) = parse_json_value_date(obj.get("timestamp")) {
        return Some(dk);
    }
    fallback
}

fn extract_pi_tokens(usage: Option<&Map<String, Value>>) -> f64 {
    let Some(u) = usage else {
        return 0.0;
    };
    let token_obj = u.get("tokens").and_then(Value::as_object);
    let total = first_positive_number(&[
        u.get("totalTokens"),
        u.get("total_tokens"),
        u.get("tokens"),
        u.get("tokenCount"),
        u.get("token_count"),
        token_obj.and_then(|t| t.get("total")),
        token_obj.and_then(|t| t.get("totalTokens")),
        token_obj.and_then(|t| t.get("total_tokens")),
    ]);
    if total > 0.0 {
        return total;
    }
    first_positive_number(&[
        u.get("input"),
        u.get("promptTokens"),
        u.get("prompt_tokens"),
        u.get("inputTokens"),
        u.get("input_tokens"),
    ]) + first_positive_number(&[
        u.get("output"),
        u.get("completionTokens"),
        u.get("completion_tokens"),
        u.get("outputTokens"),
        u.get("output_tokens"),
    ]) + first_positive_number(&[u.get("cacheRead")])
        + first_positive_number(&[u.get("cacheWrite")])
}

fn extract_pi_cost(
    usage: Option<&Map<String, Value>>,
    model_key: &str,
    pricing: &PricingCatalog,
) -> f64 {
    let Some(u) = usage else {
        return 0.0;
    };
    let cost_obj = u.get("cost").and_then(Value::as_object);
    let recorded = first_positive_number(&[u.get("cost"), cost_obj.and_then(|c| c.get("total"))]);
    if recorded > 0.0 {
        return recorded;
    }
    let inp = first_positive_number(&[
        u.get("input"),
        u.get("promptTokens"),
        u.get("prompt_tokens"),
        u.get("inputTokens"),
        u.get("input_tokens"),
    ]);
    let out = first_positive_number(&[
        u.get("output"),
        u.get("completionTokens"),
        u.get("completion_tokens"),
        u.get("outputTokens"),
        u.get("output_tokens"),
    ]);
    let cr = first_positive_number(&[u.get("cacheRead")]);
    let cw = first_positive_number(&[u.get("cacheWrite")]);
    if inp + out + cr + cw <= 0.0 {
        return 0.0;
    }
    pricing.estimate_api_cost(model_key, inp, cr, cw, out, true)
}

fn record_list<'a>(obj: &'a Map<String, Value>, key: &str) -> Vec<&'a Map<String, Value>> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn push_pi_event(
    events: &mut Vec<CachedPiEvent>,
    interner: &mut ModelInterner,
    entry_hash: u128,
    is_child: bool,
    day: Option<DayKey>,
    mk: &str,
    msgs: u32,
    tokens: f64,
    cost: f64,
) {
    let model_idx = interner.intern(mk);
    events.push(CachedPiEvent {
        entry_hash,
        is_child,
        day: day.unwrap_or(0),
        model_idx,
        msgs,
        tokens: if tokens.is_finite() && tokens > 0.0 {
            tokens.round() as u64
        } else {
            0
        },
        cost: if cost.is_finite() && cost > 0.0 {
            cost
        } else {
            0.0
        },
    });
}

fn parse_single_pi_file(
    harness: Harness,
    path: &Path,
    stamp: crate::cache::FileStamp,
    pricing: &PricingCatalog,
) -> Option<(CachedPiFile, bool)> {
    let f_msg = memmem::Finder::new(b"\"message\"");
    let f_usage = memmem::Finder::new(b"\"usage\"");
    let f_mc = memmem::Finder::new(b"\"model_change\"");
    let f_sess = memmem::Finder::new(b"\"session\"");
    let f_id = memmem::Finder::new(b"\"id\"");
    let f_ts = memmem::Finder::new(b"\"timestamp\"");

    let mut started_day = parse_pi_filename_day(path);
    let mut current_model: Option<String> = None;
    let mut interner = ModelInterner::new();
    let mut model_change_models = Vec::new();
    let mut seen_only_hashes: Vec<u128> = Vec::new();
    let mut events: Vec<CachedPiEvent> = Vec::new();
    let mut file_seen_entries: HashSet<u128> = HashSet::new();
    let unknown_harness = format!("{}/unknown", harness.as_str());
    let harness_prefix = harness.as_str();

    let read_res = for_each_line_bytes(path, |line| {
        let maybe_event = f_msg.find(line).is_some()
            || f_usage.find(line).is_some()
            || f_mc.find(line).is_some()
            || (started_day.is_none() && f_sess.find(line).is_some());
        let maybe_identity = f_id.find(line).is_some() && f_ts.find(line).is_some();
        if !maybe_event && !maybe_identity && !has_unicode_escape(line) {
            return;
        }

        let Some(obj) = project::<PiEntry>(line) else {
            return;
        };

        let typ = obj.kind.as_str();
        if started_day.is_none() && typ == Some("session") {
            if let Some(ts) = obj.timestamp.as_str() {
                if let Some(dk) = day_key_from_rfc3339(ts) {
                    started_day = Some(dk);
                }
            }
            return;
        }
        if typ == Some("model_change") {
            let p = obj.provider.as_str();
            let mid = obj.model_id.as_str();
            if let Some(mk) = model_key_from_parts(p, mid) {
                let idx = interner.intern(&mk);
                model_change_models.push(idx);
                current_model = Some(mk);
            }
            return;
        }

        let mut entry_hash = 0_u128;
        if let (Some(id), Some(ts)) = (obj.id.as_str(), obj.timestamp.as_str()) {
            let mut key_buf =
                String::with_capacity(harness_prefix.len() + 2 + id.len() + ts.len());
            key_buf.push_str(harness_prefix);
            key_buf.push(':');
            key_buf.push_str(id);
            key_buf.push('/');
            key_buf.push_str(ts);
            entry_hash = hash_key_128(key_buf.as_bytes());
            if !file_seen_entries.insert(entry_hash) {
                return;
            }
        }

        let meta = obj.meta();
        if typ != Some("message") {
            if meta.usage.is_none() {
                if entry_hash != 0 {
                    seen_only_hashes.push(entry_hash);
                }
                return;
            }
            let mk = model_key_from_parts(meta.provider, meta.model.or(meta.model_id))
                .or_else(|| current_model.clone())
                .unwrap_or_else(|| unknown_harness.clone());
            let tok = extract_pi_tokens(meta.usage);
            let cost = extract_pi_cost(meta.usage, &mk, pricing);
            let day = obj.day(started_day);
            push_pi_event(
                &mut events,
                &mut interner,
                entry_hash,
                false,
                day,
                &mk,
                0,
                tok,
                cost,
            );
            return;
        }

        let parent_mk = model_key_from_parts(meta.provider, meta.model)
            .or_else(|| model_key_from_parts(meta.provider, meta.model_id))
            .or_else(|| current_model.clone())
            .unwrap_or_else(|| unknown_harness.clone());
        let fallback_day = obj.day(started_day);
        let details = obj
            .message
            .0
            .as_ref()
            .filter(|m| m.role == "toolResult" && m.tool_name == "subagent")
            .and_then(|m| m.details.0.as_ref());
        let Some(details) = details else {
            push_pi_event(
                &mut events,
                &mut interner,
                entry_hash,
                false,
                fallback_day,
                &parent_mk,
                1,
                extract_pi_tokens(meta.usage),
                extract_pi_cost(meta.usage, &parent_mk, pricing),
            );
            return;
        };
        push_pi_event(
            &mut events,
            &mut interner,
            entry_hash,
            false,
            fallback_day,
            &parent_mk,
            1,
            0.0,
            0.0,
        );

        let mut child_tokens = 0.0_f64;
        let mut child_cost = 0.0_f64;
        if let Some(results) = details.results.as_array() {
            for child in results.iter().filter_map(Value::as_object) {
                let cmeta = extract_provider_model_usage(child);
                let cmk = model_key_from_parts(cmeta.provider, cmeta.model.or(cmeta.model_id))
                    .unwrap_or_else(|| "subagent/unknown".to_string());
                let mut detailed_tok = 0.0_f64;
                let mut detailed_cost = 0.0_f64;

                for cmsg in record_list(child, "messages") {
                    let mmeta = extract_provider_model_usage(cmsg);
                    let mmk = model_key_from_parts(mmeta.provider, mmeta.model)
                        .or_else(|| model_key_from_parts(mmeta.provider, mmeta.model_id))
                        .unwrap_or_else(|| cmk.clone());
                    let mt = extract_pi_tokens(mmeta.usage);
                    let mc = extract_pi_cost(mmeta.usage, &mmk, pricing);
                    let md = extract_entry_day(cmsg, fallback_day.or(started_day));
                    push_pi_event(
                        &mut events,
                        &mut interner,
                        entry_hash,
                        true,
                        md,
                        &mmk,
                        1,
                        mt,
                        mc,
                    );
                    detailed_tok += mt;
                    detailed_cost += extract_pi_cost(mmeta.usage, &cmk, pricing);
                }

                for cu in record_list(child, "usageEntries") {
                    let umeta = extract_provider_model_usage(cu);
                    if umeta.usage.is_none() {
                        continue;
                    }
                    let umk =
                        model_key_from_parts(umeta.provider, umeta.model.or(umeta.model_id))
                            .unwrap_or_else(|| cmk.clone());
                    let ut = extract_pi_tokens(umeta.usage);
                    let uc = extract_pi_cost(umeta.usage, &umk, pricing);
                    let ud = extract_entry_day(cu, fallback_day.or(started_day));
                    push_pi_event(
                        &mut events,
                        &mut interner,
                        entry_hash,
                        true,
                        ud,
                        &umk,
                        0,
                        ut,
                        uc,
                    );
                    detailed_tok += ut;
                    detailed_cost += extract_pi_cost(umeta.usage, &cmk, pricing);
                }

                let miss_tok = (extract_pi_tokens(cmeta.usage) - detailed_tok).max(0.0);
                let miss_cost =
                    (extract_pi_cost(cmeta.usage, &cmk, pricing) - detailed_cost).max(0.0);
                if miss_tok > 0.0 || miss_cost > 1e-12 {
                    let cd = extract_entry_day(child, fallback_day.or(started_day));
                    push_pi_event(
                        &mut events,
                        &mut interner,
                        entry_hash,
                        true,
                        cd,
                        &cmk,
                        0,
                        miss_tok,
                        miss_cost,
                    );
                }
                child_tokens += detailed_tok + miss_tok;
                child_cost += detailed_cost + miss_cost;
            }
        }

        let miss_tok = (extract_pi_tokens(meta.usage) - child_tokens).max(0.0);
        let cm_ref = current_model.as_deref().unwrap_or("");
        let miss_cost = (extract_pi_cost(meta.usage, cm_ref, pricing) - child_cost).max(0.0);
        if miss_tok > 0.0 || miss_cost > 1e-12 {
            push_pi_event(
                &mut events,
                &mut interner,
                entry_hash,
                true,
                fallback_day,
                "subagent/unknown",
                0,
                miss_tok,
                miss_cost,
            );
        }
    });

    if read_res.is_err() {
        return None;
    }

    Some((
        CachedPiFile {
            stamp,
            started_day,
            models: interner.list,
            model_change_models,
            seen_only_hashes,
            events,
        },
        true,
    ))
}
