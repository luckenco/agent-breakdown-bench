use chrono::{Datelike, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[allow(dead_code)]
pub const HARNESS_ORDER: [&str; 6] = ["pi", "codex", "antigravity", "claude", "omp", "opencode"];
pub const RANGE_DAYS: [usize; 4] = [7, 30, 90, 365];
pub const MAX_RANGE_DAYS: i64 = 365;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Harness {
    Pi,
    Codex,
    Antigravity,
    Claude,
    Omp,
    OpenCode,
}

impl Harness {
    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Harness::Pi => "pi",
            Harness::Codex => "codex",
            Harness::Antigravity => "antigravity",
            Harness::Claude => "claude",
            Harness::Omp => "omp",
            Harness::OpenCode => "opencode",
        }
    }

    pub fn from_str_normalized(s: &str) -> Option<Self> {
        match s {
            "pi" => Some(Harness::Pi),
            "codex" => Some(Harness::Codex),
            "antigravity" | "agy" | "antigravity-cli" => Some(Harness::Antigravity),
            "claude" | "claude-code" => Some(Harness::Claude),
            "omp" => Some(Harness::Omp),
            "opencode" => Some(Harness::OpenCode),
            _ => None,
        }
    }

    pub fn color(self) -> Rgb {
        match self {
            Harness::Pi => Rgb::new(64, 196, 99),
            Harness::Codex => Rgb::new(47, 129, 247),
            Harness::Antigravity => Rgb::new(163, 113, 247),
            Harness::Claude => Rgb::new(255, 159, 10),
            Harness::Omp => Rgb::new(244, 67, 54),
            Harness::OpenCode => Rgb::new(56, 189, 248),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupMode {
    Harness,
    Model,
}

impl GroupMode {
    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            GroupMode::Harness => "harness",
            GroupMode::Model => "model",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Metric {
    Tokens,
    Sessions,
    Messages,
    Cost,
}

impl Metric {
    pub fn all() -> [Metric; 4] {
        [Metric::Tokens, Metric::Sessions, Metric::Messages, Metric::Cost]
    }

    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Metric::Tokens => "tokens",
            Metric::Sessions => "sessions",
            Metric::Messages => "messages",
            Metric::Cost => "cost",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Metric::Tokens => "tok",
            Metric::Sessions => "sess",
            Metric::Messages => "msg",
            Metric::Cost => "cost",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

pub const CARD_BG: Rgb = Rgb::new(20, 23, 29);
pub const EMPTY_CELL: Rgb = Rgb::new(30, 36, 46);
pub const OTHER_RGB: Rgb = Rgb::new(145, 152, 161);

pub const PALETTE: [Rgb; 6] = [
    Rgb::new(64, 196, 99),
    Rgb::new(47, 129, 247),
    Rgb::new(163, 113, 247),
    Rgb::new(255, 159, 10),
    Rgb::new(244, 67, 54),
    Rgb::new(56, 189, 248),
];

pub fn clamp01(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

pub fn mix_rgb(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let r = (a.r as f64 + (b.r as f64 - a.r as f64) * t).round() as u8;
    let g = (a.g as f64 + (b.g as f64 - a.g as f64) * t).round() as u8;
    let bl = (a.b as f64 + (b.b as f64 - a.b as f64) * t).round() as u8;
    Rgb::new(r, g, bl)
}

pub fn weighted_mix(parts: &[(Rgb, f64)]) -> Rgb {
    let mut total = 0.0_f64;
    let mut r = 0.0_f64;
    let mut g = 0.0_f64;
    let mut b = 0.0_f64;
    for &(color, weight) in parts {
        if !weight.is_finite() || weight <= 0.0 {
            continue;
        }
        total += weight;
        r += color.r as f64 * weight;
        g += color.g as f64 * weight;
        b += color.b as f64 * weight;
    }
    if total <= 0.0 {
        return EMPTY_CELL;
    }
    Rgb::new(
        (r / total).round() as u8,
        (g / total).round() as u8,
        (b / total).round() as u8,
    )
}

/// Compact YYYYMMDD integer representing a local calendar date.
pub type DayKey = i32;

#[inline]
pub fn day_key_from_date(d: NaiveDate) -> DayKey {
    let y = d.year().clamp(1, 9999);
    y * 10_000 + d.month() as i32 * 100 + d.day() as i32
}

#[inline]
pub fn add_finite_cost(dst: &mut f64, delta: f64) {
    if delta.is_finite() && delta > 0.0 {
        let sum = *dst + delta;
        if sum.is_finite() {
            *dst = sum;
        }
    }
}

#[inline]
pub fn day_key_from_epoch_ms(ms: i64) -> Option<DayKey> {
    // Guard against extreme epoch values that can panic inside chrono timezone offset conversion.
    const MIN_SAFE_MS: i64 = -62_100_000_000_000; // ~0002 UTC
    const MAX_SAFE_MS: i64 = 253_370_000_000_000; // ~9998 UTC
    if !(MIN_SAFE_MS..=MAX_SAFE_MS).contains(&ms) {
        return None;
    }
    let dt = Local.timestamp_millis_opt(ms).single()?;
    let d = dt.date_naive();
    if !(1..=9999).contains(&d.year()) {
        return None;
    }
    Some(day_key_from_date(d))
}

#[inline]
pub fn day_key_from_rfc3339(s: &str) -> Option<DayKey> {
    let dt = chrono::DateTime::parse_from_rfc3339(s).ok()?;
    let d = dt.with_timezone(&Local).date_naive();
    if !(1..=9999).contains(&d.year()) {
        return None;
    }
    Some(day_key_from_date(d))
}

pub fn today_local() -> NaiveDate {
    Local::now().date_naive()
}

/// Computes a deterministic fingerprint of the current local timezone / DST offsets
/// so changing `TZ` invalidates cached local day keys.
pub fn tz_fingerprint() -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |acc: &mut u64, v: u64| {
        *acc ^= v;
        *acc = acc.wrapping_mul(0x100000001b3);
    };
    if let Ok(tz) = std::env::var("TZ") {
        for b in tz.bytes() {
            mix(&mut h, b as u64);
        }
    }
    mix(&mut h, 0xfe);
    if let Ok(link) = std::fs::read_link("/etc/localtime") {
        for b in link.to_string_lossy().bytes() {
            mix(&mut h, b as u64);
        }
    }
    mix(&mut h, 0xff);
    let now = Local::now();
    mix(&mut h, now.offset().local_minus_utc() as i64 as u64);
    for (m, d) in [(1, 15), (7, 15)] {
        if let Some(nd) = NaiveDate::from_ymd_opt(now.year(), m, d) {
            if let Some(ndt) = nd.and_hms_opt(12, 0, 0) {
                if let Some(dt) = Local.from_local_datetime(&ndt).single() {
                    mix(&mut h, dt.offset().local_minus_utc() as i64 as u64);
                }
            }
        }
    }
    h
}

pub fn model_key_from_parts(provider: Option<&str>, model: Option<&str>) -> Option<String> {
    let p = provider.map(str::trim).unwrap_or("");
    let m = model.map(str::trim).unwrap_or("");
    if p.is_empty() && m.is_empty() {
        return None;
    }
    if p.is_empty() {
        return Some(m.to_string());
    }
    if m.is_empty() {
        return Some(p.to_string());
    }
    if let Some(rest) = m.strip_prefix(p) {
        if rest.starts_with('/') {
            return Some(m.to_string());
        }
    }
    let mut out = String::with_capacity(p.len() + 1 + m.len());
    out.push_str(p);
    out.push('/');
    out.push_str(m);
    Some(out)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct DayActivity {
    pub messages: u64,
    pub tokens: u64,
    pub total_cost: f64,
}

impl DayActivity {
    fn add(&mut self, delta: Self) {
        self.messages = self.messages.saturating_add(delta.messages);
        self.tokens = self.tokens.saturating_add(delta.tokens);
        add_finite_cost(&mut self.total_cost, delta.total_cost);
    }
}

type DailyActivity = HashMap<DayKey, DayActivity>;

/// A single model shares the session's daily totals. In multi-model sessions
/// even models with no activity count towards the model's session count.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SessionModels {
    Empty,
    Single(String),
    Multiple(HashMap<String, DailyActivity>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub harness: Harness,
    pub start_day: DayKey,
    pub models: SessionModels,
    pub activity_by_day: DailyActivity,
}

impl SessionRecord {
    pub fn new(harness: Harness, start_day: DayKey) -> Self {
        Self {
            harness,
            start_day,
            models: SessionModels::Empty,
            activity_by_day: HashMap::new(),
        }
    }

    pub fn note_model(&mut self, key: &str) {
        self.record(key, None);
    }

    pub fn add(&mut self, day: DayKey, key: &str, messages: u64, tokens: u64, cost: f64) {
        let delta = DayActivity { messages, tokens, total_cost: cost };
        self.record(key, Some((day, delta)));
    }

    fn record(&mut self, key: &str, event: Option<(DayKey, DayActivity)>) {
        match &mut self.models {
            SessionModels::Empty => self.models = SessionModels::Single(key.to_owned()),
            SessionModels::Single(first) if first != key => {
                // All activity so far belongs to the first model. Keep the
                // session totals in event order, including floating-point costs.
                let mut models = HashMap::with_capacity(2);
                models.insert(std::mem::take(first), self.activity_by_day.clone());
                self.models = SessionModels::Multiple(models);
            }
            _ => {}
        }
        if let SessionModels::Multiple(models) = &mut self.models {
            let days = match models.get_mut(key) {
                Some(days) => days,
                None => models.entry(key.to_owned()).or_default(),
            };
            if let Some((day, delta)) = event {
                days.entry(day).or_default().add(delta);
            }
        }
        if let Some((day, delta)) = event {
            self.activity_by_day.entry(day).or_default().add(delta);
        }
    }
}

pub fn format_count(n: f64) -> String {
    if !n.is_finite() || n == 0.0 {
        return "0".to_string();
    }
    if n >= 1_000_000_000.0 {
        return format!("{:.1}B", n / 1_000_000_000.0);
    }
    if n >= 1_000_000.0 {
        return format!("{:.1}M", n / 1_000_000.0);
    }
    if n >= 10_000.0 {
        return format!("{:.1}K", n / 1_000.0);
    }
    let rounded = n.round() as i64;
    format_with_commas(rounded)
}

pub fn format_count_u64(n: u64) -> String {
    format_count(n as f64)
}

fn format_with_commas(n: i64) -> String {
    let s = n.to_string();
    let (sign, digits) = if let Some(rest) = s.strip_prefix('-') {
        ("-", rest)
    } else {
        ("", s.as_str())
    };
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    out.push_str(sign);
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn format_usd(cost: f64) -> String {
    if !cost.is_finite() || cost <= 0.0 {
        return "$0.00".to_string();
    }
    if cost >= 1.0 {
        return format!("${:.2}", cost);
    }
    if cost >= 0.1 {
        return format!("${:.3}", cost);
    }
    format!("${:.4}", cost)
}

/// Deterministic 128-bit hash for cross-file deduplication keys in cache.
/// Combines two independent 64-bit mixing functions (FNV-1a 64 + SplitMix/Wy-style mixer)
/// over the bytes and length so collision probability is negligible across millions of entries.
pub fn hash_key_128(bytes: &[u8]) -> u128 {
    // Lane 1: FNV-1a 64-bit
    let mut h1: u64 = 0xcbf29ce484222325;
    // Lane 2: independent seed + prime
    let mut h2: u64 = 0x9e3779b97f4a7c15 ^ (bytes.len() as u64).wrapping_mul(0xbf58476d1ce4e5b9);
    for &b in bytes {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 = (h2 ^ (b as u64)).wrapping_mul(0x94d049bb133111eb);
        h2 = h2.rotate_left(17) ^ (b as u64).wrapping_mul(0x517cc1b727220a95);
    }
    // Finalize both lanes
    h1 ^= h1 >> 30;
    h1 = h1.wrapping_mul(0xbf58476d1ce4e5b9);
    h1 ^= h1 >> 27;
    h1 = h1.wrapping_mul(0x94d049bb133111eb);
    h1 ^= h1 >> 31;

    h2 ^= h2 >> 32;
    h2 = h2.wrapping_mul(0xd6e8feb86659fd93);
    h2 ^= h2 >> 32;
    ((h1 as u128) << 64) | (h2 as u128)
}
