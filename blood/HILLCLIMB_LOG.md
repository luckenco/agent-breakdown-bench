# Blood Hillclimb Log

- T=0 Launch Baseline: score `254.12`, cold1y `1196.8ms`, cold30d `1185.4ms`, warm1y `54.0ms`, wRSS `30.0MiB`, cache `4.95MiB`
- **R1 KEEP** ($1.18, 192.4s): Replaced double-parsed JSON caching with checksummed binary bind.Pack serialization directly into the cache index, preserving leaf-file stat validation. | score 254.12->224.60, cold1y 1196.8->1170.2ms, warm1y 54.0->43.1ms, wRSS 25.4MiB
- **R2 KEEP** ($1.25, 276.6s): Parallelized cross-harness leaf-file discovery and Codex rollout stat validation while preserving deterministic ordering and cache invalidation. | score 224.60->151.57, cold1y 1170.2->1126.3ms, warm1y 43.1->20.4ms, wRSS 28.7MiB
