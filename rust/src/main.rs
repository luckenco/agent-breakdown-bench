mod activity;
mod aggregate;
mod cache;
mod cli;
mod model;
mod parsers;
mod pricing;
mod render_once;
mod snapshot;
mod tui;

#[cfg(test)]
mod tests;

use activity::ActivityIndex;
use aggregate::build_ranges;
use cache::AppCache;
use chrono::Duration;
use cli::{metric_from_idx, parse_args};
use model::{
    day_key_from_date, today_local, DayKey, Harness, MAX_RANGE_DAYS, RANGE_DAYS,
};
use parsers::{antigravity, claude, codex, opencode, pi, session_files};
use pricing::PricingCatalog;
use snapshot::Inputs;
use std::collections::HashMap;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Instant;

fn load_activity(sessions_dir: Option<&PathBuf>) -> (chrono::NaiveDate, ActivityIndex, f64) {
    let t0 = Instant::now();
    let today = today_local();
    let start_cutoff_day = day_key_from_date(today - Duration::days(MAX_RANGE_DAYS - 1));
    let activity = if let Some(dir) = sessions_dir {
        let files = session_files(std::slice::from_ref(dir), start_cutoff_day);
        let (sessions, _) =
            pi::parse_pi_family(Harness::Pi, &files, &PricingCatalog::load(), &mut HashMap::new());
        ActivityIndex::from_sessions(&sessions)
    } else {
        load_all_activity(start_cutoff_day)
    };
    (today, activity, t0.elapsed().as_secs_f64() * 1000.0)
}

fn load_all_activity(start_cutoff_day: DayKey) -> ActivityIndex {
    let (inputs, pricing, index) = Inputs::discover(start_cutoff_day);
    if let Some(index) = index {
        return index;
    }

    let mut cache = AppCache::load(inputs.pricing, inputs.tz);
    let (
        (pi_s, d_pi),
        (
            (omp_s, d_omp),
            (
                (codex_s, d_codex, rollouts),
                ((ag_s, d_ag), ((claude_s, d_claude), (oc_s, d_oc))),
            ),
        ),
    ) = rayon::join(
        || pi::parse_pi_family(Harness::Pi, &inputs.pi, &pricing, &mut cache.pi_files),
        || {
            rayon::join(
                || pi::parse_pi_family(Harness::Omp, &inputs.omp, &pricing, &mut cache.omp_files),
                || {
                    rayon::join(
                        || {
                            codex::parse_codex(
                                start_cutoff_day,
                                &inputs.codex_dbs,
                                &inputs.histories,
                                &pricing,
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
                                        &inputs.ag,
                                        &pricing,
                                        &mut cache.antigravity_files,
                                    )
                                },
                                || {
                                    rayon::join(
                                        || {
                                            claude::parse_claude(
                                                &inputs.claude,
                                                &pricing,
                                                &mut cache.claude_files,
                                            )
                                        },
                                        || {
                                            opencode::parse_opencode(
                                                start_cutoff_day,
                                                &inputs.opencode_dbs,
                                                &pricing,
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

    let statuses = [d_pi, d_omp, d_codex, d_ag, d_claude, d_oc];
    let saved = !statuses.iter().any(|s| s.dirty) || cache.save().is_ok();
    drop(cache);

    let batches = [pi_s, codex_s, ag_s, claude_s, omp_s, oc_s];
    let index = ActivityIndex::from_sessions(batches.iter().flatten());
    if saved && !statuses.iter().any(|s| s.failed) {
        inputs.save(rollouts, index)
    } else {
        index
    }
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

    let (today, activity, load_ms) = load_activity(opts.sessions_dir.as_ref());

    let interactive =
        !opts.once && !opts.ascii && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();

    if opts.ascii {
        let ranges = build_ranges(&activity, today, &opts.harness_filter, opts.group_mode);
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
            activity,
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
        activity,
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
