use crate::aggregate::{
    choose_palette, day_mixed_color, graph_metric_for_range, Palette, RangeData,
};
use crate::model::{
    clamp01, day_key_from_date, format_count_u64, format_usd, mix_rgb, GroupMode, Metric, Rgb,
    CARD_BG, EMPTY_CELL, RANGE_DAYS,
};
use chrono::{Datelike, Duration};

fn ansi_fg(rgb: Rgb, text: &str) -> String {
    format!("\x1b[38;2;{};{};{}m{text}\x1b[0m", rgb.r, rgb.g, rgb.b)
}

fn dim(text: &str) -> String {
    format!("\x1b[2m{text}\x1b[0m")
}

fn bold(text: &str) -> String {
    format!("\x1b[1m{text}\x1b[0m")
}

fn sanitize_text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn short_key_name(k: &str) -> &str {
    match k.find('/') {
        Some(idx) => &k[idx + 1..],
        None => k,
    }
}

fn swatch_label<'a>(k: &'a str, all_ordered: &[String]) -> &'a str {
    let short = short_key_name(k);
    let matches = all_ordered
        .iter()
        .filter(|other| short_key_name(other) == short)
        .count();
    if matches > 1 {
        k
    } else {
        short
    }
}

fn render_ascii_heatmap(
    range: &RangeData,
    palette: &Palette,
    requested: Metric,
    term_cols: usize,
) -> Vec<String> {
    let start = range.days[0].date;
    let end = range.days[range.days.len() - 1].date;
    let start_mon = start.weekday().num_days_from_monday() as i64;
    let end_mon = end.weekday().num_days_from_monday() as i64;
    let grid_start = start - Duration::days(start_mon);
    let grid_end = end + Duration::days(6 - end_mon);
    let total_days = (grid_end - grid_start).num_days() + 1;
    let weeks = ((total_days + 6) / 7) as usize;
    let metric = graph_metric_for_range(range, requested);

    let avail = term_cols.saturating_sub(5).max(10);
    let gap = if weeks * 2 - 1 > avail { 0 } else { 1 };
    let cell_w = (((avail + gap) / weeks.max(1)).saturating_sub(gap)).clamp(1, 3);
    let block = "█".repeat(cell_w);
    let gap_str = " ".repeat(gap);
    let blank = " ".repeat(cell_w);

    let mut lines = Vec::with_capacity(7);
    for row in 0..7 {
        let lbl = match row {
            0 => "Mon",
            2 => "Wed",
            4 => "Fri",
            _ => "",
        };
        let mut line = format!("{lbl:<3} ");
        for w in 0..weeks {
            let cell_date = grid_start + Duration::days((w * 7 + row) as i64);
            let sep = if w + 1 < weeks { gap_str.as_str() } else { "" };
            if cell_date < start || cell_date > end {
                line.push_str(&blank);
                line.push_str(sep);
                continue;
            }
            let dk = day_key_from_date(cell_date);
            let day = range
                .day_idx_by_key
                .get(&dk)
                .map(|&idx| &range.days[idx]);
            let val = day.map(|d| d.metric_value(metric.kind)).unwrap_or(0.0);
            if val <= 0.0 {
                line.push_str(&ansi_fg(EMPTY_CELL, &block));
                line.push_str(sep);
                continue;
            }
            let hue = day_mixed_color(day.unwrap(), palette, metric.kind);
            let t = if metric.denom > 0.0 {
                clamp01((1.0 + val).ln() / metric.denom)
            } else {
                0.0
            };
            line.push_str(&ansi_fg(mix_rgb(CARD_BG, hue, 0.24 + 0.76 * t), &block));
            line.push_str(sep);
        }
        lines.push(line);
    }
    lines
}

pub fn render_once_ascii(
    range: &RangeData,
    days: usize,
    requested_mode: Metric,
    harness_filter: &str,
    group_mode: GroupMode,
) -> String {
    let metric = graph_metric_for_range(range, requested_mode);
    let kind = metric.kind;
    let palette = choose_palette(range, kind, group_mode, 6);

    let range_tabs: Vec<String> = RANGE_DAYS
        .iter()
        .map(|&d| {
            let label = if d == 365 {
                "1y".to_string()
            } else {
                format!("{d}d")
            };
            if d == days {
                bold(&format!("[{label}]"))
            } else {
                dim(&format!(" {label} "))
            }
        })
        .collect();

    let metric_tabs: Vec<String> = Metric::all()
        .iter()
        .map(|&m| {
            let lbl = m.short_label();
            if m == requested_mode {
                bold(&format!("[{lbl}]"))
            } else {
                dim(&format!(" {lbl} "))
            }
        })
        .collect();

    let group_tabs: Vec<String> = [GroupMode::Harness, GroupMode::Model]
        .iter()
        .map(|&g| {
            let lbl = format!("by:{}", g.as_str());
            if g == group_mode {
                bold(&format!("[{lbl}]"))
            } else {
                dim(&lbl)
            }
        })
        .collect();

    let title = if harness_filter == "all" {
        "Agent Usage Breakdown (all harnesses)".to_string()
    } else {
        format!("Agent Usage Breakdown ({})", sanitize_text(harness_filter))
    };

    let mut out = Vec::new();
    out.push(format!(
        "{}  {}  {}  {}",
        bold(&title),
        range_tabs.join(" "),
        metric_tabs.join(" "),
        group_tabs.join(" ")
    ));
    out.push(format!(
        "Last {days} days: {} tokens | {} sessions | {} msgs | {} api-eq",
        bold(&format_count_u64(range.total_tokens)),
        bold(&format_count_u64(range.sessions)),
        bold(&format_count_u64(range.total_messages)),
        bold(&format_usd(range.total_cost))
    ));

    let (rows_all, total) = range.group_values(kind);
    let mut swatches: Vec<String> = palette
        .ordered_keys
        .iter()
        .map(|k| {
            let c = palette.key_colors[k];
            format!(
                "{} {}",
                ansi_fg(c, "●"),
                sanitize_text(swatch_label(k, &palette.ordered_keys))
            )
        })
        .collect();
    if range.group_count(kind) > palette.ordered_keys.len() {
        swatches.push(format!("{} other", ansi_fg(palette.other_color, "●")));
    }
    if !swatches.is_empty() {
        out.push(swatches.join("   "));
    }
    out.push(String::new());

    let heatmap = render_ascii_heatmap(range, &palette, requested_mode, 96);
    out.extend(heatmap);
    out.push(String::new());

    let rows: Vec<(String, f64)> = rows_all.into_iter().take(10).collect();
    let col_title = group_mode.as_str();
    let key_width = rows
        .iter()
        .map(|(k, _)| k.len())
        .max()
        .unwrap_or(0)
        .max(col_title.len() + 2)
        .min(44);

    let col_hdr = |col_kind: Metric, label: &str, width: usize| -> String {
        let padded = format!("{label:>width$}");
        if col_kind == kind {
            bold(&padded)
        } else {
            padded
        }
    };

    out.push(format!(
        "  {col_title:<key_width$}  {}  {}  {}  {}  {:>6}",
        col_hdr(Metric::Sessions, "sess", 7),
        col_hdr(Metric::Messages, "msgs", 8),
        col_hdr(Metric::Tokens, "tokens", 9),
        col_hdr(Metric::Cost, "api-eq", 10),
        "share"
    ));
    out.push(format!(
        "  {}  {}  {}  {}  {}  {}",
        "-".repeat(key_width),
        "-".repeat(7),
        "-".repeat(8),
        "-".repeat(9),
        "-".repeat(10),
        "-".repeat(6)
    ));

    if rows.is_empty() {
        out.push(dim("  (no sessions recorded in this window)"));
    } else {
        for (k, val) in rows {
            let color = palette
                .key_colors
                .get(&k)
                .copied()
                .unwrap_or(palette.other_color);
            let dot = ansi_fg(color, "●");
            let sess = format_count_u64(range.group_sessions.get(&k).copied().unwrap_or(0));
            let msgs = format_count_u64(range.group_messages.get(&k).copied().unwrap_or(0));
            let toks = format_count_u64(range.group_tokens.get(&k).copied().unwrap_or(0));
            let raw_cost = range.group_cost.get(&k).copied().unwrap_or(0.0);
            let cost_str = if raw_cost > 0.0 {
                format!("{:>10}", format_usd(raw_cost))
            } else {
                dim(&format!("{:>10}", "$0.00"))
            };
            let share = if total > 0.0 {
                format!("{}%", ((val / total) * 100.0).round() as i64)
            } else {
                "0%".to_string()
            };
            let label: String = sanitize_text(&k).chars().take(key_width).collect();
            out.push(format!(
                "{dot} {label:<key_width$}  {sess:>7}  {msgs:>8}  {toks:>9}  {cost_str}  {share:>6}"
            ));
        }
    }

    format!("{}\n", out.join("\n"))
}
