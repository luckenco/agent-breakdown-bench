use crate::activity::ActivityIndex;
use crate::cache::{AppCache, DbStamp};
use crate::model::{day_key_from_date, today_local, Harness};
use crate::parsers::{antigravity, claude, codex, opencode, pi, session_files};
use crate::pricing::PricingCatalog;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "agent-breakdown-tui-test-{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn pricing_tiers_and_suffix_stripping() {
    let p = PricingCatalog::load();
    // gpt-6.2-astra: base (8, 40, 0.4, 10), >272k (16, 60, 0.8, 20)
    let low = p.estimate_api_cost("openai/gpt-6.2-astra-high", 100_000.0, 0.0, 0.0, 10_000.0, true);
    let expected_low = (100_000.0 * 8.0 + 10_000.0 * 40.0) / 1_000_000.0;
    assert!((low - expected_low).abs() < 1e-9, "low={low} expected={expected_low}");

    let high = p.estimate_api_cost("openai/gpt-6.2-astra-20261201", 300_000.0, 0.0, 0.0, 10_000.0, true);
    let expected_high = (300_000.0 * 16.0 + 10_000.0 * 60.0) / 1_000_000.0;
    assert!((high - expected_high).abs() < 1e-9, "high={high} expected={expected_high}");

    let no_tier = p.estimate_api_cost("openai/gpt-6.2-astra", 300_000.0, 0.0, 0.0, 10_000.0, false);
    let expected_no_tier = (300_000.0 * 8.0 + 10_000.0 * 40.0) / 1_000_000.0;
    assert!((no_tier - expected_no_tier).abs() < 1e-9);
}

#[test]
fn pricing_snapshot_tracks_ordered_catalog_contents() {
    let dir = temp_dir("pricing");
    let path = dir.join("pricing.bin");
    let first = dir.join("a.json");
    let second = dir.join("b.json");
    let source = r#"{"p":{"m":{"id":"vendor/test-rate","cost":{"input":2,"tiers":[{"inputTokensAbove":10,"input":6}]}}}}"#;
    fs::write(&second, source.replace(":6", ":9")).unwrap();
    fs::write(&first, source).unwrap();
    let time = SystemTime::now();
    filetime_set(&first, time);

    let load = || {
        let p = PricingCatalog::load_from_dirs(vec![dir.clone()], Some(&path));
        let cost = p.estimate_api_cost("test-rate", 1_000_000.0, 0.0, 0.0, 0.0, true);
        (cost, p.fingerprint)
    };
    let cold = load();
    assert_eq!(cold.0, 6.0);
    assert_eq!(load(), cold);
    // Keep length and mtime identical while changing the effective tier.
    fs::write(&first, source.replace(":6", ":7")).unwrap();
    filetime_set(&first, time);
    let changed = load();
    assert_eq!(changed.0, 7.0);
    assert_ne!(changed.1, cold.1);
    fs::write(&path, b"truncated").unwrap();
    assert_eq!(load(), changed);
    fs::remove_file(first).unwrap();
    assert_eq!(load().0, 9.0);
    fs::remove_file(second).unwrap();
    assert_eq!(load().0, 0.0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cache_integrity_and_invalidation() {
    let dir = temp_dir("cache");
    let path = dir.join("cache.bin");
    let mut cache = AppCache::empty(111, 222);
    cache.codex_thread_splits.insert("t1".into(), [10.0, 4.0, 5.0, 0.0, 1.0]);
    cache.save_to_path(&path).unwrap();

    // Valid round-trip
    let loaded = AppCache::load_from_path(&path, 111, 222);
    assert_eq!(loaded.codex_thread_splits.get("t1"), Some(&[10.0, 4.0, 5.0, 0.0, 1.0]));

    // TZ fingerprint mismatch invalidates cache
    let tz_miss = AppCache::load_from_path(&path, 111, 999);
    assert!(tz_miss.codex_thread_splits.is_empty());

    // Pricing fingerprint mismatch invalidates cache
    let price_miss = AppCache::load_from_path(&path, 999, 222);
    assert!(price_miss.codex_thread_splits.is_empty());

    // Corrupted byte fails checksum
    let mut raw = fs::read(&path).unwrap();
    let last = raw.len() - 1;
    raw[last] ^= 0xff;
    fs::write(&path, &raw).unwrap();
    let corrupt = AppCache::load_from_path(&path, 111, 222);
    assert!(corrupt.codex_thread_splits.is_empty());

    // Truncated file rejected
    fs::write(&path, &raw[..10]).unwrap();
    let trunc = AppCache::load_from_path(&path, 111, 222);
    assert!(trunc.codex_thread_splits.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pi_nullish_fallback_unicode_escape_and_identity_replay() {
    let dir = temp_dir("pi");
    let today = today_local();
    let cutoff = day_key_from_date(today - chrono::Duration::days(30));
    let ts = format!("{}T12:00:00.000Z", today.format("%Y-%m-%d"));

    // File A: non-message line claiming id "dup-1", plus a message with top-level `"usage": null`
    // and valid `message.usage`, plus a `\u006dessage` escaped key.
    let f1 = dir.join(format!("{}T12-00-00-000Z_aaa.jsonl", today.format("%Y-%m-%d")));
    let f1_body = [
        format!(r#"{{"type":"custom","id":"dup-1","timestamp":"{ts}","data":"x"}}"#),
        format!(
            r#"{{"type":"message","id":"m1","timestamp":"{ts}","usage":null,"provider":null,"model":null,"message":{{"role":"assistant","provider":"openai","model":"gpt-6.2-sol","usage":{{"totalTokens":500,"cost":{{"total":0.25}}}}}}}}"#
        ),
        format!(
            r#"{{"type":"m\u0065ssage","i\u0064":"m2","tim\u0065stamp":"{ts}","\u006dessage":{{"role":"assistant","provider":"openai","model":"gpt-6.2-sol","\u0075sage":{{"totalTokens":200,"cost":{{"total":0.10}}}}}}}}"#
        ),
    ]
    .join("\n");
    fs::write(&f1, f1_body).unwrap();

    // File B: tries to reuse "dup-1" as a message (must be deduped because File A recorded it!).
    let f2 = dir.join(format!("{}T12-01-00-000Z_bbb.jsonl", today.format("%Y-%m-%d")));
    let f2_body = format!(
        r#"{{"type":"message","id":"dup-1","timestamp":"{ts}","message":{{"role":"assistant","provider":"openai","model":"gpt-6.2-sol","usage":{{"totalTokens":9999,"cost":{{"total":9.99}}}}}}}}"#
    );
    fs::write(&f2, f2_body).unwrap();

    let pricing = PricingCatalog::load();
    let mut cache = HashMap::new();
    // Cold parse
    let files = || session_files(std::slice::from_ref(&dir), cutoff, None);
    let (sessions_cold, dirty1) = pi::parse_pi_family(Harness::Pi, &files(), &pricing, &mut cache);
    assert!(dirty1.dirty && !dirty1.failed);
    let total_tok_cold: u64 = sessions_cold.iter().flat_map(|s| s.activity_by_day.values()).map(|a| a.tokens).sum();
    let total_cost_cold: f64 = sessions_cold.iter().flat_map(|s| s.activity_by_day.values()).map(|a| a.total_cost).sum();
    assert_eq!(total_tok_cold, 700, "nullish fallback + unicode escape must yield 700 and dup-1 must be deduped");
    assert!((total_cost_cold - 0.35).abs() < 1e-9);

    // Warm cache replay must preserve identical cross-file dedup!
    let (sessions_warm, dirty2) = pi::parse_pi_family(Harness::Pi, &files(), &pricing, &mut cache);
    assert!(!dirty2.dirty && !dirty2.failed);
    let total_tok_warm: u64 = sessions_warm.iter().flat_map(|s| s.activity_by_day.values()).map(|a| a.tokens).sum();
    assert_eq!(total_tok_warm, 700);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn omp_discovery_preserves_root_and_parent_precedence_after_deletions() {
    let dir = temp_dir("omp-discovery");
    let roots = [dir.join("local"), dir.join("traces")];
    let child = roots[0].join("nested");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(&roots[1]).unwrap();
    let name = "2026-01-02T12-00-00-000Z_same.jsonl";
    let message = |tokens: u64| format!(r#"{{"type":"message","usage":{{"totalTokens":{tokens}}}}}"#);
    fs::write(roots[0].join(name), message(10)).unwrap();
    fs::write(child.join(name), message(20)).unwrap();
    let trace = roots[1].join(format!("{name}.zst"));
    fs::write(&trace, zstd::encode_all(message(30).as_bytes(), 1).unwrap()).unwrap();

    let mut cache = HashMap::new();
    let pricing = PricingCatalog::load();
    let mut scan = || {
        let files = session_files(&roots, 0, Some(&dir.join("dirs.bin")));
        let (sessions, _) = pi::parse_pi_family(Harness::Omp, &files, &pricing, &mut cache);
        sessions.iter().flat_map(|s| s.activity_by_day.values()).map(|a| a.tokens).sum::<u64>()
    };
    assert_eq!(scan(), 10);
    assert_eq!(scan(), 10);
    fs::remove_file(roots[0].join(name)).unwrap();
    assert_eq!(scan(), 20);
    fs::remove_file(child.join(name)).unwrap();
    assert_eq!(scan(), 30);
    fs::remove_file(trace).unwrap();
    assert_eq!(scan(), 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cached_listing_tracks_empty_subtrees_new_roots_and_previously_old_files() {
    let dir = temp_dir("session-listing");
    let roots = [dir.join("local"), dir.join("traces")];
    let nested = roots[1].join("project/empty");
    fs::create_dir_all(&nested).unwrap();
    let cache = dir.join("listing.bin");
    let scan = || {
        session_files(&roots, 20000101, Some(&cache))
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>()
    };
    let old = roots[1].join("old.jsonl");
    fs::write(&old, b"{}").unwrap();
    filetime_set(&old, SystemTime::UNIX_EPOCH);
    assert!(scan().is_empty());

    // Only the leaf changes, not its parent. It must re-enter the selection.
    filetime_set(&old, SystemTime::now());
    assert_eq!(scan(), [old.as_path()]);
    let new = nested.join("child/new.jsonl");
    fs::create_dir(new.parent().unwrap()).unwrap();
    fs::write(&new, b"{}").unwrap();
    assert_eq!(scan(), [old.as_path(), new.as_path()]);

    fs::create_dir(&roots[0]).unwrap();
    let local = roots[0].join("new.jsonl");
    fs::write(&local, b"{}").unwrap();
    assert_eq!(scan(), [local, old]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn session_walk_orders_siblings_and_prefers_first_eligible_stem() {
    let dir = temp_dir("session-order");
    fs::create_dir_all(dir.join("a/nested")).unwrap();
    fs::create_dir_all(dir.join("b")).unwrap();
    for name in [
        "b/same.jsonl",
        "b/old.jsonl",
        "a/nested/same.jsonl.zst",
        "a/old.jsonl",
        "a/z.jsonl.zst",
        "a/z.jsonl",
        "root.jsonl",
    ] {
        fs::write(dir.join(name), b"").unwrap();
    }
    filetime_set(&dir.join("a/old.jsonl"), SystemTime::UNIX_EPOCH);
    let files = session_files(std::slice::from_ref(&dir), 20000101, None);
    let paths: Vec<_> = files
        .iter()
        .map(|f| f.path.strip_prefix(&dir).unwrap())
        .collect();
    assert_eq!(
        paths,
        ["root.jsonl", "a/z.jsonl", "a/nested/same.jsonl.zst", "b/old.jsonl"]
            .map(std::path::Path::new)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pi_subagent_children_not_dropped_by_parent_hash() {
    let dir = temp_dir("pi-subagent");
    let today = today_local();
    let cutoff = day_key_from_date(today - chrono::Duration::days(30));
    let ts = format!("{}T12:00:00.000Z", today.format("%Y-%m-%d"));

    let f = dir.join(format!("{}T12-00-00-000Z_sub.jsonl", today.format("%Y-%m-%d")));
    let line = format!(
        r#"{{"type":"message","id":"parent1","timestamp":"{ts}","message":{{"role":"toolResult","toolName":"subagent","details":{{"results":[{{"provider":"openai","model":"gpt-6.2-sol","messages":[{{"role":"assistant","usage":{{"totalTokens":123,"cost":{{"total":0.05}}}}}},{{"role":"assistant","usage":{{"totalTokens":456,"cost":{{"total":0.15}}}}}}]}}]}}}}}}"#
    );
    fs::write(&f, line).unwrap();

    let pricing = PricingCatalog::load();
    let mut cache = HashMap::new();
    let files = session_files(std::slice::from_ref(&dir), cutoff, None);
    let (sessions, _) = pi::parse_pi_family(Harness::Pi, &files, &pricing, &mut cache);
    let act = sessions[0].activity_by_day.values().next().unwrap();
    assert_eq!(act.messages, 3); // 1 parent + 2 child messages
    assert_eq!(act.tokens, 579);
    assert!((act.total_cost - 0.20).abs() < 1e-9);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn claude_projected_content_and_nested_leaf_changes() {
    let dir = temp_dir("claude-projection");
    let roots = [dir.join("sessions")];
    let nested = roots[0].join("project/subagents");
    fs::create_dir_all(&nested).unwrap();
    let path = nested.join("agent.jsonl");
    let body = [
        r#"{"type":"user","uuid":"a","timestamp":"2026-01-02T12:00:00Z","message":{"content":"hello"}}"#,
        r#"{"type":"user","uuid":"b","message":{"content":[null,{"type":"tool_result","content":[{"type":"text"}]},{"type":"t\u0065xt"}]}}"#,
        r#"{"type":"user","uuid":"c","message":{"content":[{"type":"tool_result","content":[{"type":"text"}]}]}}"#,
        r#"{"type":"user","uuid":"d","message":{"content":" \t "}}"#,
        r#"{"type":"user","uuid":"e","isMeta":true,"message":{"content":"meta"}}"#,
        r#"{"type":"user","message":[{"content":"not an object"}]}"#,
        r#"{"type":"assistant","message":{"id":"m","model":"test","usage":{"input_tokens":999},"\u0075sage":{"input_tokens":123},"content":[{"type":"text","text":"ignored"}]}}"#,
    ].join("\n");
    fs::write(&path, &body).unwrap();
    let stamp = SystemTime::now();
    filetime_set(&path, stamp);
    let pricing = PricingCatalog::load();
    let mut cache = HashMap::new();
    let mut scan = || {
        let files = session_files(&roots, 0, Some(&dir.join("dirs.bin")));
        let (sessions, _) = claude::parse_claude(&files, &pricing, &mut cache);
        sessions.iter().flat_map(|s| s.activity_by_day.values()).fold(
            (0, 0), |(msgs, tokens), a| (msgs + a.messages, tokens + a.tokens),
        )
    };
    assert_eq!(scan(), (3, 123));
    assert_eq!(scan(), (3, 123));

    // Same size, new mtime. Then change size while keeping that mtime.
    let later = stamp + Duration::from_secs(5);
    fs::write(&path, body.replace("123", "456")).unwrap();
    filetime_set(&path, later);
    assert_eq!(scan(), (3, 456));
    fs::write(&path, body.replace("123", "7890")).unwrap();
    filetime_set(&path, later);
    assert_eq!(scan(), (3, 7890));
    fs::remove_file(&path).unwrap();
    assert_eq!(scan(), (0, 0));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn antigravity_prefers_fresh_compact_and_rejects_stale_compact() {
    let dir = temp_dir("ag");
    let today = today_local();
    let cutoff = day_key_from_date(today - chrono::Duration::days(30));
    let ts = format!("{}T12:00:00.000Z", today.format("%Y-%m-%d"));

    let logs = dir.join("conv-1/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let compact = logs.join("transcript.jsonl");
    let full = logs.join("transcript_full.jsonl");

    // Make compact contain 100 tokens, full contain 900 tokens.
    let compact_line = format!(
        r#"{{"created_at":"{ts}","type":"PLANNER_RESPONSE","model":"gemini-4-neon","input_tokens":100,"cache_read_tokens":0,"output_tokens":0}}"#
    );
    let full_line = format!(
        r#"{{"created_at":"{ts}","type":"PLANNER_RESPONSE","model":"gemini-4-neon","input_tokens":900,"cache_read_tokens":0,"output_tokens":0}}"#
    );
    fs::write(&compact, &compact_line).unwrap();
    fs::write(&full, &full_line).unwrap();

    // Set compact mtime 60s older than full -> must pick full (900 tokens).
    let now = SystemTime::now();
    let older = now - Duration::from_secs(60);
    filetime_set(&compact, older);
    filetime_set(&full, now);

    let pricing = PricingCatalog::load();
    let mut cache = HashMap::new();
    let files = || antigravity::transcript_files(std::slice::from_ref(&dir), cutoff);
    let (s_stale, _) = antigravity::parse_antigravity(&files(), &pricing, &mut cache);
    let tok_stale: u64 = s_stale[0].activity_by_day.values().map(|a| a.tokens).sum();
    assert_eq!(tok_stale, 900, "stale compact transcript must fall back to full");

    // Now set compact mtime equal to full -> must prefer compact (100 tokens).
    filetime_set(&compact, now);
    let (s_fresh, _) = antigravity::parse_antigravity(&files(), &pricing, &mut cache);
    let tok_fresh: u64 = s_fresh[0].activity_by_day.values().map(|a| a.tokens).sum();
    assert_eq!(tok_fresh, 100, "fresh compact transcript should be preferred");

    let _ = fs::remove_dir_all(&dir);
}

fn filetime_set(path: &std::path::Path, time: SystemTime) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(time).unwrap();
}

#[test]
fn opencode_ordered_db_stamps_do_not_cancel() {
    let s1 = DbStamp { db_mtime: 100, db_size: 10, wal_mtime: 0, wal_size: 0 };
    let s2 = DbStamp { db_mtime: 100, db_size: 10, wal_mtime: 0, wal_size: 0 };
    let s3 = DbStamp { db_mtime: 200, db_size: 10, wal_mtime: 0, wal_size: 0 };
    let v1 = vec![("a".to_string(), s1), ("b".to_string(), s2)];
    let v2 = vec![("a".to_string(), s3), ("b".to_string(), s3)];
    assert_ne!(v1, v2);
    // Keep unused import warning away while asserting codex/opencode compile cleanly
    let _ = (opencode::parse_opencode, codex::parse_codex);
}

#[test]
fn unreadable_or_corrupt_zst_evicts_stale_cache_and_is_not_cached() {
    let dir = temp_dir("bad-zst");
    let today = today_local();
    let cutoff = day_key_from_date(today - chrono::Duration::days(30));
    let ts = format!("{}T12:00:00.000Z", today.format("%Y-%m-%d"));
    let path = dir.join(format!("{}T12-00-00-000Z_corrupt.jsonl.zst", today.format("%Y-%m-%d")));

    // First write a valid zstd file and cache it.
    let valid_line = format!(
        r#"{{"type":"message","id":"z1","timestamp":"{ts}","message":{{"role":"assistant","provider":"openai","model":"gpt-6.2-sol","usage":{{"totalTokens":300,"cost":{{"total":0.12}}}}}}}}"#
    );
    let compressed = zstd::encode_all(valid_line.as_bytes(), 1).unwrap();
    fs::write(&path, &compressed).unwrap();

    let pricing = PricingCatalog::load();
    let mut cache = HashMap::new();
    let files = || session_files(std::slice::from_ref(&dir), cutoff, None);
    let (s1, d1) = pi::parse_pi_family(Harness::Pi, &files(), &pricing, &mut cache);
    assert!(d1.dirty && !d1.failed);
    assert_eq!(s1[0].activity_by_day.values().map(|a| a.tokens).sum::<u64>(), 300);

    // Replace with corrupt zstd bytes and advance mtime so cache misses.
    let later = SystemTime::now() + Duration::from_secs(5);
    fs::write(&path, b"this is not valid zstd data").unwrap();
    filetime_set(&path, later);

    let (s2, d2) = pi::parse_pi_family(Harness::Pi, &files(), &pricing, &mut cache);
    assert!(s2.is_empty(), "failed reparse must not replay stale cached entry");
    assert!(d2.dirty, "evicting stale entry marks cache dirty");
    assert!(d2.failed, "failed reads must not publish a warm index");
    assert!(cache.is_empty(), "corrupt zst must be evicted and not re-cached");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn opencode_isolates_corrupt_db_from_healthy_db() {
    let dir = temp_dir("oc-iso");
    let healthy = dir.join("healthy.db");
    let broken = dir.join("broken.db");

    let conn = rusqlite::Connection::open(&healthy).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT PRIMARY KEY, time_created INTEGER);
         CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute("INSERT INTO session VALUES ('s1', ?1)", [now_ms]).unwrap();
    conn.execute(
        "INSERT INTO message VALUES ('m1', 's1', ?1, ?2)",
        rusqlite::params![
            now_ms,
            r#"{"providerID":"openai","modelID":"gpt-6.2-sol","tokens":{"input":100,"output":20,"total":120},"cost":0.05}"#
        ],
    )
    .unwrap();
    drop(conn);

    fs::write(&broken, b"not a sqlite database").unwrap();

    let pricing = PricingCatalog::load();
    let (sessions, all_ok) = opencode::read_opencode_db_list(&[&broken, &healthy], &pricing);
    assert!(!all_ok, "broken DB must set all_ok=false so combined snapshot is not cached");
    assert_eq!(sessions.len(), 1, "healthy DB must still be loaded");
    let tok: u64 = sessions[0].activity_by_day.values().map(|a| a.tokens).sum();
    assert_eq!(tok, 120);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn model_switch_preserves_prior_days_and_idle_models() {
    use crate::aggregate::build_ranges;
    use crate::model::{GroupMode, SessionRecord};

    let today = today_local();
    let first = day_key_from_date(today - chrono::Duration::days(7));
    let last = day_key_from_date(today);
    let mut session = SessionRecord::new(Harness::Omp, first);
    session.add(first, "one", 1, 100, 0.25);
    session.add(last, "one", 2, 200, 0.5);
    session.add(last, "two", 3, 300, 1.0);
    session.add(last, "one", 1, 10, 0.125);
    session.note_model("idle");

    let activity = ActivityIndex::from_sessions([&session]);
    let by_model = build_ranges(&activity, today, "all", GroupMode::Model);
    let month = &by_model[&30];
    assert_eq!(month.sessions, 1);
    assert_eq!(month.group_sessions["idle"], 1);
    assert!(!month.group_messages.contains_key("idle"));
    assert_eq!(month.group_sessions["one"], 1);
    assert_eq!(month.group_tokens["one"], 310);
    assert_eq!(month.group_cost["two"], 1.0);
    let week = &by_model[&7];
    assert!(week.group_sessions.is_empty());
    assert_eq!(week.group_tokens["one"], 210);
    assert_eq!(week.group_cost["one"], 0.625);
    assert_eq!(week.days.last().unwrap().messages_by_key["two"], 3);
    let by_harness = build_ranges(&activity, today, "all", GroupMode::Harness);
    assert_eq!(by_harness[&7].group_tokens["omp"], 510);
    assert_eq!(by_harness[&30].group_cost["omp"], 1.875);
}

#[test]
fn tui_app_navigation_drilldown_and_render_sizes() {
    use crate::aggregate::Report;
    use crate::model::{GroupMode, SessionRecord};
    use crate::tui::{app::App, render_once_snapshot};

    fn make_app(
        sessions: &ActivityIndex,
        today: chrono::NaiveDate,
        range_idx: usize,
        mode_idx: usize,
        group_mode: GroupMode,
    ) -> App {
        let report = Report::new(sessions.clone(), today, "all", group_mode);
        App::new(report, None, range_idx, mode_idx, "all".into(), group_mode, 12.3)
    }

    let today = today_local();
    let dk = day_key_from_date(today);
    let mut session = SessionRecord::new(Harness::Pi, dk);
    session.add(dk, "openai/gpt-6.2-sol", 4, 1500, 0.42);
    let sessions = ActivityIndex::from_sessions([&session]);

    let mut app = make_app(&sessions, today, 1, 0, GroupMode::Harness);
    assert_eq!(app.current_days(), 30);
    app.next_range();
    assert_eq!(app.current_days(), 90);
    app.set_range_idx(1);
    app.next_metric();
    assert_eq!(app.mode_idx, 1);
    app.prev_metric();
    assert_eq!(app.mode_idx, 0);

    // Drill down from harness ("pi") into model view, open modal, pop back twice.
    app.activate_selected();
    assert_eq!(app.harness_filter, "pi");
    assert_eq!(app.group_mode, GroupMode::Model);
    app.activate_selected();
    assert_eq!(app.detail_key.as_deref(), Some("openai/gpt-6.2-sol"));
    assert!(app.go_back());
    assert!(app.detail_key.is_none());
    assert!(app.go_back());
    assert_eq!(app.harness_filter, "all");
    assert_eq!(app.group_mode, GroupMode::Harness);

    // Day inspector navigation stays bounded.
    app.day_focus = true;
    app.move_day_right();
    app.move_day_left();
    assert!(app.selected_day_idx < 30);
    assert!(app.go_back());
    assert!(!app.day_focus);

    // Render across small, medium, and wide terminal dimensions with zero panics.
    for (w, h) in [(40, 14), (80, 24), (118, 32), (140, 40)] {
        let out = render_once_snapshot(make_app(&sessions, today, 1, 0, GroupMode::Harness), w, h);
        assert!(!out.is_empty());
    }
    // Inspect plain TestBackend buffer text for exact row-level assertions (no ANSI noise).
    fn render_plain_lines(
        sessions: &ActivityIndex,
        today: chrono::NaiveDate,
        range_idx: usize,
        mode_idx: usize,
        group_mode: GroupMode,
        w: u16,
        h: u16,
    ) -> Vec<String> {
        use ratatui::{backend::TestBackend, Terminal};
        let mut a = make_app(sessions, today, range_idx, mode_idx, group_mode);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::tui::ui::render(f, &mut a)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    let lines_80x24 = render_plain_lines(&sessions, today, 1, 0, GroupMode::Harness, 80, 24);
    let tbl_hdr_idx = lines_80x24
        .iter()
        .position(|l| l.contains("Breakdown by Harness"))
        .expect("80x24 must show Breakdown table header");
    let pi_row = lines_80x24[tbl_hdr_idx + 1..]
        .iter()
        .find(|l| l.contains("● pi"))
        .expect("80x24 table must render 'pi' row below Breakdown header");
    assert!(pi_row.contains("1,500"), "table row must show 1,500 tokens: {pi_row:?}");
    assert!(pi_row.contains("100%"), "table row must show unclipped 100% share: {pi_row:?}");
    assert!(lines_80x24.iter().any(|l| l.contains("mix")), "80x24 must show mix share bar");

    // Tiny 36x12 Activity card bottom border is row 6 (header=0, kpi=1, activity=2..=6).
    let lines_tiny = render_plain_lines(&sessions, today, 1, 0, GroupMode::Harness, 36, 12);
    let act_bottom = &lines_tiny[6];
    assert!(
        act_bottom.starts_with('╰') && act_bottom.ends_with('╯'),
        "activity card bottom border on row 6 must be intact: {act_bottom:?}"
    );
    assert!(
        !act_bottom.contains('▀') && !act_bottom.contains('▄') && !act_bottom.contains('█'),
        "heatmap must not overwrite activity card bottom border: {act_bottom:?}"
    );

    let out_1y = render_once_snapshot(make_app(&sessions, today, 3, 3, GroupMode::Model), 118, 36);
    assert!(out_1y.contains("gpt-6.2-sol"));

    // Help/Detail modals must swallow background keys.
    use crate::tui::handle_key_event;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let mut modal_app = make_app(&sessions, today, 1, 0, GroupMode::Harness);
    modal_app.show_help = true;
    handle_key_event(&mut modal_app, KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    handle_key_event(&mut modal_app, KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
    assert_eq!(modal_app.group_mode, GroupMode::Harness, "help modal must swallow g");
    assert_eq!(modal_app.range_idx, 1, "help modal must swallow 3");
    handle_key_event(&mut modal_app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!modal_app.show_help);

    // Scroll offset clamping when result set shrinks or empties.
    modal_app.table_offset = 10;
    modal_app.ensure_row_visible(5);
    assert_eq!(modal_app.table_offset, 0);
    modal_app.activity = ActivityIndex::default();
    modal_app.rebuild_ranges();
    modal_app.ensure_row_visible(5);
    assert_eq!(modal_app.table_offset, 0);
    assert_eq!(modal_app.table_selected, 0);

    // Peak-preserving downsampling keeps spike on the very last day.
    use crate::model::Rgb;
    use crate::tui::ui::{allocate_bar_widths, downsample_peak};
    let mut vals: Vec<(f64, Rgb, bool)> = (0..90).map(|_| (1.0, Rgb::new(10, 20, 30), false)).collect();
    vals[89] = (500.0, Rgb::new(255, 0, 0), true);
    let ds = downsample_peak(&vals, 20);
    assert_eq!(ds.len(), 20);
    assert_eq!(ds[19].0, 500.0, "final-day peak must be preserved");
    assert!(ds[19].2, "selection flag must be preserved");

    // Largest-remainder share bar allocation sums to exact width and keeps small segments.
    let widths = allocate_bar_widths(&[98.0, 1.2, 0.8], 100);
    assert_eq!(widths.iter().sum::<usize>(), 100);
    assert!(widths[1] >= 1 && widths[2] >= 1);

    // Refresh preserves calendar date across midnight rollover & clears disappeared detail model.
    let mut ref_app = make_app(&sessions, today, 1, 0, GroupMode::Model);
    ref_app.detail_key = Some("openai/gpt-6.2-sol".into());
    ref_app.selected_day_idx = 29; // today
    let prev_date = ref_app.current_range().days[29].date;
    let tomorrow = today + chrono::Duration::days(1);
    let refreshed = Report::new(ActivityIndex::default(), tomorrow, "all", GroupMode::Model);
    ref_app.replace_data(refreshed, 3.0);
    assert!(ref_app.detail_key.is_none(), "disappeared model must close detail modal");
    assert_eq!(ref_app.selected_day_idx, 28, "calendar date must shift from idx 29 to 28 across midnight");
    assert_eq!(ref_app.current_range().days[ref_app.selected_day_idx].date, prev_date);
}
