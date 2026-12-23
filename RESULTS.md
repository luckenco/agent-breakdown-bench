# Benchmark & Hillclimb Results

- **Updated**: `2026-12-23T19:13:06.967586+00:00`
- **Score formula** (lower is better, scale-invariant geomean): `sqrt(cold_1y_ms * warm_1y_ascii_ms)`

## Scoreboard

| Stage | Target | Score | Cold 1y (med×3) | Cold 30d | Warm 30d | Warm 1y | Warm Once | Cold RSS | Warm RSS | Cache | Binary |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | `rust` | 161.19 | 563.7 ms | 642.6 ms | 45.9 ms | 46.1 ms | 46.3 ms | 353.9 MiB | 70.0 MiB | 14.50 MiB | 3.61 MiB |
| Baseline | `blood` | 254.12 | 1196.8 ms | 1185.4 ms | 54.6 ms | 54.0 ms | 53.7 ms | 457.8 MiB | 30.0 MiB | 4.95 MiB | 4.64 MiB |

## Spend & Velocity Breakdown

| Target | Rounds Run | Kept | API-eq Spend | LLM Time | Build Time | Bench Time | Total Tokens |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `rust` | 10 | 4 | $11.63 | 3693.8s | 0.6s | 96.2s | 6,348,514 |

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
