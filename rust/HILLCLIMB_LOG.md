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
