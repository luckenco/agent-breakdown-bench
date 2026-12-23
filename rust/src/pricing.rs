use crate::cache::CacheFormat;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

// Bump when fallback rates or catalog resolution rules change.
const PRICING_CACHE: CacheFormat = CacheFormat {
    magic: *b"ABPRC001",
    version: 1,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricingTier {
    pub input_tokens_above: f64,
    pub input: Option<f64>,
    pub output: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRate {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub tiers: Vec<PricingTier>,
}

impl ModelRate {
    const fn simple(input: f64, output: f64, cache_read: f64, cache_write: f64) -> Self {
        Self {
            input,
            output,
            cache_read,
            cache_write,
            tiers: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct PricingSnapshot {
    source_hash: u64,
    catalog: PricingCatalog,
}

#[derive(Serialize, Deserialize)]
pub struct PricingCatalog {
    rates: HashMap<String, ModelRate>,
    #[serde(skip)]
    lookup_cache: RwLock<HashMap<String, Option<ModelRate>>>,
    pub fingerprint: u64,
}

impl PricingCatalog {
    pub fn load() -> Self {
        Self::load_from_dirs(catalog_data_dirs(), None)
    }

    pub fn load_cached() -> Self {
        let path = xdg_cache_dir().join("pricing-v1.bin");
        Self::load_from_dirs(catalog_data_dirs(), Some(&path))
    }

    pub(crate) fn load_from_dirs(data_dirs: Vec<PathBuf>, cache_path: Option<&Path>) -> Self {
        let mut sources = Vec::new();
        for dir in data_dirs {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut paths: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
                .collect();
            paths.sort();

            sources.extend(paths.into_iter().filter_map(|path| fs::read_to_string(path).ok()));
        }

        let Some(path) = cache_path.filter(|_| !sources.is_empty()) else {
            return Self::resolve(sources);
        };
        // Order determines first-wins precedence. Hash the exact inputs we would
        // parse, so even same-size edits with preserved mtimes invalidate rates.
        let mut hasher = DefaultHasher::new();
        sources.hash(&mut hasher);
        let source_hash = hasher.finish();
        if let Some(hit) = PRICING_CACHE.read::<PricingSnapshot>(path) {
            if hit.source_hash == source_hash {
                return hit.catalog;
            }
        }
        let snapshot = PricingSnapshot {
            source_hash,
            catalog: Self::resolve(sources),
        };
        let _ = PRICING_CACHE.write(path, &snapshot);
        snapshot.catalog
    }

    fn resolve(sources: Vec<String>) -> Self {
        let mut rates = fallback_pricing();
        let mut fp: u64 = 0x517cc1b727220a95 ^ u64::from(PRICING_CACHE.version);
        for content in sources {
            let Ok(Value::Object(root)) = serde_json::from_str(&content) else {
                continue;
            };
            for group in root.values() {
                let Some(group_map) = group.as_object() else {
                    continue;
                };
                for entry in group_map.values() {
                    let Some(entry_obj) = entry.as_object() else {
                        continue;
                    };
                    let Some(raw_id) = entry_obj.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(cost) = entry_obj.get("cost").and_then(Value::as_object) else {
                        continue;
                    };
                    let inp = cost.get("input").and_then(Value::as_f64).unwrap_or(0.0);
                    let out = cost.get("output").and_then(Value::as_f64).unwrap_or(0.0);
                    // Skip $0 subscription-wrapper entries so underlying API prices win.
                    if inp <= 0.0 && out <= 0.0 {
                        continue;
                    }
                    let cache_read = cost.get("cacheRead").and_then(Value::as_f64).unwrap_or(0.0);
                    let cache_write = cost.get("cacheWrite").and_then(Value::as_f64).unwrap_or(0.0);
                    let mut tiers = Vec::new();
                    if let Some(arr) = cost.get("tiers").and_then(Value::as_array) {
                        for t in arr {
                            let Some(to) = t.as_object() else { continue };
                            let Some(above) = to.get("inputTokensAbove").and_then(Value::as_f64)
                            else {
                                continue;
                            };
                            tiers.push(PricingTier {
                                input_tokens_above: above,
                                input: to.get("input").and_then(Value::as_f64),
                                output: to.get("output").and_then(Value::as_f64),
                                cache_read: to.get("cacheRead").and_then(Value::as_f64),
                                cache_write: to.get("cacheWrite").and_then(Value::as_f64),
                            });
                        }
                    }
                    let rate = ModelRate {
                        input: inp,
                        output: out,
                        cache_read,
                        cache_write,
                        tiers,
                    };
                    let id = raw_id.to_lowercase();
                    rates.entry(id.clone()).or_insert_with(|| rate.clone());
                    if let Some(slash) = id.rfind('/') {
                        let bare = id[slash + 1..].to_string();
                        rates.entry(bare).or_insert(rate);
                    }
                }
            }
        }

        // Fingerprint the resolved pricing catalog contents deterministically so
        // any rate/tier/alias change invalidates the cache reliably.
        let mut sorted_keys: Vec<&String> = rates.keys().collect();
        sorted_keys.sort();
        for k in sorted_keys {
            for b in k.bytes() {
                fp = mix_u64(fp, b as u64);
            }
            if let Some(r) = rates.get(k) {
                fp = mix_u64(fp, r.input.to_bits());
                fp = mix_u64(fp, r.output.to_bits());
                fp = mix_u64(fp, r.cache_read.to_bits());
                fp = mix_u64(fp, r.cache_write.to_bits());
                fp = mix_u64(fp, r.tiers.len() as u64);
                for t in &r.tiers {
                    fp = mix_u64(fp, t.input_tokens_above.to_bits());
                    fp = mix_u64(fp, t.input.unwrap_or(-1.0).to_bits());
                    fp = mix_u64(fp, t.output.unwrap_or(-1.0).to_bits());
                    fp = mix_u64(fp, t.cache_read.unwrap_or(-1.0).to_bits());
                    fp = mix_u64(fp, t.cache_write.unwrap_or(-1.0).to_bits());
                }
            }
        }

        Self {
            rates,
            lookup_cache: RwLock::new(HashMap::new()),
            fingerprint: fp,
        }
    }

    pub fn lookup(&self, model_key: &str) -> Option<ModelRate> {
        if model_key.is_empty() {
            return None;
        }
        if let Ok(guard) = self.lookup_cache.read() {
            if let Some(hit) = guard.get(model_key) {
                return hit.clone();
            }
        }

        let lower_raw = model_key.to_lowercase();
        let lower = lower_raw.strip_prefix('~').unwrap_or(&lower_raw);
        let segments: Vec<&str> = lower.split('/').collect();
        let mut candidates = Vec::with_capacity(3);
        candidates.push(lower.to_string());
        if segments.len() >= 2 {
            candidates.push(segments[1..].join("/"));
        }
        if let Some(last) = segments.last() {
            candidates.push((*last).to_string());
        }

        let mut found = None;
        for raw in candidates {
            if let Some(r) = self.rates.get(&raw) {
                found = Some(r.clone());
                break;
            }
            let stripped = strip_model_suffix(&raw);
            if let Some(r) = self.rates.get(&stripped) {
                found = Some(r.clone());
                break;
            }
        }

        if let Ok(mut guard) = self.lookup_cache.write() {
            guard.insert(model_key.to_string(), found.clone());
        }
        found
    }

    pub fn estimate_api_cost(
        &self,
        model_key: &str,
        uncached_input: f64,
        cache_read: f64,
        cache_write: f64,
        output: f64,
        allow_tiers: bool,
    ) -> f64 {
        let Some(rate) = self.lookup(model_key) else {
            return 0.0;
        };
        let mut in_rate = rate.input;
        let mut out_rate = rate.output;
        let mut cr_rate = rate.cache_read;
        let mut cw_rate = rate.cache_write;

        if allow_tiers && !rate.tiers.is_empty() {
            let prompt_total = uncached_input + cache_read + cache_write;
            for tier in &rate.tiers {
                if prompt_total > tier.input_tokens_above {
                    in_rate = tier.input.unwrap_or(rate.input);
                    out_rate = tier.output.unwrap_or(rate.output);
                    cr_rate = tier.cache_read.unwrap_or(rate.cache_read);
                    cw_rate = tier.cache_write.unwrap_or(rate.cache_write);
                }
            }
        }

        (uncached_input * in_rate
            + cache_read * cr_rate
            + cache_write * cw_rate
            + output * out_rate)
            / 1_000_000.0
    }
}

fn mix_u64(acc: u64, val: u64) -> u64 {
    let mut x = acc ^ val.wrapping_add(0x9e3779b97f4a7c15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58476d1ce4e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

fn strip_model_suffix(raw: &str) -> String {
    let s = strip_effort_suffix(raw);
    let s = strip_date_suffix(s);
    s.strip_suffix("-latest").unwrap_or(s).to_string()
}

fn strip_effort_suffix(raw: &str) -> &str {
    for effort in ["-minimal", "-low", "-medium", "-high", "-xhigh", "-max"] {
        if let Some(base) = raw.strip_suffix(effort) {
            return base.strip_suffix("-tiered").unwrap_or(base);
        }
    }
    raw
}

fn strip_date_suffix(raw: &str) -> &str {
    if raw.len() >= 9 {
        let b = raw.as_bytes();
        let split = raw.len() - 9;
        if b[split] == b'-' && b[split + 1..].iter().all(|c| c.is_ascii_digit()) {
            return &raw[..split];
        }
    }
    raw
}

fn catalog_data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let bun_root = std::env::var_os("BUN_INSTALL")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_DATA_HOME")
                .map(|d| PathBuf::from(d).join("bun"))
                .or_else(|| home.as_ref().map(|h| h.join(".local/share/bun")))
        });
    let mut dirs = Vec::new();
    if let Some(root) = bun_root {
        dirs.push(root.join("install/global/node_modules/@earendil-works/pi-ai/dist/providers/data"));
    }
    dirs
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn traces_root() -> PathBuf {
    home_dir().join("traces")
}

pub fn xdg_cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"))
        .join("agent-breakdown-tui")
}

fn fallback_pricing() -> HashMap<String, ModelRate> {
    let mut m = HashMap::new();
    let tier272 = |i, o, cr, cw| {
        vec![PricingTier {
            input_tokens_above: 272_000.0,
            input: Some(i),
            output: Some(o),
            cache_read: Some(cr),
            cache_write: Some(cw),
        }]
    };
    let mut ins = |k: &str, r: ModelRate| {
        m.insert(k.to_string(), r);
    };

    ins(
        "gpt-6.2-astra",
        ModelRate {
            input: 8.0,
            output: 40.0,
            cache_read: 0.4,
            cache_write: 10.0,
            tiers: tier272(16.0, 60.0, 0.8, 20.0),
        },
    );
    ins(
        "gpt-6.2-sol",
        ModelRate {
            input: 2.0,
            output: 10.0,
            cache_read: 0.1,
            cache_write: 2.5,
            tiers: tier272(4.0, 15.0, 0.2, 5.0),
        },
    );
    ins(
        "gpt-6.1-sol",
        ModelRate {
            input: 2.0,
            output: 10.0,
            cache_read: 0.1,
            cache_write: 2.5,
            tiers: tier272(4.0, 15.0, 0.2, 5.0),
        },
    );
    ins(
        "gpt-6.1-terra",
        ModelRate {
            input: 1.0,
            output: 5.0,
            cache_read: 0.05,
            cache_write: 1.25,
            tiers: tier272(2.0, 7.5, 0.1, 2.5),
        },
    );
    ins(
        "gpt-6-astra",
        ModelRate {
            input: 10.0,
            output: 50.0,
            cache_read: 1.0,
            cache_write: 12.5,
            tiers: tier272(20.0, 75.0, 2.0, 25.0),
        },
    );
    ins(
        "gpt-6-sol",
        ModelRate {
            input: 2.0,
            output: 10.0,
            cache_read: 0.2,
            cache_write: 2.5,
            tiers: tier272(4.0, 15.0, 0.4, 5.0),
        },
    );
    ins("gpt-6-luna", ModelRate::simple(0.1, 0.5, 0.01, 0.125));
    ins(
        "gpt-5.6-sol",
        ModelRate {
            input: 4.0,
            output: 20.0,
            cache_read: 0.4,
            cache_write: 5.0,
            tiers: tier272(8.0, 30.0, 0.8, 10.0),
        },
    );
    ins(
        "gpt-5.6-terra",
        ModelRate {
            input: 2.0,
            output: 12.0,
            cache_read: 0.2,
            cache_write: 2.5,
            tiers: tier272(4.0, 18.0, 0.4, 5.0),
        },
    );
    ins("gpt-5.6-luna", ModelRate::simple(0.2, 1.2, 0.02, 0.25));
    ins("gpt-5.6-cyber", ModelRate::simple(12.5, 75.0, 1.25, 15.625));
    ins(
        "gpt-5.5",
        ModelRate {
            input: 5.0,
            output: 30.0,
            cache_read: 0.5,
            cache_write: 0.0,
            tiers: tier272(10.0, 45.0, 1.0, 0.0),
        },
    );
    ins(
        "gpt-5.4",
        ModelRate {
            input: 2.5,
            output: 15.0,
            cache_read: 0.25,
            cache_write: 0.0,
            tiers: tier272(5.0, 22.5, 0.5, 0.0),
        },
    );
    ins("gpt-5.4-mini", ModelRate::simple(0.75, 4.5, 0.075, 0.0));
    ins("gpt-5.3-codex", ModelRate::simple(1.75, 14.0, 0.175, 0.0));
    ins("codex-auto-review", ModelRate::simple(1.75, 14.0, 0.175, 0.0));
    ins("gpt-5.2", ModelRate::simple(1.75, 14.0, 0.175, 0.0));
    ins("gpt-5.1", ModelRate::simple(1.25, 10.0, 0.125, 0.0));
    ins("gpt-5", ModelRate::simple(1.25, 10.0, 0.125, 0.0));
    ins("gpt-5-mini", ModelRate::simple(0.25, 2.0, 0.025, 0.0));
    ins("o3", ModelRate::simple(2.0, 8.0, 0.5, 0.0));
    ins("claude-opus-5-5", ModelRate::simple(4.0, 20.0, 0.2, 5.0));
    ins("claude-opus-5", ModelRate::simple(5.0, 25.0, 0.5, 6.25));
    ins("claude-opus-4-8", ModelRate::simple(5.0, 25.0, 0.5, 6.25));
    ins("claude-opus-4-7", ModelRate::simple(5.0, 25.0, 0.5, 6.25));
    ins("claude-opus-4-6", ModelRate::simple(5.0, 25.0, 0.5, 6.25));
    ins("claude-opus-4-5", ModelRate::simple(5.0, 25.0, 0.5, 6.25));
    ins("claude-fable-5-2", ModelRate::simple(8.0, 40.0, 0.2, 10.0));
    ins("claude-fable-5-1", ModelRate::simple(10.0, 50.0, 0.25, 12.5));
    ins("claude-fable-5", ModelRate::simple(10.0, 50.0, 1.0, 12.5));
    ins("claude-sonnet-5-5", ModelRate::simple(2.0, 10.0, 0.1, 2.5));
    ins("claude-sonnet-5", ModelRate::simple(2.0, 10.0, 0.2, 2.5));
    ins("claude-sonnet-4-6", ModelRate::simple(3.0, 15.0, 0.3, 3.75));
    ins("claude-sonnet-4-5", ModelRate::simple(3.0, 15.0, 0.3, 3.75));
    ins(
        "claude-haiku-5-5",
        ModelRate {
            input: 0.1,
            output: 0.5,
            cache_read: 0.01,
            cache_write: 0.125,
            tiers: vec![PricingTier {
                input_tokens_above: 100_000.0,
                input: Some(0.5),
                output: Some(2.5),
                cache_read: Some(0.05),
                cache_write: Some(0.625),
            }],
        },
    );
    ins("claude-haiku-4-5", ModelRate::simple(1.0, 5.0, 0.1, 1.25));
    ins("gemini-4-argon", ModelRate::simple(4.0, 20.0, 0.2, 0.0));
    ins("gemini-4-carbon", ModelRate::simple(4.0, 20.0, 0.2, 0.0));
    ins("gemini-4-neon", ModelRate::simple(3.0, 15.0, 0.15, 0.0));
    ins("gemini-4-hydrogen", ModelRate::simple(1.5, 7.5, 0.075, 0.0));
    ins(
        "gemini-pro-orchestrator",
        ModelRate::simple(4.0, 20.0, 0.2, 0.0),
    );
    ins(
        "gemini-pro-orchestrator-argon",
        ModelRate::simple(4.0, 20.0, 0.2, 0.0),
    );
    ins(
        "gemini-pro-orchestrator-neon",
        ModelRate::simple(3.0, 15.0, 0.15, 0.0),
    );
    ins("gemini-3.5-flash", ModelRate::simple(1.5, 9.0, 0.15, 0.0));
    ins(
        "gemini-3.1-pro-preview",
        ModelRate::simple(2.0, 12.0, 0.2, 0.0),
    );
    ins("gemini-2.5-pro", ModelRate::simple(0.75, 3.75, 0.075, 0.0));
    ins("gemini-2.5-flash", ModelRate::simple(0.3, 2.5, 0.03, 0.0));
    m
}
