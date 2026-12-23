# Rust Hillclimb Log

- T=0 Launch Baseline: score `161.19`, cold1y `563.7ms`, cold30d `642.6ms`, warm1y `46.1ms`, wRSS `70.0MiB`, cache `14.50MiB`
- **R1 REVERT** ($0.97, 378.8s): Cache merged Pi, OMP, and Claude sessions behind ordered leaf-stat validation, loading per-event data only when replay is needed. — cold1y regressed 563.7->602.2ms (>5%)
- **R2 REVERT** ($0.99, 281.8s): Aggregate Pi, OMP, and Claude replay events by numeric model ID before materializing string-keyed breakdowns. — score 167.63 vs best 161.19 (<1.5% geomean improvement)
- **R3 REVERT** ($1.24, 366.6s): Parallelize independently checksummed cache sections and overlap decoding with pricing catalog loading. — score 234.28 vs best 161.19 (<1.5% geomean improvement)
- **R4 REVERT** ($1.30, 403.8s): Reuse pre-hashed event identities in pre-sized, borrowed-key deduplication tables for Pi, OMP, and Claude. — score 164.86 vs best 161.19 (<1.5% geomean improvement)
- **R5 KEEP** ($1.41, 413.8s): Selectively deserialize JSONL accounting fields to avoid constructing full transcript trees during cold scans. | score 161.19->149.50, cold1y 563.7->482.0ms, warm1y 46.1->46.4ms, wRSS 70.3MiB
- **R6 KEEP** ($1.25, 367.9s): Share daily totals for single-model sessions, allocating separate model breakdowns only when a second model appears. | score 149.50->140.66, cold1y 482.0->484.5ms, warm1y 46.4->40.8ms, wRSS 61.3MiB
- **R7 KEEP** ($1.47, 723.9s): Cache resolved pricing catalogs behind ordered content fingerprints, avoiding repeated JSON parsing while preserving real leaf-stat validation. | score 140.66->131.47, cold1y 484.5->484.2ms, warm1y 40.8->35.7ms, wRSS 58.8MiB
- **R8 REVERT** ($0.99, 232.6s): Build only the selected date range on demand and reuse previously visited ranges in the interactive TUI. — score 131.11 vs best 131.47 (<1.5% geomean improvement)
- **R9 REVERT** ($0.80, 212.3s): Store single-day session and model totals inline, allocating daily hash maps only when activity spans multiple days. — score 137.45 vs best 131.47 (<1.5% geomean improvement)
- **R10 KEEP** ($1.20, 312.3s): Overlap Pi, OMP, Claude, and Antigravity leaf-file discovery and stat validation with pricing and cache loading. | score 131.47->129.16, cold1y 484.2->474.8ms, warm1y 35.7->35.1ms, wRSS 60.7MiB
- **R11 REVERT** ($1.07, 316.5s): Cache sparse cross-file duplicate positions for Pi, OMP, and Claude behind ordered leaf-stat validation, enabling parallel session replay. — score 130.34 vs best 129.16 (<1.5% geomean improvement)
- **R12 REVERT** ($0.91, 217.9s): Replace serial cache checksums, pricing input fingerprints, and event identity hashes with SIMD-accelerated XXH3. — score 129.08 vs best 129.16 (<1.5% geomean improvement)
- **R13 REVERT** ($1.76, 489.6s): Consolidated four per-group metric maps into shared counters, reducing allocations and repeated hashing during range aggregation. — score 128.95 vs best 129.16 (<1.5% geomean improvement)
- **R14 KEEP** ($1.65, 504.5s): Cache an ordered daily activity index across all six harnesses, bypassing event replay on warm startup while retaining real leaf-file, database, WAL, timezone, and pricing validation. | score 129.16->94.54, cold1y 474.8->463.3ms, warm1y 35.1->19.3ms, wRSS 14.1MiB
- **R15 KEEP** ($2.00, 512.1s): Parallelized directory traversal and leaf-file stat validation within Pi, OMP, Claude, and Antigravity while preserving deterministic discovery order and duplicate precedence. | score 94.54->81.57, cold1y 463.3->463.7ms, warm1y 19.3->14.3ms, wRSS 14.8MiB
- **R16 KEEP** ($1.50, 447.9s): Overlapped cached range aggregation with real leaf-file validation, discarding prepared reports whenever validation fails. | score 81.57->77.65, cold1y 463.7->481.4ms, warm1y 14.3->12.5ms, wRSS 14.0MiB
- **R17 KEEP** ($1.87, 530.6s): Cache validated directory listings for Pi, OMP, and Claude while retaining real stat checks on every candidate leaf file. | score 77.65->68.51, cold1y 481.4->471.5ms, warm1y 12.5->9.9ms, wRSS 14.5MiB
