use crate::model::{GroupMode, Harness, Metric};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct CliOpts {
    pub range_idx: usize,
    pub mode_idx: usize,
    pub harness_filter: String,
    pub group_mode: GroupMode,
    #[allow(dead_code)]
    pub once: bool,
    #[allow(dead_code)]
    pub ascii: bool,
    pub sessions_dir: Option<PathBuf>,
}

pub fn parse_args(args: &[String]) -> Result<Option<CliOpts>, String> {
    let mut range_idx = 1_usize; // 30d
    let mut mode_idx = 0_usize; // tokens
    let mut harness_filter = "all".to_string();
    let mut group_mode: Option<GroupMode> = None;
    let mut once = false;
    let mut ascii = false;
    let mut sessions_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "7" | "7d" => range_idx = 0,
            "30" | "30d" => range_idx = 1,
            "90" | "90d" => range_idx = 2,
            "365" | "365d" | "1y" => range_idx = 3,
            "--once" | "--no-interactive" => once = true,
            "--ascii" => ascii = true,
            "--harness" => {
                let next = args
                    .get(i + 1)
                    .ok_or_else(|| "Missing value for --harness".to_string())?;
                harness_filter = normalize_harness_arg(next);
                i += 1;
            }
            "-g" | "--group" => {
                let next = args
                    .get(i + 1)
                    .ok_or_else(|| "Missing value for --group".to_string())?;
                let g = next.to_lowercase();
                group_mode = Some(if g.starts_with("har") {
                    GroupMode::Harness
                } else {
                    GroupMode::Model
                });
                i += 1;
            }
            "-m" | "--metric" => {
                let next = args
                    .get(i + 1)
                    .ok_or_else(|| "Missing value for --metric".to_string())?;
                let m = next.to_lowercase();
                mode_idx = if m.starts_with("ses") {
                    1
                } else if m.starts_with("msg") || m.starts_with("mes") {
                    2
                } else if m.starts_with("cost") {
                    3
                } else {
                    0
                };
                i += 1;
            }
            "--sessions-dir" => {
                let next = args
                    .get(i + 1)
                    .ok_or_else(|| "Missing value for --sessions-dir".to_string())?;
                let pb = PathBuf::from(next);
                sessions_dir = Some(std::fs::canonicalize(&pb).unwrap_or(pb));
                harness_filter = "pi".to_string();
                i += 1;
            }
            _ => {
                // Ignore unknown flags gracefully? Better to match strictness for clear CLI errors.
                if arg.starts_with('-') {
                    return Err(format!("Unknown option: {arg}. Use --help for usage."));
                }
            }
        }
        i += 1;
    }

    let resolved_group = group_mode.unwrap_or_else(|| {
        if harness_filter == "all" || harness_filter.contains(',') {
            GroupMode::Harness
        } else {
            GroupMode::Model
        }
    });

    Ok(Some(CliOpts {
        range_idx,
        mode_idx,
        harness_filter,
        group_mode: resolved_group,
        once,
        ascii,
        sessions_dir,
    }))
}

pub fn normalize_harness_arg(raw: &str) -> String {
    let parts: Vec<String> = raw
        .to_lowercase()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            Harness::from_str_normalized(s)
                .map(|h| h.as_str().to_string())
                .unwrap_or_else(|| s.to_string())
        })
        .collect();
    if parts.is_empty() || parts.iter().any(|p| p == "all") {
        "all".to_string()
    } else {
        parts.join(",")
    }
}

pub fn metric_from_idx(idx: usize) -> Metric {
    Metric::all()[idx % 4]
}

fn print_help() {
    println!(
        "\
Usage: agent-breakdown-tui [7d|30d|90d|1y] [options]

Options:
  --harness <all|pi|codex|antigravity|claude|omp|opencode>  Filter harnesses (comma-separated)
  -g, --group <harness|model>                               Group colors and rows (default: harness for all, model for single)
  -m, --metric <tokens|sessions|messages|cost>              Initial metric (default: tokens)
  --once                                                    Print once and exit (non-interactive)
  --ascii                                                   Force plain ANSI block output
  --sessions-dir <dir>                                      Override Pi sessions directory
  -h, --help                                                Show this help message"
    );
}
