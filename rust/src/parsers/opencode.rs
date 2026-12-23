use crate::cache::{CachedOpenCodeDb, DbStamp};
use crate::model::{
    day_key_from_epoch_ms, model_key_from_parts, DayActivity, DayKey, Harness, SessionRecord,
};
use crate::parsers::{db_stamp, first_positive_number, open_sqlite_readonly};
use crate::pricing::{home_dir, traces_root, PricingCatalog};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub fn parse_opencode(
    start_cutoff_day: DayKey,
    pricing: &PricingCatalog,
    cache: &mut HashMap<String, CachedOpenCodeDb>,
) -> (Vec<SessionRecord>, bool) {
    let db_paths = [
        home_dir().join(".local/share/opencode/opencode.db"),
        traces_root().join("opencode/opencode.sqlite"),
    ];

    let mut existing: Vec<(String, DbStamp, std::path::PathBuf)> = Vec::new();
    for p in db_paths {
        if let Some(stamp) = db_stamp(&p) {
            existing.push((p.to_string_lossy().into_owned(), stamp, p));
        }
    }

    if existing.is_empty() {
        return (Vec::new(), false);
    }

    let ordered_stamps: Vec<(String, DbStamp)> = existing
        .iter()
        .map(|(k, s, _)| (k.clone(), *s))
        .collect();
    let cache_key: String = ordered_stamps
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join("\0");

    let mut dirty = false;
    let sessions = if let Some(hit) = cache.get(&cache_key).filter(|c| c.stamps == ordered_stamps) {
        hit.sessions.clone()
    } else {
        let paths: Vec<&Path> = existing.iter().map(|(_, _, p)| p.as_path()).collect();
        let (loaded, all_ok) = read_opencode_db_list(&paths, pricing);
        if all_ok {
            cache.insert(
                cache_key,
                CachedOpenCodeDb {
                    stamps: ordered_stamps,
                    sessions: loaded.clone(),
                },
            );
            dirty = true;
        }
        loaded
    };

    let filtered = sessions
        .into_iter()
        .filter(|s| {
            s.activity_by_day
                .keys()
                .max()
                .map(|&d| d >= start_cutoff_day)
                .unwrap_or(false)
        })
        .collect();
    (filtered, dirty)
}

struct OpenCodeAcc {
    start_day: DayKey,
    models_used: HashSet<String>,
    activity_by_day: HashMap<DayKey, DayActivity>,
}

/// Isolates errors per DB so one corrupt/locked DB does not hide healthy DBs.
/// Returns `(sessions, all_ok)`; cache is updated only when `all_ok == true`.
pub fn read_opencode_db_list(paths: &[&Path], pricing: &PricingCatalog) -> (Vec<SessionRecord>, bool) {
    let mut sessions_by_id: HashMap<String, OpenCodeAcc> = HashMap::new();
    let mut seen_msg_ids: HashSet<String> = HashSet::new();
    let mut all_ok = true;

    for db_path in paths {
        let Some(conn) = open_sqlite_readonly(db_path) else {
            all_ok = false;
            continue;
        };

        let read_sessions = (|| -> rusqlite::Result<()> {
            let mut stmt = conn.prepare("SELECT id, time_created FROM session")?;
            let rows = stmt.query_map([], |row| {
                let id: Option<String> = row.get(0)?;
                let tc: Option<i64> = row.get(1)?;
                Ok((id, tc))
            })?;
            for item in rows {
                let (id_opt, tc_opt) = item?;
                let (Some(id), Some(tc)) = (id_opt, tc_opt) else {
                    continue;
                };
                if sessions_by_id.contains_key(&id) {
                    continue;
                }
                if let Some(dk) = day_key_from_epoch_ms(tc) {
                    sessions_by_id.insert(
                        id,
                        OpenCodeAcc {
                            start_day: dk,
                            models_used: HashSet::new(),
                            activity_by_day: HashMap::new(),
                        },
                    );
                }
            }
            Ok(())
        })();
        if read_sessions.is_err() {
            all_ok = false;
            continue;
        }

        let read_messages = (|| -> rusqlite::Result<()> {
            let mut stmt =
                conn.prepare("SELECT id, session_id, time_created, data FROM message")?;
            let rows = stmt.query_map([], |row| {
                let id: Option<String> = row.get(0)?;
                let sid: Option<String> = row.get(1)?;
                let tc: Option<i64> = row.get(2)?;
                let data: Option<String> = row.get(3)?;
                Ok((id, sid, tc, data))
            })?;
            for item in rows {
                let (id_opt, sid_opt, tc_opt, data_opt) = item?;
                let Some(id) = id_opt else { continue };
                if !seen_msg_ids.insert(id) {
                    continue;
                }
                let Some(sid) = sid_opt else { continue };
                let msg_day = tc_opt.and_then(day_key_from_epoch_ms);
                let session = match sessions_by_id.get_mut(&sid) {
                    Some(s) => s,
                    None => {
                        let Some(dk) = msg_day else { continue };
                        sessions_by_id.entry(sid).or_insert_with(|| OpenCodeAcc {
                            start_day: dk,
                            models_used: HashSet::new(),
                            activity_by_day: HashMap::new(),
                        })
                    }
                };
                let Some(data_str) = data_opt else { continue };
                let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&data_str) else {
                    continue;
                };
                let provider = data
                    .get("providerID")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("opencode");
                let model = data
                    .get("modelID")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown");
                let mk = model_key_from_parts(Some(provider), Some(model))
                    .unwrap_or_else(|| "opencode/unknown".to_string());
                session.models_used.insert(mk.clone());

                let mut tok = 0.0_f64;
                let mut in_tok = 0.0_f64;
                let mut cr_tok = 0.0_f64;
                let mut cw_tok = 0.0_f64;
                let mut out_tok = 0.0_f64;
                if let Some(tokens) = data.get("tokens").and_then(Value::as_object) {
                    let cache_obj = tokens.get("cache").and_then(Value::as_object);
                    in_tok = first_positive_number(&[tokens.get("input")]);
                    out_tok = first_positive_number(&[tokens.get("output")])
                        + first_positive_number(&[tokens.get("reasoning")]);
                    cr_tok = first_positive_number(&[cache_obj.and_then(|c| c.get("read"))]);
                    cw_tok = first_positive_number(&[cache_obj.and_then(|c| c.get("write"))]);
                    let total = first_positive_number(&[tokens.get("total")]);
                    tok = if total > 0.0 {
                        total
                    } else {
                        in_tok + out_tok + cr_tok + cw_tok
                    };
                }

                let mut cost = first_positive_number(&[data.get("cost")]);
                if cost <= 0.0 && tok > 0.0 {
                    cost = pricing.estimate_api_cost(&mk, in_tok, cr_tok, cw_tok, out_tok, true);
                }

                let day = msg_day.unwrap_or(session.start_day);
                session
                    .activity_by_day
                    .entry(day)
                    .or_default()
                    .add(&mk, 1, tok.round() as u64, cost);
            }
            Ok(())
        })();
        if read_messages.is_err() {
            all_ok = false;
        }
    }

    let sessions = sessions_by_id
        .into_values()
        .filter(|s| !s.activity_by_day.is_empty())
        .map(|s| SessionRecord {
            harness: Harness::OpenCode,
            start_day: s.start_day,
            models_used: s.models_used,
            activity_by_day: s.activity_by_day,
        })
        .collect();
    (sessions, all_ok)
}
