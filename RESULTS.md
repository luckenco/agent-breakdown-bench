# Benchmark & Hillclimb Results

- **Updated**: `2026-12-23T18:09:02.274332+00:00`
- **Score formula** (lower is better, scale-invariant geomean): `sqrt(cold_1y_ms * warm_1y_ascii_ms)`

## Scoreboard

| Stage | Target | Score | Cold 1y (med×3) | Cold 30d | Warm 30d | Warm 1y | Warm Once | Cold RSS | Warm RSS | Cache | Binary |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | `rust` | 161.19 | 563.7 ms | 642.6 ms | 45.9 ms | 46.1 ms | 46.3 ms | 353.9 MiB | 70.0 MiB | 14.50 MiB | 3.61 MiB |
| Baseline | `blood` | 254.12 | 1196.8 ms | 1185.4 ms | 54.6 ms | 54.0 ms | 53.7 ms | 457.8 MiB | 30.0 MiB | 4.95 MiB | 4.64 MiB |
