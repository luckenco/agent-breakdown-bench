# Benchmark & Hillclimb Results

- **Updated**: `2026-12-23T21:54:31.357617+00:00`
- **Score formula** (lower is better, scale-invariant geomean): `sqrt(cold_1y_ms * warm_1y_ascii_ms)`

## Scoreboard

| Stage | Target | Score | Cold 1y (med×3) | Cold 30d | Warm 30d | Warm 1y | Warm Once | Cold RSS | Warm RSS | Cache | Binary |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | `rust` | 161.19 | 563.7 ms | 642.6 ms | 45.9 ms | 46.1 ms | 46.3 ms | 353.9 MiB | 70.0 MiB | 14.50 MiB | 3.61 MiB |
| Baseline | `blood` | 254.12 | 1196.8 ms | 1185.4 ms | 54.6 ms | 54.0 ms | 53.7 ms | 457.8 MiB | 30.0 MiB | 4.95 MiB | 4.64 MiB |
| Final | `rust` | 68.92 | 472.8 ms | 454.6 ms | 9.9 ms | 10.1 ms | 10.5 ms | 355.3 MiB | 13.8 MiB | 16.24 MiB | 3.88 MiB |
| Final | `blood` | 69.14 | 388.2 ms | 390.2 ms | 11.8 ms | 12.3 ms | 11.8 ms | 415.4 MiB | 17.8 MiB | 1.60 MiB | 4.54 MiB |

## Spend & Velocity Breakdown

| Target | Rounds Run | Kept | API-eq Spend | LLM Time | Build Time | Bench Time | Total Tokens |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `rust` | 21 | 8 | $25.00 | 7453.9s | 1.2s | 175.6s | 15,060,149 |
| `blood` | 18 | 13 | $24.98 | 5329.5s | 1.4s | 157.9s | 20,425,938 |

## Rust Hillclimb Rounds

| Round | Status | Score | Cold 1y | Warm 1y | wRSS | Round $ | Cum $ | Summary |
| ---: | :--- | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| 1 | REVERT | 148.59 | 602.2 ms | 36.7 ms | 30.9 M | $0.97 | $0.97 | Cache merged Pi, OMP, and Claude sessions behind ordered leaf-stat validation, loading per-event data only when replay is needed. |
| 2 | REVERT | 167.63 | 652.7 ms | 43.0 ms | 69.5 M | $0.99 | $1.96 | Aggregate Pi, OMP, and Claude replay events by numeric model ID before materializing string-keyed breakdowns. |
| 3 | REVERT | 234.28 | 976.5 ms | 56.2 ms | 62.2 M | $1.24 | $3.20 | Parallelize independently checksummed cache sections and overlap decoding with pricing catalog loading. |
| 4 | REVERT | 164.86 | 615.9 ms | 44.1 ms | 62.4 M | $1.30 | $4.50 | Reuse pre-hashed event identities in pre-sized, borrowed-key deduplication tables for Pi, OMP, and Claude. |
| 5 | KEEP | 149.50 | 482.0 ms | 46.4 ms | 70.3 M | $1.41 | $5.91 | Selectively deserialize JSONL accounting fields to avoid constructing full transcript trees during cold scans. |
| 6 | KEEP | 140.66 | 484.5 ms | 40.8 ms | 61.3 M | $1.25 | $7.16 | Share daily totals for single-model sessions, allocating separate model breakdowns only when a second model appears. |
| 7 | KEEP | 131.47 | 484.2 ms | 35.7 ms | 58.8 M | $1.47 | $8.64 | Cache resolved pricing catalogs behind ordered content fingerprints, avoiding repeated JSON parsing while preserving real leaf-stat validation. |
| 8 | REVERT | 131.11 | 488.7 ms | 35.2 ms | 58.4 M | $0.99 | $9.63 | Build only the selected date range on demand and reuse previously visited ranges in the interactive TUI. |
| 9 | REVERT | 137.45 | 510.0 ms | 37.0 ms | 57.6 M | $0.80 | $10.43 | Store single-day session and model totals inline, allocating daily hash maps only when activity spans multiple days. |
| 10 | KEEP | 129.16 | 474.8 ms | 35.1 ms | 60.7 M | $1.20 | $11.63 | Overlap Pi, OMP, Claude, and Antigravity leaf-file discovery and stat validation with pricing and cache loading. |
| 11 | REVERT | 130.34 | 491.4 ms | 34.6 ms | 49.9 M | $1.07 | $12.70 | Cache sparse cross-file duplicate positions for Pi, OMP, and Claude behind ordered leaf-stat validation, enabling parallel session replay. |
| 12 | REVERT | 129.08 | 466.6 ms | 35.7 ms | 61.0 M | $0.91 | $13.61 | Replace serial cache checksums, pricing input fingerprints, and event identity hashes with SIMD-accelerated XXH3. |
| 13 | REVERT | 128.95 | 489.5 ms | 34.0 ms | 60.8 M | $1.76 | $15.38 | Consolidated four per-group metric maps into shared counters, reducing allocations and repeated hashing during range aggregation. |
| 14 | KEEP | 94.54 | 463.3 ms | 19.3 ms | 14.1 M | $1.65 | $17.03 | Cache an ordered daily activity index across all six harnesses, bypassing event replay on warm startup while retaining real leaf-file, database, WAL, timezone, and pricing validation. |
| 15 | KEEP | 81.57 | 463.7 ms | 14.3 ms | 14.8 M | $2.00 | $19.03 | Parallelized directory traversal and leaf-file stat validation within Pi, OMP, Claude, and Antigravity while preserving deterministic discovery order and duplicate precedence. |
| 16 | KEEP | 77.65 | 481.4 ms | 12.5 ms | 14.0 M | $1.50 | $20.53 | Overlapped cached range aggregation with real leaf-file validation, discarding prepared reports whenever validation fails. |
| 17 | KEEP | 68.51 | 471.5 ms | 9.9 ms | 14.5 M | $1.87 | $22.40 | Cache validated directory listings for Pi, OMP, and Claude while retaining real stat checks on every candidate leaf file. |
| 18 | REVERT | 69.44 | 496.2 ms | 9.7 ms | 12.6 M | $0.91 | $23.31 | Cache ordered session paths and defer date filtering and deduplication until fresh leaf-stat validation detects a snapshot miss. |
| 19 | REVERT | 69.23 | 482.2 ms | 9.9 ms | 14.0 M | $1.05 | $24.35 | Replace duplicate snapshot paths with ordered path fingerprints while retaining exact per-leaf stat stamps. |
| 20 | REVERT | 68.09 | 455.7 ms | 10.2 ms | 15.2 M | $0.46 | $24.82 | Avoid copying complete JSONL lines by borrowing directly from plain and zstd read buffers, allocating scratch space only for split lines. |
| 21 | NOOP | - | - | - | - | $0.18 | $25.00 | round 21 (exit 3) |

## Blood Hillclimb Rounds

| Round | Status | Score | Cold 1y | Warm 1y | wRSS | Round $ | Cum $ | Summary |
| ---: | :--- | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| 1 | KEEP | 224.60 | 1170.2 ms | 43.1 ms | 25.4 M | $1.18 | $1.18 | Replaced double-parsed JSON caching with checksummed binary bind.Pack serialization directly into the cache index, preserving leaf-file stat validation. |
| 2 | KEEP | 151.57 | 1126.3 ms | 20.4 ms | 28.7 M | $1.25 | $2.43 | Parallelized cross-harness leaf-file discovery and Codex rollout stat validation while preserving deterministic ordering and cache invalidation. |
| 3 | KEEP | 137.41 | 1067.3 ms | 17.7 ms | 24.6 M | $1.55 | $3.97 | Eliminated redundant deep clones across parsing, cache loading, session assembly, and aggregation using ownership transfers and borrowed views. |
| 4 | KEEP | 106.67 | 646.7 ms | 17.6 ms | 24.7 M | $1.12 | $5.09 | Replaced scalar JSONL newline and Codex token-usage searches with vectorized byte scans, preserving Unicode-escaped keys and streaming boundaries. |
| 5 | KEEP | 102.08 | 592.6 ms | 17.6 ms | 24.5 M | $1.66 | $6.75 | Fused strict JSON validation with field extraction and reused validated cursors to eliminate redundant parsing. |
| 6 | REVERT | 101.45 | 579.6 ms | 17.8 ms | 24.3 M | $1.02 | $7.77 | Added tail-first scanning for plain Codex rollouts, preserving bounded streaming fallback and full zstd validation. |
| 7 | KEEP | 93.53 | 586.4 ms | 14.9 ms | 15.1 M | $1.68 | $9.45 | Cached merged Claude and Codex session snapshots to eliminate warm event replay while retaining real leaf-file stat validation. |
| 8 | KEEP | 91.33 | 577.2 ms | 14.4 ms | 15.1 M | $0.88 | $10.33 | Aggregate only the requested date range for CLI snapshots while retaining all four ranges for the interactive TUI. |
| 9 | REVERT | 92.30 | 582.2 ms | 14.6 ms | 15.3 M | $1.08 | $11.41 | Overlapped cache decoding and Codex leaf-file validation with pricing catalog loading while preserving signature-based invalidation. |
| 10 | KEEP | 88.35 | 542.1 ms | 14.4 ms | 15.0 M | $1.81 | $13.22 | Replaced repeated nested Pi/OMP JSON scans with single-pass pull parsing while preserving strict validation and cross-file deduplication. |
| 11 | KEEP | 86.65 | 516.3 ms | 14.5 ms | 15.0 M | $2.37 | $15.59 | Flattened Pi/OMP event activity and deduplication keys into per-file buffers, reducing allocations and cold RSS by 70 MB. |
| 12 | KEEP | 78.03 | 420.5 ms | 14.5 ms | 15.1 M | $2.33 | $17.92 | Parallelized Codex snapshot refresh with other harness parsing on the shared worker pool while preserving real leaf-file validation and deterministic session ordering. |
| 13 | KEEP | 72.53 | 437.6 ms | 12.0 ms | 16.9 M | $2.24 | $20.16 | Parallelized session-directory and pricing discovery with bounded worker-pool fan-out, preserving deterministic ordering and real leaf-file stat validation. |
| 14 | REVERT | 71.93 | 439.0 ms | 11.8 ms | 17.8 M | $1.51 | $21.67 | Deferred pricing catalog JSON parsing until a harness cache miss, retaining full content-based pricing invalidation. |
| 15 | KEEP | 69.86 | 397.3 ms | 12.3 ms | 17.0 M | $1.14 | $22.81 | Scheduled larger files first across parallel parsers, restoring discovery order before deduplication and aggregation. |
| 16 | KEEP | 67.77 | 381.0 ms | 12.1 ms | 17.7 M | $1.07 | $23.88 | Parallelized binary cache decoding across independently framed harness snapshots and Codex rollouts while retaining whole-cache checksum and leaf-file validation. |
| 17 | REVERT | 66.78 | 374.8 ms | 11.9 ms | 17.4 M | $0.46 | $24.34 | Reused the most recently inserted aggregation key and borrowed map lookups to avoid repeated hashing and key cloning. |
| 18 | REVERT | 67.25 | 376.3 ms | 12.0 ms | 18.0 M | $0.64 | $24.98 | Batch harness aggregation into day-indexed counters, eliminating repeated string-map updates before rendering. |
