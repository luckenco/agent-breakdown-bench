# Blood Hillclimb Log

- T=0 Launch Baseline: score `254.12`, cold1y `1196.8ms`, cold30d `1185.4ms`, warm1y `54.0ms`, wRSS `30.0MiB`, cache `4.95MiB`
- **R1 KEEP** ($1.18, 192.4s): Replaced double-parsed JSON caching with checksummed binary bind.Pack serialization directly into the cache index, preserving leaf-file stat validation. | score 254.12->224.60, cold1y 1196.8->1170.2ms, warm1y 54.0->43.1ms, wRSS 25.4MiB
- **R2 KEEP** ($1.25, 276.6s): Parallelized cross-harness leaf-file discovery and Codex rollout stat validation while preserving deterministic ordering and cache invalidation. | score 224.60->151.57, cold1y 1170.2->1126.3ms, warm1y 43.1->20.4ms, wRSS 28.7MiB
- **R3 KEEP** ($1.55, 322.5s): Eliminated redundant deep clones across parsing, cache loading, session assembly, and aggregation using ownership transfers and borrowed views. | score 151.57->137.41, cold1y 1126.3->1067.3ms, warm1y 20.4->17.7ms, wRSS 24.6MiB
- **R4 KEEP** ($1.12, 176.6s): Replaced scalar JSONL newline and Codex token-usage searches with vectorized byte scans, preserving Unicode-escaped keys and streaming boundaries. | score 137.41->106.67, cold1y 1067.3->646.7ms, warm1y 17.7->17.6ms, wRSS 24.7MiB
- **R5 KEEP** ($1.66, 348.7s): Fused strict JSON validation with field extraction and reused validated cursors to eliminate redundant parsing. | score 106.67->102.08, cold1y 646.7->592.6ms, warm1y 17.6->17.6ms, wRSS 24.5MiB
- **R6 REVERT** ($1.02, 264.8s): Added tail-first scanning for plain Codex rollouts, preserving bounded streaming fallback and full zstd validation. — score 101.45 vs best 102.08 (<1.5% geomean improvement)
- **R7 KEEP** ($1.68, 435.2s): Cached merged Claude and Codex session snapshots to eliminate warm event replay while retaining real leaf-file stat validation. | score 102.08->93.53, cold1y 592.6->586.4ms, warm1y 17.6->14.9ms, wRSS 15.1MiB
- **R8 KEEP** ($0.88, 165.1s): Aggregate only the requested date range for CLI snapshots while retaining all four ranges for the interactive TUI. | score 93.53->91.33, cold1y 586.4->577.2ms, warm1y 14.9->14.4ms, wRSS 15.1MiB
- **R9 REVERT** ($1.08, 296.2s): Overlapped cache decoding and Codex leaf-file validation with pricing catalog loading while preserving signature-based invalidation. — score 92.30 vs best 91.33 (<1.5% geomean improvement)
- **R10 KEEP** ($1.81, 322.9s): Replaced repeated nested Pi/OMP JSON scans with single-pass pull parsing while preserving strict validation and cross-file deduplication. | score 91.33->88.35, cold1y 577.2->542.1ms, warm1y 14.4->14.4ms, wRSS 15.0MiB
- **R11 KEEP** ($2.37, 527.6s): Flattened Pi/OMP event activity and deduplication keys into per-file buffers, reducing allocations and cold RSS by 70 MB. | score 88.35->86.65, cold1y 542.1->516.3ms, warm1y 14.4->14.5ms, wRSS 15.0MiB
