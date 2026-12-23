use crate::aggregate::{
    choose_palette, day_mixed_color, graph_metric_for_range, DayBucket, Palette, RangeData,
};
use crate::model::{
    clamp01, day_key_from_date, format_count, format_count_u64, format_usd, mix_rgb, GroupMode,
    Harness, Metric, Rgb, RANGE_DAYS,
};
use crate::tui::app::App;
use chrono::{Datelike, Duration};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

// Cohesive dark palette (GitHub-dark / slate modern aesthetic).
const BG_ROOT: Color = Color::Rgb(13, 17, 23);
const BG_CARD: Color = Color::Rgb(20, 24, 32);
const BG_PLOT: Color = Color::Rgb(15, 18, 24);
const BG_ROW_SEL: Color = Color::Rgb(33, 42, 56);
const BG_PILL_ACTIVE: Color = Color::Rgb(38, 52, 74);

const BORDER_DIM: Color = Color::Rgb(46, 54, 68);
const BORDER_FOCUS: Color = Color::Rgb(88, 166, 255);

const TEXT_PRIMARY: Color = Color::Rgb(230, 237, 243);
const TEXT_SECONDARY: Color = Color::Rgb(139, 148, 158);
const TEXT_MUTED: Color = Color::Rgb(86, 95, 109);

const CARD_BG_RGB: Rgb = Rgb::new(20, 24, 32);
const EMPTY_CELL_RGB: Rgb = Rgb::new(30, 36, 46);
const CURSOR_RING: Color = Color::Rgb(255, 255, 255);

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

const SPARK_BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

#[inline]
fn to_color(rgb: Rgb) -> Color {
    Color::Rgb(rgb.r, rgb.g, rgb.b)
}

#[inline]
fn set_cell(buf: &mut Buffer, x: u16, y: u16, ch: char, fg: Color, bg: Color) {
    if x >= buf.area.x
        && y >= buf.area.y
        && x < buf.area.x + buf.area.width
        && y < buf.area.y + buf.area.height
    {
        buf[(x, y)].set_char(ch).set_fg(fg).set_bg(bg);
    }
}

fn metric_accent(m: Metric) -> Color {
    match m {
        Metric::Tokens => Color::Rgb(56, 189, 248),
        Metric::Sessions => Color::Rgb(64, 196, 99),
        Metric::Messages => Color::Rgb(163, 113, 247),
        Metric::Cost => Color::Rgb(255, 159, 10),
    }
}

fn metric_rgb(m: Metric) -> Rgb {
    match m {
        Metric::Tokens => Rgb::new(56, 189, 248),
        Metric::Sessions => Rgb::new(64, 196, 99),
        Metric::Messages => Rgb::new(163, 113, 247),
        Metric::Cost => Rgb::new(255, 159, 10),
    }
}

fn sanitize(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn short_name(k: &str) -> &str {
    match k.find('/') {
        Some(idx) => &k[idx + 1..],
        None => k,
    }
}

fn swatch_label<'a>(k: &'a str, all: &[String]) -> &'a str {
    let s = short_name(k);
    if all.iter().filter(|o| short_name(o) == s).count() > 1 {
        k
    } else {
        s
    }
}

/// Peak-preserving bucket downsampling: when `vals.len() > width`, each output bucket takes the
/// maximum value (with its color & selection flag) so peaks (including the final day) are never dropped.
pub fn downsample_peak(
    vals: &[(f64, Rgb, bool)],
    width: usize,
) -> Vec<(f64, Rgb, bool)> {
    if vals.is_empty() || width == 0 {
        return Vec::new();
    }
    let nb = vals.len();
    if nb <= width {
        return (0..width)
            .map(|i| vals[((i * nb) / width).min(nb - 1)])
            .collect();
    }
    let mut out = Vec::with_capacity(width);
    for x in 0..width {
        let start = (x * nb) / width;
        let end = (((x + 1) * nb) / width).max(start + 1).min(nb);
        let mut best = vals[start];
        let mut any_sel = best.2;
        for &item in &vals[start + 1..end] {
            if item.2 {
                any_sel = true;
            }
            if item.0 > best.0 {
                best = item;
            }
        }
        best.2 = any_sel;
        out.push(best);
    }
    out
}

/// Largest-remainder (Hamilton) allocation so non-zero segments sum to exactly `total_width`
/// and small segments aren't prematurely rounded away.
pub fn allocate_bar_widths(values: &[f64], total_width: usize) -> Vec<usize> {
    if values.is_empty() || total_width == 0 {
        return Vec::new();
    }
    let sum: f64 = values.iter().filter(|v| v.is_finite() && **v > 0.0).sum();
    if sum <= 0.0 {
        return vec![0; values.len()];
    }
    let mut exact: Vec<(usize, usize, f64)> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            if !v.is_finite() || v <= 0.0 {
                return (i, 0, 0.0);
            }
            let raw = (v / sum) * total_width as f64;
            let base = raw.floor() as usize;
            (i, base, raw - base as f64)
        })
        .collect();

    let assigned: usize = exact.iter().map(|e| e.1).sum();
    let mut rem = total_width.saturating_sub(assigned);
    // Distribute remaining units to largest fractional remainders first.
    let mut order: Vec<usize> = (0..exact.len()).collect();
    order.sort_by(|&a, &b| {
        exact[b]
            .2
            .partial_cmp(&exact[a].2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cmp(&b))
    });
    for idx in order {
        if rem == 0 {
            break;
        }
        if values[idx] > 0.0 {
            exact[idx].1 += 1;
            rem -= 1;
        }
    }
    exact.into_iter().map(|e| e.1).collect()
}

pub fn render(f: &mut Frame, app: &mut App) {
    let area = f.area();
    f.render_widget(Block::default().style(Style::default().bg(BG_ROOT)), area);

    if area.width < 36 || area.height < 12 {
        let msg = Paragraph::new("Terminal too small (min 36x12)")
            .style(Style::default().fg(TEXT_SECONDARY).bg(BG_ROOT))
            .alignment(Alignment::Center);
        f.render_widget(msg, area);
        return;
    }

    let pad_x = if area.width >= 90 { 1 } else { 0 };
    let inner_root = Rect {
        x: area.x + pad_x,
        y: area.y,
        width: area.width.saturating_sub(pad_x * 2),
        height: area.height,
    };

    let days = app.current_days();
    let compact_mode = inner_root.height < 20;
    let header_h: u16 = if compact_mode { 1 } else { 2 };
    let kpi_h: u16 = if compact_mode { 1 } else { 4 };
    let footer_h: u16 = 1;
    let min_table_h: u16 = if compact_mode { 4 } else { 6 };

    let budget_for_activity = inner_root
        .height
        .saturating_sub(header_h + kpi_h + footer_h + min_table_h);

    let side_by_side = days <= 90 && inner_root.width >= 84 && !compact_mode;
    let use_half_block = days > 90 || inner_root.height < 30;
    let desired_heat_rows: u16 = if use_half_block { 4 } else { 7 };
    let desired_spark_rows: u16 = if side_by_side {
        desired_heat_rows
    } else if inner_root.height >= 36 {
        5
    } else if inner_root.height >= 28 {
        4
    } else if budget_for_activity >= 9 {
        2
    } else {
        0
    };
    let inspector_rows: u16 = if app.day_focus && !compact_mode { 1 } else { 0 };
    let main_viz_h = if side_by_side {
        desired_heat_rows
    } else if desired_spark_rows > 0 {
        desired_heat_rows + 1 + desired_spark_rows
    } else {
        desired_heat_rows
    };
    let desired_activity_h = 2 + 1 + main_viz_h + 1 + 1 + 1 + inspector_rows;
    let activity_h = desired_activity_h.min(budget_for_activity).max(if budget_for_activity >= 5 { 5 } else { 0 });

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h),
            Constraint::Length(kpi_h),
            Constraint::Length(activity_h),
            Constraint::Min(min_table_h),
            Constraint::Length(footer_h),
        ])
        .split(inner_root);

    let requested = app.current_metric();
    let (metric_kind, metric_denom, all_groups, total) = {
        let r = app.current_range();
        let m = graph_metric_for_range(r, requested);
        let (groups, tot) = r.group_values(m.kind);
        (m.kind, m.denom, groups, tot)
    };
    let palette = choose_palette(app.current_range(), metric_kind, app.group_mode, 6);

    app.clamp_selection();
    let table_inner_h = chunks[3].height.saturating_sub(2);
    let visible_rows = table_inner_h.saturating_sub(1) as usize;
    app.ensure_row_visible(visible_rows);

    let range = app.current_range();
    render_header(f, chunks[0], app, requested, metric_kind, compact_mode);
    render_kpis(f, chunks[1], range, days, metric_kind, compact_mode);
    if chunks[2].height >= 5 {
        render_activity_card(
            f,
            chunks[2],
            app,
            range,
            &palette,
            &all_groups,
            metric_kind,
            metric_denom,
            side_by_side,
            use_half_block,
        );
    }
    render_table_card(f, chunks[3], app, range, &palette, &all_groups, total, metric_kind);
    render_footer(f, chunks[4], app);

    if let Some(ref key) = app.detail_key.clone() {
        render_detail_modal(f, area, range, &palette, total, metric_kind, key);
    } else if app.show_help {
        render_help_modal(f, area);
    }
}

fn render_header(
    f: &mut Frame,
    area: Rect,
    app: &App,
    requested: Metric,
    effective: Metric,
    compact: bool,
) {
    let row = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: 1,
    };

    let filter_str = sanitize(&app.harness_filter);
    let title_spans = if filter_str == "all" {
        let mut s = vec![
            Span::styled(
                "◆ ",
                Style::default()
                    .fg(Color::Rgb(88, 166, 255))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if area.width >= 60 {
                    "Agent Usage Breakdown"
                } else {
                    "Usage"
                },
                Style::default()
                    .fg(TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if requested != effective {
            s.push(Span::styled(
                format!(" ({}→{})", requested.short_label(), effective.short_label()),
                Style::default().fg(Color::Rgb(255, 159, 10)),
            ));
        } else if area.width >= 82 {
            s.push(Span::styled("  all harnesses", Style::default().fg(TEXT_SECONDARY)));
        }
        s
    } else {
        let h_color = Harness::from_str_normalized(&filter_str)
            .map(|h| to_color(h.color()))
            .unwrap_or(BORDER_FOCUS);
        let mut s = vec![
            Span::styled(
                "◆ ",
                Style::default().fg(h_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if area.width >= 60 { "Agent Usage" } else { "Usage" },
                Style::default()
                    .fg(TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ▸ ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                filter_str,
                Style::default().fg(h_color).add_modifier(Modifier::BOLD),
            ),
        ];
        if requested != effective {
            s.push(Span::styled(
                format!(" ({}→{})", requested.short_label(), effective.short_label()),
                Style::default().fg(Color::Rgb(255, 159, 10)),
            ));
        }
        s
    };

    let mut right_spans: Vec<Span> = Vec::new();
    for (i, &d) in RANGE_DAYS.iter().enumerate() {
        let lbl = if d == 365 {
            "1y".to_string()
        } else {
            format!("{d}d")
        };
        if i == app.range_idx {
            right_spans.push(Span::styled(
                format!(" {lbl} "),
                Style::default()
                    .fg(TEXT_PRIMARY)
                    .bg(BG_PILL_ACTIVE)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            right_spans.push(Span::styled(
                format!(" {lbl} "),
                Style::default().fg(TEXT_MUTED),
            ));
        }
    }

    if area.width >= 76 {
        right_spans.push(Span::styled(" │ ", Style::default().fg(BORDER_DIM)));
        for m in Metric::all() {
            let lbl = m.short_label();
            if m == requested {
                right_spans.push(Span::styled(
                    format!(" {lbl} "),
                    Style::default()
                        .fg(metric_accent(m))
                        .bg(BG_PILL_ACTIVE)
                        .add_modifier(Modifier::BOLD),
                ));
            } else {
                right_spans.push(Span::styled(
                    format!(" {lbl} "),
                    Style::default().fg(TEXT_MUTED),
                ));
            }
        }
    }

    if area.width >= 104 {
        right_spans.push(Span::styled(" │ ", Style::default().fg(BORDER_DIM)));
        for g in [GroupMode::Harness, GroupMode::Model] {
            let lbl = g.as_str();
            if g == app.group_mode {
                right_spans.push(Span::styled(
                    format!(" by:{lbl} "),
                    Style::default()
                        .fg(TEXT_PRIMARY)
                        .bg(BG_PILL_ACTIVE)
                        .add_modifier(Modifier::BOLD),
                ));
            } else {
                right_spans.push(Span::styled(
                    format!(" by:{lbl} "),
                    Style::default().fg(TEXT_MUTED),
                ));
            }
        }
    }

    let left_line = Line::from(title_spans);
    let right_line = Line::from(right_spans);
    let right_w = (right_line.width() as u16).min(row.width);
    let split_w = row.width.saturating_sub(right_w + 1);
    f.render_widget(
        Paragraph::new(left_line).style(Style::default().bg(BG_ROOT)),
        Rect {
            x: row.x,
            y: row.y,
            width: split_w,
            height: 1,
        },
    );
    f.render_widget(
        Paragraph::new(right_line)
            .alignment(Alignment::Right)
            .style(Style::default().bg(BG_ROOT)),
        Rect {
            x: row.x + row.width - right_w,
            y: row.y,
            width: right_w,
            height: 1,
        },
    );

    if !compact && area.height >= 2 {
        let sep = "─".repeat(area.width as usize);
        f.render_widget(
            Paragraph::new(sep).style(Style::default().fg(BORDER_DIM).bg(BG_ROOT)),
            Rect {
                x: area.x,
                y: area.y + 1,
                width: area.width,
                height: 1,
            },
        );
    }
}

fn render_kpis(
    f: &mut Frame,
    area: Rect,
    range: &RangeData,
    days: usize,
    active_kind: Metric,
    compact: bool,
) {
    if compact || area.height < 3 {
        let summary = Line::from(vec![
            Span::styled(
                format!(" {} tok", format_count_u64(range.total_tokens)),
                Style::default()
                    .fg(if active_kind == Metric::Tokens {
                        metric_accent(Metric::Tokens)
                    } else {
                        TEXT_PRIMARY
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" · ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                format!("{} sess", format_count_u64(range.sessions)),
                Style::default().fg(if active_kind == Metric::Sessions {
                    metric_accent(Metric::Sessions)
                } else {
                    TEXT_SECONDARY
                }),
            ),
            Span::styled(" · ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                format!("{} msg", format_count_u64(range.total_messages)),
                Style::default().fg(if active_kind == Metric::Messages {
                    metric_accent(Metric::Messages)
                } else {
                    TEXT_SECONDARY
                }),
            ),
            Span::styled(" · ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                format_usd(range.total_cost),
                Style::default().fg(if active_kind == Metric::Cost {
                    metric_accent(Metric::Cost)
                } else {
                    TEXT_SECONDARY
                }),
            ),
        ]);
        f.render_widget(Paragraph::new(summary).style(Style::default().bg(BG_CARD)), area);
        return;
    }

    let cards_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: 3,
    };
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Ratio(1, 4),
            Constraint::Ratio(1, 4),
            Constraint::Ratio(1, 4),
            Constraint::Ratio(1, 4),
        ])
        .split(cards_area);

    let d_f = days.max(1) as f64;
    let kpis = [
        (
            Metric::Tokens,
            "TOKENS",
            "TOK",
            format_count_u64(range.total_tokens),
            format!("{}/d", format_count(range.total_tokens as f64 / d_f)),
        ),
        (
            Metric::Sessions,
            "SESSIONS",
            "SESS",
            format_count_u64(range.sessions),
            format!("{:.1}/d", range.sessions as f64 / d_f),
        ),
        (
            Metric::Messages,
            "MESSAGES",
            "MSGS",
            format_count_u64(range.total_messages),
            format!("{}/d", format_count(range.total_messages as f64 / d_f)),
        ),
        (
            Metric::Cost,
            "COST",
            "COST",
            format_usd(range.total_cost),
            format!("{}/d", format_usd(range.total_cost / d_f)),
        ),
    ];

    for (i, (m, full_lbl, short_lbl, value, sub)) in kpis.into_iter().enumerate() {
        let mut rect = cols[i];
        if i + 1 < 4 && rect.width > 6 {
            rect.width -= 1;
        }
        let is_active = m == active_kind;
        let accent = metric_accent(m);
        let border_color = if is_active { accent } else { BORDER_DIM };
        let val_color = if is_active { accent } else { TEXT_PRIMARY };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(BG_CARD));
        let inner = block.inner(rect);
        f.render_widget(block, rect);

        let lbl = if inner.width >= 18 { full_lbl } else { short_lbl };
        let full_with_sub_len = lbl.len() + 1 + value.len() + 2 + sub.len();
        let line = if (inner.width as usize) >= full_with_sub_len {
            Line::from(vec![
                Span::styled(
                    format!("{lbl} "),
                    Style::default().fg(if is_active { accent } else { TEXT_SECONDARY }),
                ),
                Span::styled(
                    value,
                    Style::default().fg(val_color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  {sub}"), Style::default().fg(TEXT_MUTED)),
            ])
        } else if (inner.width as usize) >= lbl.len() + 1 + value.len() {
            Line::from(vec![
                Span::styled(
                    format!("{lbl} "),
                    Style::default().fg(if is_active { accent } else { TEXT_SECONDARY }),
                ),
                Span::styled(
                    value,
                    Style::default().fg(val_color).add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            Line::from(Span::styled(
                value,
                Style::default().fg(val_color).add_modifier(Modifier::BOLD),
            ))
        };
        f.render_widget(Paragraph::new(line).alignment(Alignment::Center), inner);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_activity_card(
    f: &mut Frame,
    area: Rect,
    app: &App,
    range: &RangeData,
    palette: &Palette,
    all_groups: &[(String, f64)],
    kind: Metric,
    denom: f64,
    side_by_side: bool,
    use_half_block: bool,
) {
    let days = app.current_days();
    let range_lbl = if days == 365 {
        "1y".to_string()
    } else {
        format!("{days}d")
    };
    let border_col = if app.day_focus {
        BORDER_FOCUS
    } else {
        BORDER_DIM
    };
    let accent_rgb = metric_rgb(kind);
    let title = format!(" Activity · {range_lbl} · {} ", kind.as_str());
    let legend = Line::from(vec![
        Span::styled(" Less ", Style::default().fg(TEXT_MUTED)),
        Span::styled("■", Style::default().fg(to_color(EMPTY_CELL_RGB))),
        Span::styled(
            "■",
            Style::default().fg(to_color(mix_rgb(CARD_BG_RGB, accent_rgb, 0.35))),
        ),
        Span::styled(
            "■",
            Style::default().fg(to_color(mix_rgb(CARD_BG_RGB, accent_rgb, 0.68))),
        ),
        Span::styled("■", Style::default().fg(to_color(accent_rgb))),
        Span::styled(" More ", Style::default().fg(TEXT_MUTED)),
    ]);

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_col))
        .title(Span::styled(
            title,
            Style::default()
                .fg(TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(BG_CARD));
    if area.width >= 56 {
        block = block.title_top(legend.alignment(Alignment::Right));
    }

    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 16 || inner.height < 3 {
        return;
    }

    let pad_x = if inner.width >= 40 { 1_u16 } else { 0_u16 };
    let body = Rect {
        x: inner.x + pad_x,
        y: inner.y,
        width: inner.width.saturating_sub(pad_x * 2),
        height: inner.height,
    };

    // Derive EVERY sub-widget height strictly from the allocated `body.height` so nothing ever overflows.
    let mut rem_h = body.height;
    let show_inspector = app.day_focus && rem_h >= 6;
    if show_inspector {
        rem_h -= 1;
    }
    let show_legend = rem_h >= 8;
    if show_legend {
        rem_h -= 1;
    }
    let show_mix = rem_h >= 6;
    if show_mix {
        rem_h -= 1;
    }
    // Leave 1 blank row before mix when space permits
    let show_mix_gap = show_mix && rem_h >= 7;
    if show_mix_gap {
        rem_h -= 1;
    }
    let show_month_hdr = rem_h >= 5;
    if show_month_hdr {
        rem_h -= 1;
    }

    let do_side_by_side = side_by_side && rem_h >= 4 && body.width >= 80;
    let (heat_rows, spark_rows): (u16, u16) = if do_side_by_side {
        let h = if use_half_block {
            rem_h.min(4)
        } else {
            rem_h.min(7)
        };
        (h, h)
    } else {
        let h = if use_half_block {
            rem_h.min(4)
        } else {
            rem_h.min(7)
        };
        let after_h = rem_h.saturating_sub(h);
        let sp = if after_h >= 3 {
            (after_h - 1).min(5)
        } else {
            0
        };
        (h, sp)
    };

    let start = range.days[0].date;
    let end = range.days[range.days.len() - 1].date;
    let start_mon = start.weekday().num_days_from_monday() as i64;
    let end_mon = end.weekday().num_days_from_monday() as i64;
    let grid_start = start - Duration::days(start_mon);
    let grid_end = end + Duration::days(6 - end_mon);
    let weeks = (((grid_end - grid_start).num_days() + 1 + 6) / 7) as usize;
    let selected_date = range.days.get(app.selected_day_idx).map(|d| d.date);

    let (bars, peak_label) = build_spark_bars(
        range,
        palette,
        kind,
        days,
        weeks,
        grid_start,
        start,
        end,
        selected_date,
        app.day_focus,
        app.selected_day_idx,
    );

    let mut cur_y = body.y;
    let body_bottom = body.y + body.height;
    {
        let buf = f.buffer_mut();

        if do_side_by_side {
            let label_w: u16 = 4;
            let (cell_w, gap) = if days <= 30 { (3, 1) } else { (2, 1) };
            let step = cell_w + gap;
            let heat_grid_w = (weeks * step).saturating_sub(gap) as u16;
            let heat_total_w = (label_w + heat_grid_w).min(body.width.saturating_sub(32));
            let avail_heat_w = heat_total_w.saturating_sub(label_w) as usize;

            draw_heatmap(
                buf,
                body.x,
                cur_y,
                body_bottom,
                label_w,
                avail_heat_w,
                cell_w,
                gap,
                weeks,
                grid_start,
                start,
                end,
                range,
                palette,
                kind,
                denom,
                heat_rows <= 4,
                show_month_hdr,
                app.day_focus,
                selected_date,
            );

            let div_x = body.x + heat_total_w + 1;
            let div_h = heat_rows + u16::from(show_month_hdr);
            for dy in 0..div_h {
                set_cell(buf, div_x, cur_y + dy, '│', BORDER_DIM, BG_CARD);
            }

            let right_x = div_x + 2;
            let right_w = (body.x + body.width).saturating_sub(right_x);
            let axis_lbl_w: u16 = 8;
            let plot_x = right_x + axis_lbl_w;
            let plot_w = right_w.saturating_sub(axis_lbl_w);

            if show_month_hdr {
                let trend_title = if days <= 7 { "Daily" } else { "Daily activity" };
                draw_str(buf, right_x, cur_y, trend_title, TEXT_SECONDARY, BG_CARD);
                let pk_str = format!("peak: {peak_label}");
                if pk_str.len() < right_w.saturating_sub(trend_title.len() as u16 + 2) as usize {
                    let px = (right_x + right_w).saturating_sub(pk_str.len() as u16);
                    draw_str(buf, px, cur_y, &pk_str, TEXT_MUTED, BG_CARD);
                }
            }

            let plot_y = cur_y + u16::from(show_month_hdr);
            draw_sparkline(
                buf,
                right_x,
                plot_x,
                plot_y,
                plot_w,
                spark_rows,
                &bars,
                kind,
                true,
            );

            cur_y = plot_y + heat_rows;
        } else {
            let label_w: u16 = if body.width >= 50 { 7 } else { 4 };
            let grid_x = body.x + label_w;
            let avail_w = body.width.saturating_sub(label_w) as usize;
            let (cell_w, gap) = if weeks == 0 {
                (2, 1)
            } else if weeks * 4 - 1 <= avail_w && days <= 30 {
                (3, 1)
            } else if weeks * 3 - 1 <= avail_w && days <= 90 {
                (2, 1)
            } else if weeks * 2 - 1 <= avail_w {
                (1, 1)
            } else {
                (1, 0)
            };

            let visible_weeks = draw_heatmap(
                buf,
                body.x,
                cur_y,
                body_bottom,
                label_w,
                avail_w,
                cell_w,
                gap,
                weeks,
                grid_start,
                start,
                end,
                range,
                palette,
                kind,
                denom,
                heat_rows <= 4,
                show_month_hdr,
                app.day_focus,
                selected_date,
            );

            cur_y += u16::from(show_month_hdr) + heat_rows;

            if spark_rows > 0 {
                // Gap row doubles as peak annotation row.
                let peak_note = format!("peak: {peak_label}");
                if peak_note.len() < avail_w {
                    let px = grid_x + avail_w.saturating_sub(peak_note.len()) as u16;
                    draw_str(buf, px, cur_y, &peak_note, TEXT_MUTED, BG_CARD);
                }
                cur_y += 1;

                // Slice to the same most-recent weeks if 1y was horizontally cropped.
                let spark_slice = if days > 90 && visible_weeks < bars.len() {
                    &bars[bars.len() - visible_weeks..]
                } else {
                    &bars[..]
                };
                let step = cell_w + gap;
                let grid_w = (visible_weeks * step).saturating_sub(gap).min(avail_w) as u16;
                let plot_w = if days > 90 { grid_w } else { avail_w as u16 };
                draw_sparkline(
                    buf,
                    body.x,
                    grid_x,
                    cur_y,
                    plot_w,
                    spark_rows,
                    spark_slice,
                    kind,
                    false,
                );
                cur_y += spark_rows;
            }
        }

        if show_mix_gap {
            cur_y += 1;
        }

        if show_mix {
            let label_w: u16 = if do_side_by_side {
                4
            } else if body.width >= 50 {
                7
            } else {
                4
            };
            let bar_x = body.x + label_w;
            let bar_w = body.width.saturating_sub(label_w) as usize;
            draw_str(buf, body.x, cur_y, "mix", TEXT_MUTED, BG_CARD);
            for rx in 0..bar_w {
                set_cell(
                    buf,
                    bar_x + rx as u16,
                    cur_y,
                    '━',
                    to_color(EMPTY_CELL_RGB),
                    BG_CARD,
                );
            }

            // Use sum(group_values) as denominator so multi-model sessions don't exceed 100%.
            let group_sum: f64 = all_groups.iter().map(|(_, v)| *v).sum();
            if group_sum > 0.0 && bar_w > 0 {
                let mut seg_vals: Vec<f64> = Vec::new();
                let mut seg_cols: Vec<Rgb> = Vec::new();
                let mut covered = 0.0_f64;
                for k in &palette.ordered_keys {
                    if let Some(&(_, v)) = all_groups.iter().find(|(gk, _)| gk == k) {
                        if v > 0.0 {
                            covered += v;
                            seg_vals.push(v);
                            seg_cols.push(palette.key_colors[k]);
                        }
                    }
                }
                let rest = (group_sum - covered).max(0.0);
                if rest > 0.0 {
                    seg_vals.push(rest);
                    seg_cols.push(palette.other_color);
                }
                let widths = allocate_bar_widths(&seg_vals, bar_w);
                let mut cursor = 0_usize;
                for (w, rgb) in widths.into_iter().zip(seg_cols) {
                    let end_c = (cursor + w).min(bar_w);
                    let col = to_color(rgb);
                    for cx in cursor..end_c {
                        set_cell(buf, bar_x + cx as u16, cur_y, '█', col, BG_CARD);
                    }
                    cursor = end_c;
                }
            }
            cur_y += 1;

            if show_legend {
                let mut x_cur = bar_x;
                let x_limit = bar_x + bar_w as u16;
                let total_groups = all_groups.len();
                let mut shown = 0_usize;

                for k in &palette.ordered_keys {
                    let col = to_color(palette.key_colors[k]);
                    let val = all_groups
                        .iter()
                        .find(|(gk, _)| gk == k)
                        .map(|(_, v)| *v)
                        .unwrap_or(0.0);
                    let pct = if group_sum > 0.0 {
                        ((val / group_sum) * 100.0).round() as i64
                    } else {
                        0
                    };
                    let name = sanitize(swatch_label(k, &palette.ordered_keys));
                    let pct_txt = format!(" {pct}%");
                    let gap_w = if x_cur > bar_x { 2 } else { 0 };
                    let item_w = gap_w + 2 + name.chars().count() + pct_txt.len();
                    let remaining_after = total_groups.saturating_sub(shown + 1);
                    let reserve = if remaining_after > 0 { 10 } else { 0 };
                    if (x_cur as usize) + item_w + reserve > (x_limit as usize) {
                        break;
                    }
                    if gap_w > 0 {
                        x_cur += gap_w as u16;
                    }
                    draw_str(buf, x_cur, cur_y, "● ", col, BG_CARD);
                    x_cur += 2;
                    draw_str(buf, x_cur, cur_y, &name, TEXT_PRIMARY, BG_CARD);
                    x_cur += name.chars().count() as u16;
                    draw_str(buf, x_cur, cur_y, &pct_txt, TEXT_MUTED, BG_CARD);
                    x_cur += pct_txt.len() as u16;
                    shown += 1;
                }
                let omitted = total_groups.saturating_sub(shown);
                if omitted > 0 {
                    let more_txt = if shown == palette.ordered_keys.len() {
                        "● other".to_string()
                    } else {
                        format!("+{omitted} more")
                    };
                    let gap_w = if x_cur > bar_x { 2 } else { 0 };
                    if (x_cur as usize) + gap_w + more_txt.chars().count() <= (x_limit as usize) {
                        x_cur += gap_w as u16;
                        if more_txt.starts_with('●') {
                            draw_str(buf, x_cur, cur_y, "● ", to_color(palette.other_color), BG_CARD);
                            draw_str(buf, x_cur + 2, cur_y, "other", TEXT_SECONDARY, BG_CARD);
                        } else {
                            draw_str(buf, x_cur, cur_y, &more_txt, TEXT_MUTED, BG_CARD);
                        }
                    }
                }
                cur_y += 1;
            }
        }
    }

    if show_inspector {
        if let Some(day) = range.days.get(app.selected_day_idx) {
            render_day_inspector(
                f,
                Rect {
                    x: body.x,
                    y: cur_y,
                    width: body.width,
                    height: 1,
                },
                day,
                kind,
            );
        }
    }
}

/// Draws the calendar heatmap, slicing to the **most recent** weeks when horizontally constrained.
/// Returns the number of visible weeks actually drawn.
#[allow(clippy::too_many_arguments)]
fn draw_heatmap(
    buf: &mut Buffer,
    x0: u16,
    y0: u16,
    max_y: u16,
    label_w: u16,
    avail_w: usize,
    cell_w: usize,
    gap: usize,
    weeks: usize,
    grid_start: chrono::NaiveDate,
    start: chrono::NaiveDate,
    end: chrono::NaiveDate,
    range: &RangeData,
    palette: &Palette,
    kind: Metric,
    denom: f64,
    use_half_block: bool,
    show_month_hdr: bool,
    day_focus: bool,
    selected_date: Option<chrono::NaiveDate>,
) -> usize {
    let grid_x = x0 + label_w;
    let step = cell_w + gap;
    let max_vis_weeks = (avail_w + gap).checked_div(step).unwrap_or(0);
    let visible_weeks = weeks.min(max_vis_weeks);
    let week_start_idx = weeks.saturating_sub(visible_weeks);

    if show_month_hdr {
        let mut last_month: Option<u32> = None;
        let mut last_end_col: isize = -999;
        for col_w in 0..visible_weeks {
            let w = week_start_idx + col_w;
            let mut ld = grid_start + Duration::days((w * 7) as i64);
            if ld < start {
                ld = start;
            }
            if ld > end {
                continue;
            }
            let col_offset = col_w * step;
            if col_offset + 3 > avail_w {
                break;
            }
            let m = ld.month();
            if last_month != Some(m) && (col_offset as isize) >= last_end_col + 2 {
                let mname = MONTHS[(m - 1) as usize];
                draw_str(
                    buf,
                    grid_x + col_offset as u16,
                    y0,
                    mname,
                    TEXT_SECONDARY,
                    BG_CARD,
                );
                last_end_col = (col_offset + 3) as isize;
                last_month = Some(m);
            }
        }
    }

    let heat_y = y0 + u16::from(show_month_hdr);
    let day_cell_color = |d_date: chrono::NaiveDate| -> Option<(Rgb, bool)> {
        if d_date < start || d_date > end {
            return None;
        }
        let dk = day_key_from_date(d_date);
        let day = range.day_idx_by_key.get(&dk).map(|&idx| &range.days[idx]);
        let val = day.map(|d| d.metric_value(kind)).unwrap_or(0.0);
        let is_sel = day_focus && selected_date == Some(d_date);
        if val <= 0.0 {
            return Some((EMPTY_CELL_RGB, is_sel));
        }
        let hue = day_mixed_color(day.unwrap(), palette, kind);
        let t = if denom > 0.0 {
            clamp01((1.0 + val).ln() / denom)
        } else {
            0.0
        };
        Some((mix_rgb(CARD_BG_RGB, hue, 0.30 + 0.70 * t), is_sel))
    };

    if use_half_block {
        let row_labels = ["Mon", "Wed", "Fri", "Sun"];
        for (row_pair, lbl) in row_labels.iter().enumerate() {
            let y = heat_y + row_pair as u16;
            if y >= max_y {
                break;
            }
            draw_str(buf, x0, y, lbl, TEXT_MUTED, BG_CARD);
            let r_top = row_pair * 2;
            let r_bot = r_top + 1;
            for col_w in 0..visible_weeks {
                let w = week_start_idx + col_w;
                let col_offset = col_w * step;
                if col_offset + cell_w > avail_w {
                    break;
                }
                let top_date = grid_start + Duration::days((w * 7 + r_top) as i64);
                let top_info = day_cell_color(top_date);
                let bot_info = if r_bot < 7 {
                    let bot_date = grid_start + Duration::days((w * 7 + r_bot) as i64);
                    day_cell_color(bot_date)
                } else {
                    None
                };
                let (ch, fg, bg) = match (top_info, bot_info) {
                    (Some((tc, ts)), Some((bc, bs))) => {
                        let fc = if ts { CURSOR_RING } else { to_color(tc) };
                        let bgc = if bs { CURSOR_RING } else { to_color(bc) };
                        ('▀', fc, bgc)
                    }
                    (Some((tc, ts)), None) => {
                        let fc = if ts { CURSOR_RING } else { to_color(tc) };
                        ('▀', fc, BG_CARD)
                    }
                    (None, Some((bc, bs))) => {
                        let fc = if bs { CURSOR_RING } else { to_color(bc) };
                        ('▄', fc, BG_CARD)
                    }
                    (None, None) => (' ', BG_CARD, BG_CARD),
                };
                for cx in 0..cell_w {
                    set_cell(buf, grid_x + (col_offset + cx) as u16, y, ch, fg, bg);
                }
            }
        }
    } else {
        for row in 0..7_usize {
            let y = heat_y + row as u16;
            if y >= max_y {
                break;
            }
            let lbl = match row {
                0 => "Mon",
                2 => "Wed",
                4 => "Fri",
                _ => "",
            };
            if !lbl.is_empty() {
                draw_str(buf, x0, y, lbl, TEXT_MUTED, BG_CARD);
            }
            for col_w in 0..visible_weeks {
                let w = week_start_idx + col_w;
                let col_offset = col_w * step;
                if col_offset + cell_w > avail_w {
                    break;
                }
                let d_date = grid_start + Duration::days((w * 7 + row) as i64);
                let Some((rgb, is_sel)) = day_cell_color(d_date) else {
                    continue;
                };
                let col = to_color(rgb);
                for cx in 0..cell_w {
                    let x = grid_x + (col_offset + cx) as u16;
                    if is_sel && (cx == 0 || cx + 1 == cell_w) {
                        set_cell(buf, x, y, '█', CURSOR_RING, BG_CARD);
                    } else {
                        set_cell(buf, x, y, '█', col, BG_CARD);
                    }
                }
            }
        }
    }
    visible_weeks
}

#[allow(clippy::too_many_arguments)]
fn build_spark_bars(
    range: &RangeData,
    palette: &Palette,
    kind: Metric,
    days: usize,
    weeks: usize,
    grid_start: chrono::NaiveDate,
    start: chrono::NaiveDate,
    end: chrono::NaiveDate,
    selected_date: Option<chrono::NaiveDate>,
    day_focus: bool,
    selected_day_idx: usize,
) -> (Vec<(f64, Rgb, bool)>, String) {
    if days <= 90 {
        let mut max_val = 0.0_f64;
        let mut peak_date = start;
        let mut out = Vec::with_capacity(range.days.len());
        for (idx, d) in range.days.iter().enumerate() {
            let v = d.metric_value(kind);
            if v > max_val {
                max_val = v;
                peak_date = d.date;
            }
            let c = if v > 0.0 {
                day_mixed_color(d, palette, kind)
            } else {
                EMPTY_CELL_RGB
            };
            let sel = day_focus && idx == selected_day_idx;
            out.push((v, c, sel));
        }
        let pl = if max_val > 0.0 {
            format!("{} ({})", format_metric(max_val, kind), peak_date.format("%b %d"))
        } else {
            "0".to_string()
        };
        (out, pl)
    } else {
        let mut out = Vec::with_capacity(weeks);
        let mut max_val = 0.0_f64;
        let mut peak_date = start;
        for w in 0..weeks {
            let mut sum = 0.0_f64;
            let mut parts: Vec<(Rgb, f64)> = Vec::new();
            let mut sel = false;
            let w_start = grid_start + Duration::days((w * 7) as i64);
            for r in 0..7 {
                let d_date = w_start + Duration::days(r);
                if d_date < start || d_date > end {
                    continue;
                }
                if day_focus && selected_date == Some(d_date) {
                    sel = true;
                }
                let dk = day_key_from_date(d_date);
                if let Some(&idx) = range.day_idx_by_key.get(&dk) {
                    let day = &range.days[idx];
                    let v = day.metric_value(kind);
                    if v > 0.0 {
                        sum += v;
                        parts.push((day_mixed_color(day, palette, kind), v));
                    }
                }
            }
            if sum > max_val {
                max_val = sum;
                peak_date = w_start.max(start);
            }
            let col = if sum > 0.0 {
                crate::model::weighted_mix(&parts)
            } else {
                EMPTY_CELL_RGB
            };
            out.push((sum, col, sel));
        }
        let pl = if max_val > 0.0 {
            format!("{} (wk {})", format_metric(max_val, kind), peak_date.format("%b %d"))
        } else {
            "0".to_string()
        };
        (out, pl)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sparkline(
    buf: &mut Buffer,
    axis_x: u16,
    plot_x: u16,
    plot_y: u16,
    plot_w: u16,
    spark_rows: u16,
    bars: &[(f64, Rgb, bool)],
    kind: Metric,
    spaced_bars: bool,
) {
    if spark_rows == 0 || plot_w == 0 {
        return;
    }
    for ry in 0..spark_rows {
        for rx in 0..plot_w {
            set_cell(buf, plot_x + rx, plot_y + ry, ' ', TEXT_MUTED, BG_PLOT);
        }
    }

    let max_bar = bars.iter().map(|b| b.0).fold(0.0_f64, f64::max);
    let max_lbl = if max_bar > 0.0 {
        format_metric(max_bar, kind)
    } else {
        "0".to_string()
    };
    let axis_w = plot_x.saturating_sub(axis_x) as usize;
    let lbl_fit: String = max_lbl.chars().take(axis_w.saturating_sub(1)).collect();
    let pad = axis_w.saturating_sub(1 + lbl_fit.len());
    draw_str(buf, axis_x + pad as u16, plot_y, &lbl_fit, TEXT_MUTED, BG_CARD);
    draw_str(
        buf,
        axis_x + axis_w.saturating_sub(2) as u16,
        plot_y + spark_rows - 1,
        "0",
        TEXT_MUTED,
        BG_CARD,
    );

    if bars.is_empty() {
        return;
    }

    let total_eighths = (spark_rows as usize) * 8;
    let nb = bars.len();
    let pw = plot_w as usize;

    let use_gaps = spaced_bars && pw >= nb * 2;
    if use_gaps {
        let gap = usize::from(pw >= nb * 4);
        let bw = ((pw + gap) / nb).saturating_sub(gap).clamp(1, 5);
        let used = nb * bw + nb.saturating_sub(1) * gap;
        let offset_x = (pw.saturating_sub(used)) / 2;
        for (i, &(val, rgb, sel)) in bars.iter().enumerate() {
            let bx = plot_x + (offset_x + i * (bw + gap)) as u16;
            let col = if sel { CURSOR_RING } else { to_color(rgb) };
            let eighths = if val <= 0.0 || max_bar <= 0.0 {
                0
            } else {
                ((val / max_bar) * total_eighths as f64)
                    .round()
                    .clamp(1.0, total_eighths as f64) as usize
            };
            for cx in 0..bw as u16 {
                draw_bar_column(buf, bx + cx, plot_y, spark_rows, eighths, val <= 0.0, col);
            }
        }
    } else {
        // Peak-preserving downsampling ensures spikes & final-day values are never dropped.
        let sampled = downsample_peak(bars, pw);
        for (x_off, (val, rgb, sel)) in sampled.into_iter().enumerate() {
            let col = if sel { CURSOR_RING } else { to_color(rgb) };
            let eighths = if val <= 0.0 || max_bar <= 0.0 {
                0
            } else {
                ((val / max_bar) * total_eighths as f64)
                    .round()
                    .clamp(1.0, total_eighths as f64) as usize
            };
            draw_bar_column(buf, plot_x + x_off as u16, plot_y, spark_rows, eighths, val <= 0.0, col);
        }
    }
}

fn draw_bar_column(
    buf: &mut Buffer,
    x: u16,
    y0: u16,
    rows: u16,
    eighths: usize,
    is_zero: bool,
    col: Color,
) {
    for ry in 0..rows as usize {
        let row_from_bottom = (rows as usize - 1) - ry;
        let row_lo = row_from_bottom * 8;
        let row_hi = row_lo + 8;
        let cell_y = y0 + ry as u16;
        if eighths >= row_hi {
            set_cell(buf, x, cell_y, '█', col, BG_PLOT);
        } else if eighths > row_lo {
            let frac = eighths - row_lo;
            set_cell(
                buf,
                x,
                cell_y,
                SPARK_BLOCKS[frac.saturating_sub(1).min(7)],
                col,
                BG_PLOT,
            );
        } else if ry == rows as usize - 1 && is_zero {
            set_cell(buf, x, cell_y, '▁', to_color(EMPTY_CELL_RGB), BG_PLOT);
        }
    }
}

fn draw_str(buf: &mut Buffer, x: u16, y: u16, s: &str, fg: Color, bg: Color) {
    let max_x = buf.area.x + buf.area.width;
    let max_y = buf.area.y + buf.area.height;
    if y < buf.area.y || y >= max_y {
        return;
    }
    for (cx, ch) in (x..).zip(s.chars()) {
        if cx >= max_x {
            break;
        }
        buf[(cx, y)].set_char(ch).set_fg(fg).set_bg(bg);
    }
}

fn render_day_inspector(f: &mut Frame, area: Rect, day: &DayBucket, kind: Metric) {
    let top_key = match kind {
        Metric::Cost => day
            .cost_by_key
            .iter()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(k, _)| k.as_str()),
        Metric::Tokens => day.tokens_by_key.iter().max_by_key(|a| a.1).map(|(k, _)| k.as_str()),
        Metric::Messages => day
            .messages_by_key
            .iter()
            .max_by_key(|a| a.1)
            .map(|(k, _)| k.as_str()),
        Metric::Sessions => day
            .sessions_by_key
            .iter()
            .max_by_key(|a| a.1)
            .map(|(k, _)| k.as_str()),
    };
    let top_str = top_key
        .map(|k| sanitize(short_name(k)))
        .unwrap_or_else(|| "—".to_string());
    let line = Line::from(vec![
        Span::styled(
            format!(" ▸ {} ", day.date.format("%a %Y-%m-%d")),
            Style::default()
                .fg(BORDER_FOCUS)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                " {} tok · {} sess · {} msgs · {} ",
                format_count_u64(day.tokens),
                format_count_u64(day.sessions),
                format_count_u64(day.messages),
                format_usd(day.total_cost),
            ),
            Style::default().fg(TEXT_PRIMARY),
        ),
        Span::styled(format!(" top: {top_str}"), Style::default().fg(TEXT_SECONDARY)),
    ]);
    f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_ROW_SEL)), area);
}

#[allow(clippy::too_many_arguments)]
fn render_table_card(
    f: &mut Frame,
    area: Rect,
    app: &App,
    range: &RangeData,
    palette: &Palette,
    rows: &[(String, f64)],
    total: f64,
    kind: Metric,
) {
    let title = if app.group_mode == GroupMode::Harness {
        " Breakdown by Harness (Enter to drill) ".to_string()
    } else if !app.nav_stack.is_empty() {
        format!(
            " Breakdown by Model · {} (Esc back · Enter detail) ",
            sanitize(&app.harness_filter)
        )
    } else if app.harness_filter != "all" {
        format!(
            " Breakdown by Model · {} (Enter detail) ",
            sanitize(&app.harness_filter)
        )
    } else {
        " Breakdown by Model (Enter detail) ".to_string()
    };

    let border_col = if !app.day_focus {
        BORDER_DIM
    } else {
        Color::Rgb(36, 42, 54)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_col))
        .title(Span::styled(
            title,
            Style::default()
                .fg(TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(BG_CARD));

    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height < 2 || inner.width < 32 {
        return;
    }

    let visible_rows = inner.height.saturating_sub(1) as usize;
    let show_bar = inner.width >= 88;
    let bar_col_w: usize = if inner.width >= 108 {
        16
    } else if show_bar {
        10
    } else {
        0
    };
    let compact_cols = inner.width < 70;
    let (sess_w, msgs_w, toks_w, cost_w, share_w) = if compact_cols {
        (5, 6, 7, 8, 4)
    } else {
        (7, 8, 9, 10, 5)
    };
    let gap_w = if compact_cols { 1 } else { 2 };
    let gap_str = " ".repeat(gap_w);
    // Exact width calculation: " ▸● " (4) + key_w + 5 cols + 5 gaps + optional (gap + bar)
    let fixed_w = 4
        + sess_w
        + gap_w
        + msgs_w
        + gap_w
        + toks_w
        + gap_w
        + cost_w
        + gap_w
        + share_w
        + gap_w
        + if show_bar { gap_w + bar_col_w } else { 0 };
    let key_w = (inner.width as usize).saturating_sub(fixed_w).clamp(8, 48);

    let accent = metric_accent(kind);
    let col_style = |m: Metric| {
        if m == kind {
            Style::default().fg(accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT_SECONDARY)
        }
    };
    let mut hdr_spans = vec![
        Span::styled(
            format!("    {:<key_w$}{gap_str}", app.group_mode.as_str()),
            Style::default().fg(TEXT_SECONDARY),
        ),
        Span::styled(format!("{:>sess_w$}{gap_str}", "sess"), col_style(Metric::Sessions)),
        Span::styled(format!("{:>msgs_w$}{gap_str}", "msgs"), col_style(Metric::Messages)),
        Span::styled(format!("{:>toks_w$}{gap_str}", "tok"), col_style(Metric::Tokens)),
        Span::styled(format!("{:>cost_w$}{gap_str}", "api-eq"), col_style(Metric::Cost)),
        Span::styled(format!("{:>share_w$}", "shr"), Style::default().fg(TEXT_SECONDARY)),
    ];
    if show_bar {
        hdr_spans.push(Span::raw(gap_str.clone()));
        hdr_spans.push(Span::styled(
            format!("{:<bar_col_w$}", "dist"),
            Style::default().fg(TEXT_SECONDARY),
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(hdr_spans)).style(Style::default().bg(BG_CARD)),
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        },
    );

    if rows.is_empty() {
        f.render_widget(
            Paragraph::new("  (no sessions recorded in this window)")
                .style(Style::default().fg(TEXT_MUTED).bg(BG_CARD)),
            Rect {
                x: inner.x,
                y: inner.y + 1,
                width: inner.width,
                height: 1,
            },
        );
        return;
    }

    let max_val = rows.iter().map(|(_, v)| *v).fold(0.0_f64, f64::max);
    let end_idx = (app.table_offset + visible_rows).min(rows.len());
    for (vi, row_idx) in (app.table_offset..end_idx).enumerate() {
        let (ref key, val) = rows[row_idx];
        let y = inner.y + 1 + vi as u16;
        let is_sel = row_idx == app.table_selected && !app.day_focus;
        let bg = if is_sel { BG_ROW_SEL } else { BG_CARD };
        let rgb = palette
            .key_colors
            .get(key)
            .copied()
            .unwrap_or(palette.other_color);
        let dot_col = to_color(rgb);

        let name_clean = sanitize(key);
        let name_trunc: String = if name_clean.chars().count() > key_w {
            let mut s: String = name_clean.chars().take(key_w.saturating_sub(1)).collect();
            s.push('…');
            s
        } else {
            name_clean
        };

        let sess = format_count_u64(range.group_sessions.get(key).copied().unwrap_or(0));
        let msgs = format_count_u64(range.group_messages.get(key).copied().unwrap_or(0));
        let toks = format_count_u64(range.group_tokens.get(key).copied().unwrap_or(0));
        let raw_cost = range.group_cost.get(key).copied().unwrap_or(0.0);
        let cost_str = format_usd(raw_cost);
        let pct = if total > 0.0 {
            format!("{}%", ((val / total) * 100.0).round() as i64)
        } else {
            "0%".to_string()
        };

        let txt_style = if is_sel {
            Style::default().fg(TEXT_PRIMARY).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT_PRIMARY)
        };
        let num_style = Style::default().fg(if is_sel { TEXT_PRIMARY } else { TEXT_SECONDARY });
        let cost_style = if raw_cost > 0.0 {
            num_style
        } else {
            Style::default().fg(TEXT_MUTED)
        };

        let mut spans = vec![
            Span::styled(
                if is_sel { " ▸" } else { "  " },
                Style::default().fg(BORDER_FOCUS),
            ),
            Span::styled("● ", Style::default().fg(dot_col)),
            Span::styled(format!("{name_trunc:<key_w$}{gap_str}"), txt_style),
            Span::styled(
                format!("{sess:>sess_w$}{gap_str}"),
                if kind == Metric::Sessions { txt_style } else { num_style },
            ),
            Span::styled(
                format!("{msgs:>msgs_w$}{gap_str}"),
                if kind == Metric::Messages { txt_style } else { num_style },
            ),
            Span::styled(
                format!("{toks:>toks_w$}{gap_str}"),
                if kind == Metric::Tokens { txt_style } else { num_style },
            ),
            Span::styled(
                format!("{cost_str:>cost_w$}{gap_str}"),
                if kind == Metric::Cost { txt_style } else { cost_style },
            ),
            Span::styled(format!("{pct:>share_w$}"), num_style),
        ];

        if show_bar {
            let filled = if max_val > 0.0 {
                ((val / max_val) * bar_col_w as f64)
                    .round()
                    .clamp(0.0, bar_col_w as f64) as usize
            } else {
                0
            };
            let rest = bar_col_w.saturating_sub(filled);
            spans.push(Span::raw(gap_str.clone()));
            spans.push(Span::styled("━".repeat(filled), Style::default().fg(dot_col)));
            spans.push(Span::styled(
                "─".repeat(rest),
                Style::default().fg(to_color(EMPTY_CELL_RGB)),
            ));
        }

        f.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
        );
    }

    if rows.len() > visible_rows {
        let info = format!(" {}-{}/{} ", app.table_offset + 1, end_idx, rows.len());
        let iw = info.len() as u16;
        if iw + 2 < area.width {
            f.render_widget(
                Paragraph::new(info).style(Style::default().fg(TEXT_MUTED).bg(BG_CARD)),
                Rect {
                    x: area.x + area.width - iw - 2,
                    y: area.y + area.height - 1,
                    width: iw,
                    height: 1,
                },
            );
        }
    }
}

fn render_footer(f: &mut Frame, area: Rect, app: &App) {
    let hints = if app.day_focus {
        " ←/→ day · d exit day · 1-4 range · tab metric · r refresh · ? help · q quit"
    } else if !app.nav_stack.is_empty() {
        " esc back · j/k row · enter detail · 1-4 range · tab metric · d day · r refresh · q quit"
    } else if area.width < 92 {
        " 1-4 range · tab metric · g grp · f flt · enter drill · d day · ? help · q quit"
    } else {
        " 1-4/←→ range · tab/m metric · g group · f filter · j/k row · enter drill · d day · ? help · q quit"
    };

    let right_badge = app
        .status_msg
        .clone()
        .unwrap_or_else(|| format!("{:.0}ms", app.last_load_ms));
    let badge_str = format!("{right_badge} ");
    let bw = (badge_str.len() as u16).min(area.width);

    f.render_widget(
        Paragraph::new(hints).style(Style::default().fg(TEXT_MUTED).bg(BG_ROOT)),
        Rect {
            x: area.x,
            y: area.y,
            width: area.width.saturating_sub(bw + 1),
            height: 1,
        },
    );
    f.render_widget(
        Paragraph::new(badge_str)
            .alignment(Alignment::Right)
            .style(Style::default().fg(TEXT_SECONDARY).bg(BG_ROOT)),
        Rect {
            x: area.x + area.width - bw,
            y: area.y,
            width: bw,
            height: 1,
        },
    );
}

fn render_detail_modal(
    f: &mut Frame,
    area: Rect,
    range: &RangeData,
    palette: &Palette,
    total: f64,
    kind: Metric,
    key: &str,
) {
    let mw = area.width.saturating_sub(4).clamp(32, 74);
    let mh = area.height.saturating_sub(4).clamp(9, 15);
    let modal = centered_rect(area, mw, mh);
    f.render_widget(Clear, modal);

    let rgb = palette
        .key_colors
        .get(key)
        .copied()
        .unwrap_or(palette.other_color);
    let accent = to_color(rgb);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .title(Span::styled(
            format!(" ● {} ", sanitize(key)),
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(
            Line::from(Span::styled(
                " Esc / Enter to close ",
                Style::default().fg(TEXT_MUTED),
            ))
            .alignment(Alignment::Center),
        )
        .style(Style::default().bg(BG_CARD));

    let inner = block.inner(modal);
    f.render_widget(block, modal);

    let sess = range.group_sessions.get(key).copied().unwrap_or(0);
    let msgs = range.group_messages.get(key).copied().unwrap_or(0);
    let toks = range.group_tokens.get(key).copied().unwrap_or(0);
    let cost = range.group_cost.get(key).copied().unwrap_or(0.0);
    let model_val = match kind {
        Metric::Cost => cost,
        Metric::Tokens => toks as f64,
        Metric::Messages => msgs as f64,
        Metric::Sessions => sess as f64,
    };
    let share = if total > 0.0 {
        (model_val / total) * 100.0
    } else {
        0.0
    };
    let tok_per_msg = if msgs > 0 { toks as f64 / msgs as f64 } else { 0.0 };
    let cost_per_msg = if msgs > 0 { cost / msgs as f64 } else { 0.0 };

    let daily_vals: Vec<(f64, Rgb, bool)> = range
        .days
        .iter()
        .map(|d| {
            let v = match kind {
                Metric::Cost => d.cost_by_key.get(key).copied().unwrap_or(0.0),
                Metric::Tokens => d.tokens_by_key.get(key).copied().unwrap_or(0) as f64,
                Metric::Messages => d.messages_by_key.get(key).copied().unwrap_or(0) as f64,
                Metric::Sessions => d.sessions_by_key.get(key).copied().unwrap_or(0) as f64,
            };
            (v, rgb, false)
        })
        .collect();
    let active_days = daily_vals.iter().filter(|d| d.0 > 0.0).count();
    let peak = daily_vals.iter().map(|d| d.0).fold(0.0_f64, f64::max);

    let lines = vec![
        Line::from(vec![
            Span::styled("  Tokens      ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(
                format!("{:<14}", format_count_u64(toks)),
                Style::default().fg(TEXT_PRIMARY).add_modifier(Modifier::BOLD),
            ),
            Span::styled("Sessions    ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(format_count_u64(sess), Style::default().fg(TEXT_PRIMARY)),
        ]),
        Line::from(vec![
            Span::styled("  Messages    ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(
                format!("{:<14}", format_count_u64(msgs)),
                Style::default().fg(TEXT_PRIMARY),
            ),
            Span::styled("API-eq      ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(
                format_usd(cost),
                Style::default().fg(accent).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Share       ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(
                format!("{:<14}", format!("{share:.1}%")),
                Style::default().fg(TEXT_PRIMARY),
            ),
            Span::styled("Active days ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(
                format!("{active_days}/{}", range.days.len()),
                Style::default().fg(TEXT_PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Tok/msg     ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(
                format!("{:<14}", format_count(tok_per_msg)),
                Style::default().fg(TEXT_PRIMARY),
            ),
            Span::styled("Cost/msg    ", Style::default().fg(TEXT_SECONDARY)),
            Span::styled(format_usd(cost_per_msg), Style::default().fg(TEXT_PRIMARY)),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            format!(
                "  Daily {} trend (peak {})",
                kind.as_str(),
                format_metric(peak, kind)
            ),
            Style::default().fg(TEXT_SECONDARY),
        )),
    ];

    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);

    if inner.height >= 9 && inner.width >= 10 {
        let spark_w = (inner.width - 4) as usize;
        let spark_y = inner.y + 7;
        let sampled = downsample_peak(&daily_vals, spark_w);
        let mut s = String::with_capacity(spark_w);
        for (v, _, _) in sampled {
            if v <= 0.0 || peak <= 0.0 {
                s.push('▁');
            } else {
                let b = ((v / peak) * 7.0).round() as usize;
                s.push(SPARK_BLOCKS[b.min(7)]);
            }
        }
        f.render_widget(
            Paragraph::new(s).style(Style::default().fg(accent).bg(BG_PLOT)),
            Rect {
                x: inner.x + 2,
                y: spark_y,
                width: spark_w as u16,
                height: 1,
            },
        );
    }
}

fn render_help_modal(f: &mut Frame, area: Rect) {
    let modal = centered_rect(
        area,
        56.min(area.width.saturating_sub(4)),
        14.min(area.height.saturating_sub(2)),
    );
    f.render_widget(Clear, modal);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER_FOCUS))
        .title(Span::styled(
            " Keyboard Shortcuts ",
            Style::default()
                .fg(TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        ))
        .title_bottom(
            Line::from(Span::styled(
                " Press ? or Esc to close ",
                Style::default().fg(TEXT_MUTED),
            ))
            .alignment(Alignment::Center),
        )
        .style(Style::default().bg(BG_CARD));
    let inner = block.inner(modal);
    f.render_widget(block, modal);

    let row = |k: &'static str, d: &'static str| {
        Line::from(vec![
            Span::styled(
                format!("  {k:<16}"),
                Style::default()
                    .fg(BORDER_FOCUS)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(d, Style::default().fg(TEXT_PRIMARY)),
        ])
    };
    let lines = vec![
        row("1 / 2 / 3 / 4", "Switch range: 7d, 30d, 90d, 1y"),
        row("← / →  or h / l", "Cycle range (or move day in Day View)"),
        row("Tab / Shift+Tab", "Cycle metric: tokens, sess, msgs, cost"),
        row("m / t", "Next metric"),
        row("g", "Toggle grouping: harness / model"),
        row("f", "Cycle harness filter"),
        row("↑ / ↓  or j / k", "Select row in breakdown table"),
        row("Enter", "Drill into harness models / model detail"),
        row("d", "Toggle Day Inspector cursor on heatmap"),
        row("r", "Refresh live data from disk & cache"),
        row("Esc / Backspace", "Close modal / pop drill-down"),
        row("q / Ctrl-C", "Quit"),
    ];
    f.render_widget(Paragraph::new(lines), inner);
}

fn centered_rect(area: Rect, w: u16, h: u16) -> Rect {
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect {
        x,
        y,
        width: w.min(area.width),
        height: h.min(area.height),
    }
}

fn format_metric(v: f64, kind: Metric) -> String {
    match kind {
        Metric::Cost => format_usd(v),
        _ => format_count(v),
    }
}
