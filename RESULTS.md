# Benchmark & Hillclimb Results

- **Updated**: `2026-12-23T17:22:21.391886+00:00`
- **Score formula** (lower is better, scale-invariant geomean): `sqrt(cold_1y_ms * warm_1y_ascii_ms)`

## Scoreboard

| Stage | Target | Score | Cold 1y (med×3) | Cold 30d | Warm 30d | Warm 1y | Warm Once | Cold RSS | Warm RSS | Cache | Binary |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | `rust` | 182.38 | 698.9 ms | 673.6 ms | 49.7 ms | 47.6 ms | 46.0 ms | 381.3 MiB | 69.9 MiB | 14.48 MiB | 3.61 MiB |
| Baseline | `blood` | 254.16 | 1178.3 ms | 1246.7 ms | 54.1 ms | 54.8 ms | 57.4 ms | 445.9 MiB | 30.8 MiB | 4.94 MiB | 4.64 MiB |

## Baseline Source Snapshots

- `rust/` — from `~/Code/agent-breakdown-tui` commit `d14d1ea`
- `blood/` — from `~/Code/agent-breakdown-blood-tui` commit `7580709`

All hardened gates passed: release build, full tests, live JS parity (`codex:1y`, `claude:1y`, `opencode:1y`, `pi:30d`), `cold == warm` byte-for-byte determinism (`30d`, `1y`, `30d -g model -m cost`), golden `--ref-bin` 4-query 6-harness + model + heatmap parity, and synthetic-HOME 4-harness nested-subdir leaf `stat()` invalidation + deletion eviction (`pi`, `omp`, `claude`, `antigravity`).
