use crate::model::{DayKey, SessionRecord};
use crate::pricing::xdg_cache_dir;
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const CACHE_MAGIC: &[u8; 8] = b"ABTUI003";
pub const CACHE_SCHEMA_VERSION: u32 = 3;
/// Hard cap on cache file payload size (256 MiB) to guard against corrupt/oversized cache DoS.
const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;
const HEADER_LEN: usize = 8 + 4 + 8 + 8; // magic + version + fnv64 checksum + payload_len

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    pub mtime_nanos: u64,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbStamp {
    pub db_mtime: u64,
    pub db_size: u64,
    pub wal_mtime: u64,
    pub wal_size: u64,
}

/// Cached per-file parsed data for Pi and OMP sessions (preserves cross-file dedup).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedPiEvent {
    /// 128-bit hash of `${harness}:${id}/${timestamp}` if present, else 0.
    pub entry_hash: u128,
    /// True for subagent child events belonging to the immediately preceding entry_hash head.
    pub is_child: bool,
    pub day: DayKey,
    pub model_idx: u16,
    pub msgs: u32,
    pub tokens: u64,
    pub cost: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedPiFile {
    pub stamp: FileStamp,
    pub started_day: Option<DayKey>,
    pub models: Vec<String>,
    pub model_change_models: Vec<u16>,
    /// All `(id, timestamp)` entry hashes encountered on non-event lines (or in undated files)
    /// so cross-file deduplication matches JS exactly even on cache hits.
    pub seen_only_hashes: Vec<u128>,
    pub events: Vec<CachedPiEvent>,
}

/// Cached per-file parsed data for Claude Code sessions (preserves cross-file dedup).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedClaudeAssistant {
    pub msg_id_hash: u128,
    pub day: DayKey,
    pub model_idx: u16,
    pub tokens: u64,
    pub cost: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedClaudeUser {
    pub user_key_hash: u128,
    pub day: DayKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedClaudeFile {
    pub stamp: FileStamp,
    pub started_day: Option<DayKey>,
    pub models: Vec<String>,
    pub fallback_model_idx: u16,
    pub assistant_entries: Vec<CachedClaudeAssistant>,
    pub user_entries: Vec<CachedClaudeUser>,
}

/// Cached per-file parsed data for Antigravity (self-contained per conversation).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedSessionFile {
    pub stamp: FileStamp,
    pub session: Option<SessionRecord>,
}

/// Cached Codex rollout token split: [total_tokens, uncached, cached, cache_write, output].
/// uncached == -1 means file was scanned and had no token_count event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedCodexRollout {
    pub stamp: FileStamp,
    pub split: [f64; 5],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedCodexThread {
    pub id: String,
    pub rollout_path: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub tokens_used: f64,
    pub model_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedCodexDb {
    pub stamp: DbStamp,
    pub threads: Vec<CachedCodexThread>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedCodexHistory {
    pub stamp: FileStamp,
    /// `(session_id, ms, ts_raw_bits)` — `ts_raw_bits` matches JS `${obj.session_id}:${obj.ts}` dedup.
    pub prompts: Vec<(String, i64, u64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedOpenCodeDb {
    /// Ordered per-DB stamps `(path, stamp)` so multiple DBs never cancel via XOR/sum.
    pub stamps: Vec<(String, DbStamp)>,
    pub sessions: Vec<SessionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppCache {
    pub version: u32,
    pub pricing_fingerprint: u64,
    pub tz_fingerprint: u64,
    pub pi_files: HashMap<String, CachedPiFile>,
    pub omp_files: HashMap<String, CachedPiFile>,
    pub claude_files: HashMap<String, CachedClaudeFile>,
    pub antigravity_files: HashMap<String, CachedSessionFile>,
    pub codex_dbs: HashMap<String, CachedCodexDb>,
    pub codex_histories: HashMap<String, CachedCodexHistory>,
    pub codex_rollouts: HashMap<String, CachedCodexRollout>,
    /// Fallback split cache indexed by Codex thread ID (used if rollout file is later removed).
    pub codex_thread_splits: HashMap<String, [f64; 5]>,
    pub opencode_dbs: HashMap<String, CachedOpenCodeDb>,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        h ^= word;
        h = h.wrapping_mul(0x100000001b3);
        h = h.rotate_left(17);
    }
    for &b in rem {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn bincode_options() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_CACHE_BYTES)
        .reject_trailing_bytes()
}

impl AppCache {
    pub fn empty(pricing_fingerprint: u64, tz_fingerprint: u64) -> Self {
        Self {
            version: CACHE_SCHEMA_VERSION,
            pricing_fingerprint,
            tz_fingerprint,
            pi_files: HashMap::new(),
            omp_files: HashMap::new(),
            claude_files: HashMap::new(),
            antigravity_files: HashMap::new(),
            codex_dbs: HashMap::new(),
            codex_histories: HashMap::new(),
            codex_rollouts: HashMap::new(),
            codex_thread_splits: HashMap::new(),
            opencode_dbs: HashMap::new(),
        }
    }

    pub fn cache_path() -> PathBuf {
        xdg_cache_dir().join("cache-v3.bin")
    }

    pub fn load(pricing_fingerprint: u64, tz_fingerprint: u64) -> Self {
        Self::load_from_path(&Self::cache_path(), pricing_fingerprint, tz_fingerprint)
    }

    pub fn load_from_path(path: &Path, pricing_fingerprint: u64, tz_fingerprint: u64) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        };
        if meta.len() < HEADER_LEN as u64 || meta.len() > MAX_CACHE_BYTES + HEADER_LEN as u64 {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }
        let Ok(mut file) = fs::File::open(path) else {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        };
        let mut header = [0u8; HEADER_LEN];
        if file.read_exact(&mut header).is_err() {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }
        if &header[0..8] != CACHE_MAGIC {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }
        let version = u32::from_le_bytes(header[8..12].try_into().unwrap());
        if version != CACHE_SCHEMA_VERSION {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }
        let expected_sum = u64::from_le_bytes(header[12..20].try_into().unwrap());
        let payload_len = u64::from_le_bytes(header[20..28].try_into().unwrap());
        if payload_len > MAX_CACHE_BYTES || payload_len + HEADER_LEN as u64 != meta.len() {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }

        let mut payload = Vec::new();
        if payload.try_reserve_exact(payload_len as usize).is_err() {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }
        if file
            .take(payload_len)
            .read_to_end(&mut payload)
            .map(|n| n as u64 != payload_len)
            .unwrap_or(true)
        {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }
        if fnv1a_64(&payload) != expected_sum {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }

        let Ok(cache): Result<AppCache, _> = bincode_options().deserialize(&payload) else {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        };
        if cache.version != CACHE_SCHEMA_VERSION
            || cache.pricing_fingerprint != pricing_fingerprint
            || cache.tz_fingerprint != tz_fingerprint
        {
            return Self::empty(pricing_fingerprint, tz_fingerprint);
        }
        cache
    }

    pub fn save(&self) {
        let dir = xdg_cache_dir();
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        let final_path = Self::cache_path();
        let _ = self.save_to_path(&final_path);
    }

    pub fn save_to_path(&self, final_path: &Path) -> std::io::Result<()> {
        let parent = final_path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp_path = parent.join(format!("cache-v3.{}.tmp", std::process::id()));
        let payload = bincode_options()
            .serialize(self)
            .map_err(std::io::Error::other)?;
        let sum = fnv1a_64(&payload);
        let write_res = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(CACHE_MAGIC)?;
            file.write_all(&CACHE_SCHEMA_VERSION.to_le_bytes())?;
            file.write_all(&sum.to_le_bytes())?;
            file.write_all(&(payload.len() as u64).to_le_bytes())?;
            file.write_all(&payload)?;
            file.flush()?;
            Ok(())
        })();
        if write_res.is_ok() {
            fs::rename(&tmp_path, final_path)?;
            Ok(())
        } else {
            let _ = fs::remove_file(&tmp_path);
            write_res
        }
    }
}
