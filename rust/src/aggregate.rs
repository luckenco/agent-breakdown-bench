use crate::model::{
    add_finite_cost, day_key_from_date, weighted_mix, DayKey, GroupMode, Harness, Metric, Rgb,
    SessionRecord, EMPTY_CELL, OTHER_RGB, PALETTE, RANGE_DAYS,
};
use chrono::{Duration, NaiveDate};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct DayBucket {
    pub date: NaiveDate,
    pub day_key: DayKey,
    pub sessions: u64,
    pub messages: u64,
    pub tokens: u64,
    pub total_cost: f64,
    pub cost_by_key: HashMap<String, f64>,
    pub sessions_by_key: HashMap<String, u64>,
    pub messages_by_key: HashMap<String, u64>,
    pub tokens_by_key: HashMap<String, u64>,
}

impl DayBucket {
    fn new(date: NaiveDate) -> Self {
        Self {
            date,
            day_key: day_key_from_date(date),
            sessions: 0,
            messages: 0,
            tokens: 0,
            total_cost: 0.0,
            cost_by_key: HashMap::new(),
            sessions_by_key: HashMap::new(),
            messages_by_key: HashMap::new(),
            tokens_by_key: HashMap::new(),
        }
    }

    pub fn metric_value(&self, kind: Metric) -> f64 {
        match kind {
            Metric::Tokens => self.tokens as f64,
            Metric::Sessions => self.sessions as f64,
            Metric::Messages => self.messages as f64,
            Metric::Cost => self.total_cost,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RangeData {
    pub days: Vec<DayBucket>,
    pub day_idx_by_key: HashMap<DayKey, usize>,
    pub sessions: u64,
    pub total_messages: u64,
    pub total_tokens: u64,
    pub total_cost: f64,
    pub group_cost: HashMap<String, f64>,
    pub group_sessions: HashMap<String, u64>,
    pub group_messages: HashMap<String, u64>,
    pub group_tokens: HashMap<String, u64>,
}

impl RangeData {
    fn empty(num_days: usize, end_date: NaiveDate) -> Self {
        let start = end_date - Duration::days((num_days as i64) - 1);
        let mut days = Vec::with_capacity(num_days);
        let mut day_idx_by_key = HashMap::with_capacity(num_days);
        for i in 0..num_days {
            let d = start + Duration::days(i as i64);
            let b = DayBucket::new(d);
            day_idx_by_key.insert(b.day_key, i);
            days.push(b);
        }
        Self {
            days,
            day_idx_by_key,
            sessions: 0,
            total_messages: 0,
            total_tokens: 0,
            total_cost: 0.0,
            group_cost: HashMap::new(),
            group_sessions: HashMap::new(),
            group_messages: HashMap::new(),
            group_tokens: HashMap::new(),
        }
    }

    pub fn group_values(&self, kind: Metric) -> (Vec<(String, f64)>, f64) {
        let (items, total) = match kind {
            Metric::Cost => (
                self.group_cost
                    .iter()
                    .map(|(k, &v)| (k.clone(), v))
                    .collect(),
                self.total_cost,
            ),
            Metric::Tokens => (
                self.group_tokens
                    .iter()
                    .map(|(k, &v)| (k.clone(), v as f64))
                    .collect(),
                self.total_tokens as f64,
            ),
            Metric::Messages => (
                self.group_messages
                    .iter()
                    .map(|(k, &v)| (k.clone(), v as f64))
                    .collect(),
                self.total_messages as f64,
            ),
            Metric::Sessions => (
                self.group_sessions
                    .iter()
                    .map(|(k, &v)| (k.clone(), v as f64))
                    .collect(),
                self.sessions as f64,
            ),
        };
        let mut sorted: Vec<(String, f64)> = items;
        sorted.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        (sorted, total)
    }

    pub fn group_count(&self, kind: Metric) -> usize {
        match kind {
            Metric::Cost => self.group_cost.len(),
            Metric::Tokens => self.group_tokens.len(),
            Metric::Messages => self.group_messages.len(),
            Metric::Sessions => self.group_sessions.len(),
        }
    }
}

pub fn build_ranges(
    sessions: &[SessionRecord],
    end_date: NaiveDate,
    harness_filter: &str,
    group_mode: GroupMode,
) -> HashMap<usize, RangeData> {
    let allowed: Option<HashSet<&str>> = if harness_filter == "all" {
        None
    } else {
        Some(harness_filter.split(',').collect())
    };

    let mut ranges: HashMap<usize, RangeData> = RANGE_DAYS
        .iter()
        .map(|&d| (d, RangeData::empty(d, end_date)))
        .collect();

    for session in sessions {
        let h_str = session.harness.as_str();
        if let Some(ref set) = allowed {
            if !set.contains(h_str) {
                continue;
            }
        }

        for range in ranges.values_mut() {
            if let Some(&idx) = range.day_idx_by_key.get(&session.start_day) {
                range.sessions += 1;
                let day = &mut range.days[idx];
                day.sessions += 1;
                if group_mode == GroupMode::Harness {
                    *day.sessions_by_key.entry(h_str.to_string()).or_insert(0) += 1;
                    *range.group_sessions.entry(h_str.to_string()).or_insert(0) += 1;
                } else {
                    for mk in &session.models_used {
                        *day.sessions_by_key.entry(mk.clone()).or_insert(0) += 1;
                        *range.group_sessions.entry(mk.clone()).or_insert(0) += 1;
                    }
                }
            }

            for (&dk, act) in &session.activity_by_day {
                let Some(&idx) = range.day_idx_by_key.get(&dk) else {
                    continue;
                };
                range.total_messages = range.total_messages.saturating_add(act.messages);
                range.total_tokens = range.total_tokens.saturating_add(act.tokens);
                add_finite_cost(&mut range.total_cost, act.total_cost);
                let day = &mut range.days[idx];
                day.messages = day.messages.saturating_add(act.messages);
                day.tokens = day.tokens.saturating_add(act.tokens);
                add_finite_cost(&mut day.total_cost, act.total_cost);

                if group_mode == GroupMode::Harness {
                    if act.messages > 0 {
                        let e = day.messages_by_key.entry(h_str.to_string()).or_insert(0);
                        *e = e.saturating_add(act.messages);
                        let ge = range.group_messages.entry(h_str.to_string()).or_insert(0);
                        *ge = ge.saturating_add(act.messages);
                    }
                    if act.tokens > 0 {
                        let e = day.tokens_by_key.entry(h_str.to_string()).or_insert(0);
                        *e = e.saturating_add(act.tokens);
                        let ge = range.group_tokens.entry(h_str.to_string()).or_insert(0);
                        *ge = ge.saturating_add(act.tokens);
                    }
                    if act.total_cost.is_finite() && act.total_cost > 0.0 {
                        let e = day.cost_by_key.entry(h_str.to_string()).or_insert(0.0);
                        add_finite_cost(e, act.total_cost);
                        let ge = range.group_cost.entry(h_str.to_string()).or_insert(0.0);
                        add_finite_cost(ge, act.total_cost);
                    }
                } else {
                    for (mk, &n) in &act.messages_by_model {
                        let e = day.messages_by_key.entry(mk.clone()).or_insert(0);
                        *e = e.saturating_add(n);
                        let ge = range.group_messages.entry(mk.clone()).or_insert(0);
                        *ge = ge.saturating_add(n);
                    }
                    for (mk, &n) in &act.tokens_by_model {
                        let e = day.tokens_by_key.entry(mk.clone()).or_insert(0);
                        *e = e.saturating_add(n);
                        let ge = range.group_tokens.entry(mk.clone()).or_insert(0);
                        *ge = ge.saturating_add(n);
                    }
                    for (mk, &c) in &act.cost_by_model {
                        if c.is_finite() && c > 0.0 {
                            let e = day.cost_by_key.entry(mk.clone()).or_insert(0.0);
                            add_finite_cost(e, c);
                            let ge = range.group_cost.entry(mk.clone()).or_insert(0.0);
                            add_finite_cost(ge, c);
                        }
                    }
                }
            }
        }
    }

    ranges
}

#[derive(Debug, Clone)]
pub struct GraphMetric {
    pub kind: Metric,
    #[allow(dead_code)]
    pub max: f64,
    pub denom: f64,
}

pub fn graph_metric_for_range(range: &RangeData, requested: Metric) -> GraphMetric {
    let try_cost = || {
        let max = range.days.iter().map(|d| d.total_cost).fold(0.0_f64, f64::max);
        (max > 0.0).then(|| GraphMetric {
            kind: Metric::Cost,
            max,
            denom: (1.0 + max).ln(),
        })
    };
    let try_tokens = || {
        let max = range.days.iter().map(|d| d.tokens as f64).fold(0.0_f64, f64::max);
        (max > 0.0).then(|| GraphMetric {
            kind: Metric::Tokens,
            max,
            denom: (1.0 + max).ln(),
        })
    };
    let try_messages = || {
        let max = range
            .days
            .iter()
            .map(|d| d.messages as f64)
            .fold(0.0_f64, f64::max);
        (max > 0.0).then(|| GraphMetric {
            kind: Metric::Messages,
            max,
            denom: (1.0 + max).ln(),
        })
    };

    match requested {
        Metric::Cost => {
            if let Some(m) = try_cost() {
                return m;
            }
            if let Some(m) = try_tokens() {
                return m;
            }
            if let Some(m) = try_messages() {
                return m;
            }
        }
        Metric::Tokens => {
            if let Some(m) = try_tokens() {
                return m;
            }
            if let Some(m) = try_messages() {
                return m;
            }
        }
        Metric::Messages => {
            if let Some(m) = try_messages() {
                return m;
            }
        }
        Metric::Sessions => {}
    }

    let max = range
        .days
        .iter()
        .map(|d| d.sessions as f64)
        .fold(0.0_f64, f64::max);
    GraphMetric {
        kind: Metric::Sessions,
        max,
        denom: (1.0 + max).ln(),
    }
}

#[derive(Debug, Clone)]
pub struct Palette {
    pub key_colors: HashMap<String, Rgb>,
    pub other_color: Rgb,
    pub ordered_keys: Vec<String>,
}

pub fn choose_palette(range: &RangeData, kind: Metric, group_mode: GroupMode, top_n: usize) -> Palette {
    let (sorted, _) = range.group_values(kind);
    let ordered_keys: Vec<String> = sorted.into_iter().take(top_n).map(|(k, _)| k).collect();
    let mut key_colors = HashMap::new();
    for (i, k) in ordered_keys.iter().enumerate() {
        let fixed = if group_mode == GroupMode::Harness {
            Harness::from_str_normalized(k).map(Harness::color)
        } else {
            None
        };
        key_colors.insert(k.clone(), fixed.unwrap_or(PALETTE[i % PALETTE.len()]));
    }
    Palette {
        key_colors,
        other_color: OTHER_RGB,
        ordered_keys,
    }
}

pub fn day_mixed_color(day: &DayBucket, palette: &Palette, kind: Metric) -> Rgb {
    let mut parts: Vec<(Rgb, f64)> = Vec::new();
    let mut other_weight = 0.0_f64;

    match kind {
        Metric::Cost if day.total_cost > 0.0 => {
            for (k, &w) in &day.cost_by_key {
                if let Some(&c) = palette.key_colors.get(k) {
                    parts.push((c, w));
                } else {
                    other_weight += w;
                }
            }
        }
        Metric::Tokens if day.tokens > 0 => {
            for (k, &w) in &day.tokens_by_key {
                if let Some(&c) = palette.key_colors.get(k) {
                    parts.push((c, w as f64));
                } else {
                    other_weight += w as f64;
                }
            }
        }
        Metric::Tokens if day.messages > 0 => {
            for (k, &w) in &day.messages_by_key {
                if let Some(&c) = palette.key_colors.get(k) {
                    parts.push((c, w as f64));
                } else {
                    other_weight += w as f64;
                }
            }
        }
        Metric::Messages if day.messages > 0 => {
            for (k, &w) in &day.messages_by_key {
                if let Some(&c) = palette.key_colors.get(k) {
                    parts.push((c, w as f64));
                } else {
                    other_weight += w as f64;
                }
            }
        }
        _ => {
            for (k, &w) in &day.sessions_by_key {
                if let Some(&c) = palette.key_colors.get(k) {
                    parts.push((c, w as f64));
                } else {
                    other_weight += w as f64;
                }
            }
        }
    }

    if other_weight > 0.0 {
        parts.push((palette.other_color, other_weight));
    }
    if parts.is_empty() {
        EMPTY_CELL
    } else {
        weighted_mix(&parts)
    }
}
