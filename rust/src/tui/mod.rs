pub mod app;
pub mod ui;

use crate::cache::AppCache;
use crate::model::{tz_fingerprint, GroupMode};
use crate::pricing::PricingCatalog;
use crate::tui::app::App;
use crossterm::cursor::Show;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::ExecutableCommand;
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static TERM_ACTIVE: AtomicBool = AtomicBool::new(false);

fn restore_terminal() {
    if TERM_ACTIVE.swap(false, Ordering::SeqCst) {
        // Attempt every cleanup step independently without short-circuiting on errors.
        let mut stdout = io::stdout();
        let _ = stdout.execute(Show);
        let _ = stdout.execute(LeaveAlternateScreen);
        let _ = stdout.flush();
        let _ = disable_raw_mode();
    }
}

struct TermGuard;

impl Drop for TermGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Processes a single key event; returns `true` if the event loop should exit.
pub fn handle_key_event(
    app: &mut App,
    key: KeyEvent,
    pricing: Option<&PricingCatalog>,
    sessions_dir: Option<&PathBuf>,
) -> bool {
    if key.kind != KeyEventKind::Press {
        return false;
    }
    app.status_msg = None;

    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return true;
    }

    // While Help modal is open, swallow background keys (range/filter/group/etc.).
    if app.show_help {
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => return true,
            KeyCode::Char('?') | KeyCode::Esc | KeyCode::Enter | KeyCode::Backspace => {
                app.show_help = false;
            }
            _ => {}
        }
        return false;
    }

    // While Detail modal is open, swallow background keys.
    if app.detail_key.is_some() {
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => return true,
            KeyCode::Esc | KeyCode::Enter | KeyCode::Backspace => {
                app.detail_key = None;
            }
            KeyCode::Char('?') => {
                app.detail_key = None;
                app.show_help = true;
            }
            _ => {}
        }
        return false;
    }

    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => return true,
        KeyCode::Char('?') => app.show_help = true,
        KeyCode::Esc | KeyCode::Backspace => {
            if !app.go_back() && key.code == KeyCode::Esc {
                return true;
            }
        }
        KeyCode::Char('1') => app.set_range_idx(0),
        KeyCode::Char('2') => app.set_range_idx(1),
        KeyCode::Char('3') => app.set_range_idx(2),
        KeyCode::Char('4') => app.set_range_idx(3),
        KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('H') => {
            if app.day_focus {
                app.move_day_left();
            } else {
                app.prev_range();
            }
        }
        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('L') => {
            if app.day_focus {
                app.move_day_right();
            } else {
                app.next_range();
            }
        }
        KeyCode::Tab
        | KeyCode::Char('m')
        | KeyCode::Char('M')
        | KeyCode::Char('t')
        | KeyCode::Char('T') => app.next_metric(),
        KeyCode::BackTab => app.prev_metric(),
        KeyCode::Char('g') | KeyCode::Char('G') => app.toggle_group(),
        KeyCode::Char('f') | KeyCode::Char('F') => app.cycle_harness_filter(),
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
            app.day_focus = false;
            app.move_row_down();
        }
        KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
            app.day_focus = false;
            app.move_row_up();
        }
        KeyCode::Enter => {
            if !app.day_focus {
                app.activate_selected();
            }
        }
        KeyCode::Char('d') | KeyCode::Char('D') => {
            app.day_focus = !app.day_focus;
        }
        KeyCode::Char('r') | KeyCode::Char('R') => {
            if let Some(pricing) = pricing {
                let t0 = Instant::now();
                let tz_fp = tz_fingerprint();
                let mut cache = if sessions_dir.is_some() {
                    AppCache::empty(pricing.fingerprint, tz_fp)
                } else {
                    AppCache::load(pricing.fingerprint, tz_fp)
                };
                let (today, sessions, dirty) =
                    crate::load_all_sessions(sessions_dir, pricing, &mut cache);
                if dirty && sessions_dir.is_none() {
                    cache.save();
                }
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                app.replace_data(sessions, today, ms);
            }
        }
        _ => {}
    }
    false
}

pub fn run_interactive(
    mut app: App,
    pricing: &PricingCatalog,
    sessions_dir: Option<&PathBuf>,
) -> io::Result<()> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    // Activate guard immediately before entering raw mode so any subsequent error restores cleanly.
    TERM_ACTIVE.store(true, Ordering::SeqCst);
    let _guard = TermGuard;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    stdout.execute(EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    // Draw initially, then block on event::read() (0% CPU when idle, instant redraw on event/resize).
    terminal.draw(|f| ui::render(f, &mut app))?;
    loop {
        let mut needs_draw = false;
        match event::read()? {
            Event::Key(key) => {
                if handle_key_event(&mut app, key, Some(pricing), sessions_dir) {
                    break;
                }
                needs_draw = true;
            }
            Event::Resize(_, _) => {
                needs_draw = true;
            }
            _ => {}
        }
        if needs_draw {
            terminal.draw(|f| ui::render(f, &mut app))?;
        }
    }

    Ok(())
}

/// Renders a crisp non-interactive truecolor ANSI snapshot using ratatui's TestBackend.
#[allow(clippy::too_many_arguments)]
pub fn render_once_snapshot(
    sessions: Vec<crate::model::SessionRecord>,
    today: chrono::NaiveDate,
    sessions_dir: Option<PathBuf>,
    range_idx: usize,
    mode_idx: usize,
    harness_filter: String,
    group_mode: GroupMode,
    load_ms: f64,
    width: u16,
    height: u16,
) -> String {
    let mut app = App::new(
        sessions,
        today,
        sessions_dir,
        range_idx,
        mode_idx,
        harness_filter,
        group_mode,
        load_ms,
    );
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("TestBackend init");
    terminal
        .draw(|f| ui::render(f, &mut app))
        .expect("TestBackend draw");
    buffer_to_ansi(terminal.backend().buffer())
}

fn buffer_to_ansi(buf: &Buffer) -> String {
    let mut out = String::with_capacity((buf.area.width as usize) * (buf.area.height as usize) * 8);
    for y in 0..buf.area.height {
        let mut cur_fg: Option<Color> = None;
        let mut cur_bg: Option<Color> = None;
        let mut cur_bold = false;
        for x in 0..buf.area.width {
            let cell = &buf[(x, y)];
            let fg = cell.fg;
            let bg = cell.bg;
            let bold = cell.modifier.contains(Modifier::BOLD);
            if cur_fg != Some(fg) || cur_bg != Some(bg) || cur_bold != bold {
                out.push_str("\x1b[0m");
                if bold {
                    out.push_str("\x1b[1m");
                }
                push_fg(&mut out, fg);
                push_bg(&mut out, bg);
                cur_fg = Some(fg);
                cur_bg = Some(bg);
                cur_bold = bold;
            }
            out.push_str(cell.symbol());
        }
        out.push_str("\x1b[0m\n");
    }
    let _ = io::stdout().flush();
    out
}

fn push_fg(out: &mut String, c: Color) {
    if let Color::Rgb(r, g, b) = c {
        out.push_str(&format!("\x1b[38;2;{r};{g};{b}m"));
    }
}

fn push_bg(out: &mut String, c: Color) {
    if let Color::Rgb(r, g, b) = c {
        out.push_str(&format!("\x1b[48;2;{r};{g};{b}m"));
    }
}
