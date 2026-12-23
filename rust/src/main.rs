mod aggregate;
mod cache;
mod cli;
mod model;
mod parsers;
mod pricing;
mod render_once;
mod tui;

#[cfg(test)]
mod tests;

use aggregate::build_ranges;
use cache::AppCache;
use chrono::Duration;
use cli::{metric_from_idx, parse_args};
use model::{
    day_key_from_date, today_local, tz_fingerprint, Harness, SessionRecord, MAX_RANGE_DAYS,
    RANGE_DAYS,
};
use parsers::{antigravity, claude, codex, opencode, pi};
use pricing::{home_dir, traces_root, PricingCatalog};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Instant;

fn load_sessions(sessions_dir: Option<&PathBuf>) -> (chrono::NaiveDate, Vec<SessionRecord>, f64) {
    let t0 = Instant::now();
    let tz_fp = tz_fingerprint();
    let (pricing, mut cache) = if sessions_dir.is_some() {
        let pricing = PricingCatalog::load();
        let cache = AppCache::empty(pricing.fingerprint, tz_fp);
        (pricing, cache)
    } else {
        let pricing = PricingCatalog::load_cached();
        let cache = AppCache::load(pricing.fingerprint, tz_fp);
        (pricing, cache)
    };
    let (today, sessions, dirty) = load_all_sessions(sessions_dir, &pricing, &mut cache);
    if dirty && sessions_dir.is_none() {
        cache.save();
    }
    (today, sessions, t0.elapsed().as_secs_f64() * 1000.0)
}

fn load_all_sessions(
    sessions_dir_override: Option<&PathBuf>,
    pricing: &PricingCatalog,
    cache: &mut AppCache,
) -> (chrono::NaiveDate, Vec<SessionRecord>, bool) {
    let today = today_local();
    let start_cutoff_date = today - Duration::days(MAX_RANGE_DAYS - 1);
    let start_cutoff_day = day_key_from_date(start_cutoff_date);

    if let Some(dir) = sessions_dir_override {
        let (sessions, dirty) = pi::parse_pi_family(
            Harness::Pi,
            std::slice::from_ref(dir),
            start_cutoff_day,
            pricing,
            &mut cache.pi_files,
        );
        return (today, sessions, dirty);
    }

    let home = home_dir();
    let traces = traces_root();

    let pi_roots = [home.join(".pi/agent/sessions"), traces.join("pi/sessions")];
    let omp_roots = [home.join(".omp/agent/sessions"), traces.join("omp/sessions")];
    let ag_roots = [
        home.join(".gemini/antigravity-cli/brain"),
        home.join(".gemini/antigravity/brain"),
        traces.join("antigravity-cli/transcripts"),
        traces.join("antigravity/transcripts"),
    ];
    let claude_roots = [home.join(".claude/projects"), traces.join("claude/projects")];

    let (
        (pi_s, d_pi),
        (
            (omp_s, d_omp),
            (
                (codex_s, d_codex),
                ((ag_s, d_ag), ((claude_s, d_claude), (oc_s, d_oc))),
            ),
        ),
    ) = rayon::join(
        || {
            pi::parse_pi_family(
                Harness::Pi,
                &pi_roots,
                start_cutoff_day,
                pricing,
                &mut cache.pi_files,
            )
        },
        || {
            rayon::join(
                || {
                    pi::parse_pi_family(
                        Harness::Omp,
                        &omp_roots,
                        start_cutoff_day,
                        pricing,
                        &mut cache.omp_files,
                    )
                },
                || {
                    rayon::join(
                        || {
                            codex::parse_codex(
                                start_cutoff_day,
                                pricing,
                                &mut cache.codex_dbs,
                                &mut cache.codex_histories,
                                &mut cache.codex_rollouts,
                                &mut cache.codex_thread_splits,
                            )
                        },
                        || {
                            rayon::join(
                                || {
                                    antigravity::parse_antigravity(
                                        &ag_roots,
                                        start_cutoff_day,
                                        pricing,
                                        &mut cache.antigravity_files,
                                    )
                                },
                                || {
                                    rayon::join(
                                        || {
                                            claude::parse_claude(
                                                &claude_roots,
                                                start_cutoff_day,
                                                pricing,
                                                &mut cache.claude_files,
                                            )
                                        },
                                        || {
                                            opencode::parse_opencode(
                                                start_cutoff_day,
                                                pricing,
                                                &mut cache.opencode_dbs,
                                            )
                                        },
                                    )
                                },
                            )
                        },
                    )
                },
            )
        },
    );

    let mut sessions = Vec::with_capacity(
        pi_s.len() + codex_s.len() + ag_s.len() + claude_s.len() + omp_s.len() + oc_s.len(),
    );
    sessions.extend(pi_s);
    sessions.extend(codex_s);
    sessions.extend(ag_s);
    sessions.extend(claude_s);
    sessions.extend(omp_s);
    sessions.extend(oc_s);

    let dirty = d_pi || d_omp || d_codex || d_ag || d_claude || d_oc;
    (today, sessions, dirty)
}

fn snapshot_dimensions() -> (u16, u16) {
    let env_cols = std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.parse::<u16>().ok());
    let env_rows = std::env::var("LINES")
        .ok()
        .and_then(|s| s.parse::<u16>().ok());
    let (term_cols, term_rows) = crossterm::terminal::size().unwrap_or((110, 34));
    let w = env_cols.unwrap_or(term_cols).clamp(60, 200);
    let h = env_rows.unwrap_or(term_rows).clamp(20, 80);
    (w, h)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(Some(o)) => o,
        Ok(None) => return,
        Err(e) => {
            eprintln!("agent-breakdown-tui: {e}");
            std::process::exit(1);
        }
    };

    let (today, sessions, load_ms) = load_sessions(opts.sessions_dir.as_ref());

    let interactive =
        !opts.once && !opts.ascii && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();

    if opts.ascii {
        let ranges = build_ranges(&sessions, today, &opts.harness_filter, opts.group_mode);
        let days = RANGE_DAYS[opts.range_idx];
        let metric = metric_from_idx(opts.mode_idx);
        let output = render_once::render_once_ascii(
            &ranges[&days],
            days,
            metric,
            &opts.harness_filter,
            opts.group_mode,
        );
        let _ = std::io::Write::write_all(&mut std::io::stdout(), output.as_bytes());
        return;
    }

    if !interactive {
        let (w, h) = snapshot_dimensions();
        let output = tui::render_once_snapshot(
            sessions,
            today,
            opts.sessions_dir,
            opts.range_idx,
            opts.mode_idx,
            opts.harness_filter,
            opts.group_mode,
            load_ms,
            w,
            h,
        );
        let _ = std::io::Write::write_all(&mut std::io::stdout(), output.as_bytes());
        return;
    }

    let app = tui::app::App::new(
        sessions,
        today,
        opts.sessions_dir,
        opts.range_idx,
        opts.mode_idx,
        opts.harness_filter,
        opts.group_mode,
        load_ms,
    );
    if let Err(e) = tui::run_interactive(app) {
        eprintln!("agent-breakdown-tui: {e}");
        std::process::exit(1);
    }
}
