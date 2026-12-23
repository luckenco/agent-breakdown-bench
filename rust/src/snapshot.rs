use crate::activity::ActivityIndex;
use crate::cache::{AppCache, CacheFormat, DbStamp, FileStamp, CACHE_SCHEMA_VERSION};
use crate::model::{tz_fingerprint, DayKey};
use crate::parsers::{antigravity, codex, db_stamp, file_stamp, session_files, WalkedFile};
use crate::pricing::{home_dir, traces_root, xdg_cache_dir, PricingCatalog};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const ACTIVITY_CACHE: CacheFormat = CacheFormat {
    magic: *b"ABACT001",
    version: CACHE_SCHEMA_VERSION,
};

/// The same ordered inputs drive both validation and parsing. In particular,
/// discovery still applies root precedence, compact transcript selection and
/// the local-date cutoff before comparing against the previous scan.
#[derive(PartialEq, Serialize, Deserialize)]
pub struct Inputs {
    pub cutoff: DayKey,
    pub pricing: u64,
    pub tz: u64,
    pub pi: Vec<WalkedFile>,
    pub omp: Vec<WalkedFile>,
    pub claude: Vec<WalkedFile>,
    pub ag: Vec<WalkedFile>,
    pub codex_dbs: Vec<(PathBuf, DbStamp)>,
    pub histories: Vec<WalkedFile>,
    pub opencode_dbs: Vec<(PathBuf, DbStamp)>,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    inputs: Inputs,
    rollouts: Vec<codex::RolloutSource>,
    // Missing Codex rollouts can use a prior thread split from the event cache.
    event_cache: Option<FileStamp>,
    index: ActivityIndex,
}

fn databases(paths: [PathBuf; 2]) -> Vec<(PathBuf, DbStamp)> {
    paths
        .into_iter()
        .filter_map(|path| {
            let stamp = db_stamp(&path)?;
            Some((path, stamp))
        })
        .collect()
}

impl Inputs {
    /// Prepare a candidate while the files are being checked. `prepare` must
    /// have no side effects: any mismatched input discards its result.
    pub fn discover<T: Send>(
        cutoff: DayKey,
        prepare: impl FnOnce(ActivityIndex) -> T + Send,
    ) -> (Self, PricingCatalog, Option<T>) {
        let home = home_dir();
        let traces = traces_root();
        let pi_roots = [home.join(".pi/agent/sessions"), traces.join("pi/sessions")];
        let omp_roots = [home.join(".omp/agent/sessions"), traces.join("omp/sessions")];
        let ag_roots = [
            home.join(".gemini/antigravity-cli/brain"),
            home.join(".gemini/antigravity/brain"),
            traces.join("antigravity-cli/transcripts"),
            traces.join("antigravity/transcripts"),
        ];
        let claude_roots = [home.join(".claude/projects"), traces.join("claude/projects")];
        let cache_dir = xdg_cache_dir();
        let mut pi = Vec::new();
        let mut omp = Vec::new();
        let mut claude = Vec::new();
        let mut ag = Vec::new();
        let mut candidate = None;
        let pricing = rayon::in_place_scope(|scope| {
            scope.spawn(|_| {
                let path = cache_dir.join("activity-v1.bin");
                let Some(s) = ACTIVITY_CACHE.read::<Snapshot>(&path) else {
                    return;
                };
                if s.inputs.cutoff != cutoff
                    || s.event_cache != file_stamp(&AppCache::cache_path())
                    || !s.index.valid_model_ids()
                {
                    return;
                }
                let (prepared, valid_rollouts) = rayon::join(
                    || prepare(s.index),
                    || codex::rollouts_match(&s.rollouts, &traces),
                );
                if valid_rollouts {
                    candidate = Some((s.inputs, prepared));
                }
            });
            scope.spawn(|_| {
                pi = session_files(&pi_roots, cutoff, Some(&cache_dir.join("pi-dirs.bin")));
            });
            scope.spawn(|_| {
                omp = session_files(&omp_roots, cutoff, Some(&cache_dir.join("omp-dirs.bin")));
            });
            scope.spawn(|_| {
                claude = session_files(&claude_roots, cutoff, Some(&cache_dir.join("claude-dirs.bin")));
            });
            scope.spawn(|_| ag = antigravity::transcript_files(&ag_roots, cutoff));
            PricingCatalog::load_cached()
        });
        let inputs = Self {
            cutoff,
            pricing: pricing.fingerprint,
            tz: tz_fingerprint(),
            pi,
            omp,
            claude,
            ag,
            codex_dbs: databases([
                home.join(".codex/state_5.sqlite"),
                traces.join("codex/state_5.sqlite"),
            ]),
            histories: [
                home.join(".codex/history.jsonl"),
                traces.join("codex/history.jsonl"),
                traces.join("codex/history.jsonl.zst"),
            ]
            .into_iter()
            .filter_map(WalkedFile::stat)
            .collect(),
            opencode_dbs: databases([
                home.join(".local/share/opencode/opencode.db"),
                traces.join("opencode/opencode.sqlite"),
            ]),
        };
        let prepared = candidate
            .filter(|(cached, _)| *cached == inputs)
            .map(|(_, prepared)| prepared);
        (inputs, pricing, prepared)
    }

    pub fn save(self, rollouts: Vec<codex::RolloutSource>, index: ActivityIndex) -> ActivityIndex {
        let snapshot = Snapshot {
            inputs: self,
            rollouts,
            event_cache: file_stamp(&AppCache::cache_path()),
            index,
        };
        let _ = ACTIVITY_CACHE.write(&xdg_cache_dir().join("activity-v1.bin"), &snapshot);
        snapshot.index
    }
}
