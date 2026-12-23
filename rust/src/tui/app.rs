use crate::aggregate::{build_ranges, graph_metric_for_range, RangeData};
use crate::cli::metric_from_idx;
use crate::model::{GroupMode, Metric, SessionRecord, RANGE_DAYS};
use chrono::NaiveDate;
use std::collections::HashMap;
use std::path::PathBuf;

pub const FILTER_MODES: [&str; 7] = [
    "all",
    "pi",
    "codex",
    "antigravity",
    "claude",
    "omp",
    "opencode",
];

#[derive(Debug, Clone)]
pub struct NavSnapshot {
    pub harness_filter: String,
    pub group_mode: GroupMode,
    pub table_selected: usize,
    pub table_offset: usize,
}

pub struct App {
    pub sessions: Vec<SessionRecord>,
    pub today: NaiveDate,
    #[allow(dead_code)]
    pub sessions_dir: Option<PathBuf>,
    pub range_idx: usize,
    pub mode_idx: usize,
    pub harness_filter: String,
    pub group_mode: GroupMode,
    pub ranges: HashMap<usize, RangeData>,
    pub table_selected: usize,
    pub table_offset: usize,
    pub selected_day_idx: usize,
    pub day_focus: bool,
    pub show_help: bool,
    pub detail_key: Option<String>,
    pub nav_stack: Vec<NavSnapshot>,
    pub last_load_ms: f64,
    pub status_msg: Option<String>,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sessions: Vec<SessionRecord>,
        today: NaiveDate,
        sessions_dir: Option<PathBuf>,
        range_idx: usize,
        mode_idx: usize,
        harness_filter: String,
        group_mode: GroupMode,
        last_load_ms: f64,
    ) -> Self {
        let ranges = build_ranges(&sessions, today, &harness_filter, group_mode);
        let days = RANGE_DAYS[range_idx];
        let selected_day_idx = ranges[&days].days.len().saturating_sub(1);
        Self {
            sessions,
            today,
            sessions_dir,
            range_idx,
            mode_idx,
            harness_filter,
            group_mode,
            ranges,
            table_selected: 0,
            table_offset: 0,
            selected_day_idx,
            day_focus: false,
            show_help: false,
            detail_key: None,
            nav_stack: Vec::new(),
            last_load_ms,
            status_msg: None,
        }
    }

    pub fn current_days(&self) -> usize {
        RANGE_DAYS[self.range_idx]
    }

    pub fn current_metric(&self) -> Metric {
        metric_from_idx(self.mode_idx)
    }

    pub fn current_range(&self) -> &RangeData {
        &self.ranges[&self.current_days()]
    }

    pub fn effective_metric_kind(&self) -> Metric {
        graph_metric_for_range(self.current_range(), self.current_metric()).kind
    }

    pub fn row_keys(&self) -> Vec<String> {
        let kind = self.effective_metric_kind();
        let (rows, _) = self.current_range().group_values(kind);
        rows.into_iter().map(|(k, _)| k).collect()
    }

    pub fn rebuild_ranges(&mut self) {
        self.ranges = build_ranges(&self.sessions, self.today, &self.harness_filter, self.group_mode);
        self.clamp_selection();
    }

    pub fn clamp_selection(&mut self) {
        let n_rows = self.row_keys().len();
        if n_rows == 0 {
            self.table_selected = 0;
            self.table_offset = 0;
        } else {
            self.table_selected = self.table_selected.min(n_rows - 1);
            if self.table_offset > self.table_selected {
                self.table_offset = self.table_selected;
            }
        }
        let n_days = self.current_range().days.len();
        if n_days == 0 {
            self.selected_day_idx = 0;
        } else {
            self.selected_day_idx = self.selected_day_idx.min(n_days - 1);
        }
    }

    pub fn set_range_idx(&mut self, idx: usize) {
        let new_idx = idx % RANGE_DAYS.len();
        if new_idx != self.range_idx {
            self.range_idx = new_idx;
            self.selected_day_idx = self.current_range().days.len().saturating_sub(1);
            self.detail_key = None;
            self.clamp_selection();
        }
    }

    pub fn next_range(&mut self) {
        self.set_range_idx((self.range_idx + 1) % RANGE_DAYS.len());
    }

    pub fn prev_range(&mut self) {
        self.set_range_idx((self.range_idx + RANGE_DAYS.len() - 1) % RANGE_DAYS.len());
    }

    pub fn next_metric(&mut self) {
        self.mode_idx = (self.mode_idx + 1) % 4;
        self.clamp_selection();
    }

    pub fn prev_metric(&mut self) {
        self.mode_idx = (self.mode_idx + 3) % 4;
        self.clamp_selection();
    }

    pub fn toggle_group(&mut self) {
        self.group_mode = match self.group_mode {
            GroupMode::Harness => GroupMode::Model,
            GroupMode::Model => GroupMode::Harness,
        };
        self.table_selected = 0;
        self.table_offset = 0;
        self.detail_key = None;
        self.rebuild_ranges();
    }

    pub fn cycle_harness_filter(&mut self) {
        let cur = FILTER_MODES
            .iter()
            .position(|&m| m == self.harness_filter)
            .unwrap_or(0);
        let next = FILTER_MODES[(cur + 1) % FILTER_MODES.len()];
        self.harness_filter = next.to_string();
        if next != "all" && self.group_mode == GroupMode::Harness {
            self.group_mode = GroupMode::Model;
        }
        self.nav_stack.clear();
        self.table_selected = 0;
        self.table_offset = 0;
        self.detail_key = None;
        self.rebuild_ranges();
    }

    pub fn move_row_down(&mut self) {
        let n = self.row_keys().len();
        if n == 0 {
            return;
        }
        self.table_selected = (self.table_selected + 1).min(n - 1);
    }

    pub fn move_row_up(&mut self) {
        self.table_selected = self.table_selected.saturating_sub(1);
    }

    pub fn move_day_left(&mut self) {
        self.selected_day_idx = self.selected_day_idx.saturating_sub(1);
    }

    pub fn move_day_right(&mut self) {
        let n = self.current_range().days.len();
        if n > 0 {
            self.selected_day_idx = (self.selected_day_idx + 1).min(n - 1);
        }
    }

    pub fn ensure_row_visible(&mut self, visible_rows: usize) {
        let n_rows = self.row_keys().len();
        if visible_rows == 0 || n_rows == 0 {
            self.table_offset = 0;
            return;
        }
        let max_offset = n_rows.saturating_sub(visible_rows);
        if self.table_selected < self.table_offset {
            self.table_offset = self.table_selected;
        } else if self.table_selected >= self.table_offset + visible_rows {
            self.table_offset = self.table_selected + 1 - visible_rows;
        }
        self.table_offset = self.table_offset.min(max_offset);
    }

    pub fn activate_selected(&mut self) {
        let keys = self.row_keys();
        let Some(selected) = keys.get(self.table_selected).cloned() else {
            return;
        };
        if self.group_mode == GroupMode::Harness {
            // Drill down from harness row into model breakdown filtered to that harness.
            self.nav_stack.push(NavSnapshot {
                harness_filter: self.harness_filter.clone(),
                group_mode: self.group_mode,
                table_selected: self.table_selected,
                table_offset: self.table_offset,
            });
            self.harness_filter = selected;
            self.group_mode = GroupMode::Model;
            self.table_selected = 0;
            self.table_offset = 0;
            self.detail_key = None;
            self.rebuild_ranges();
        } else {
            self.detail_key = Some(selected);
        }
    }

    pub fn go_back(&mut self) -> bool {
        if self.show_help {
            self.show_help = false;
            return true;
        }
        if self.detail_key.is_some() {
            self.detail_key = None;
            return true;
        }
        if self.day_focus {
            self.day_focus = false;
            return true;
        }
        if let Some(prev) = self.nav_stack.pop() {
            self.harness_filter = prev.harness_filter;
            self.group_mode = prev.group_mode;
            self.table_selected = prev.table_selected;
            self.table_offset = prev.table_offset;
            self.rebuild_ranges();
            return true;
        }
        false
    }

    pub fn replace_data(&mut self, sessions: Vec<SessionRecord>, today: NaiveDate, load_ms: f64) {
        let prev_date = self
            .current_range()
            .days
            .get(self.selected_day_idx)
            .map(|d| d.date);
        self.sessions = sessions;
        self.today = today;
        self.last_load_ms = load_ms;
        self.status_msg = Some(format!("refreshed in {load_ms:.0}ms"));
        self.rebuild_ranges();

        // Preserve inspected calendar date across midnight rollovers.
        if let Some(d) = prev_date {
            if let Some(idx) = self.current_range().days.iter().position(|b| b.date == d) {
                self.selected_day_idx = idx;
            }
        }
        // Clear detail modal if the model disappeared after refresh.
        if let Some(ref key) = self.detail_key {
            let kind = self.effective_metric_kind();
            let exists = self
                .current_range()
                .group_values(kind)
                .0
                .iter()
                .any(|(k, _)| k == key);
            if !exists {
                self.detail_key = None;
            }
        }
    }
}
