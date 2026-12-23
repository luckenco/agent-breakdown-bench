# agent-breakdown-bench

Controlled head-to-head hillclimb experiment comparing two one-shot TUI rewrites of `agent-breakdown.mjs`:

- **`rust/`** — Rust `ratatui` + `crossterm` TUI (snapshot from `agent-breakdown-tui` commit `d14d1ea`)
- **`blood/`** — Blood `0.0.19` native `pkg/tui` + `pkg/terminal` TUI (snapshot from `agent-breakdown-blood-tui` commit `7580709`)

## Experiment Design

- **Sequential execution**: `rust` runs to budget completion first, then `blood` (100% exclusive Apple Silicon CPU, RAM, and NVMe I/O for every compile, test, and benchmark).
- **Equal budget & tools**: **`$25.00` API-eq USD per language** (`$50.00` total API-eq), no wall-clock limit, `$6.00` per-round cap (`--warn-cost=4.20` 70% warning + 20m hard round timeout), using fresh empty-context `omp` (`openai-codex/gpt-6.3-astra`, `--thinking=xhigh`) rounds with `web_search` + `read` enabled and symmetric pointers to official Rust and Blood (`~/.blood/src/blood/docs/guide/`, `skills/blood/`) documentation.
- **T=0 re-anchoring & midnight rollover guard**: At launch, `hillclimb.py` stages immutable golden reference binaries (`runs/golden_{rust,blood}_bin`), re-measures T=0 baseline metrics on the exact live dataset (after an OS page-cache warmup), and automatically re-anchors `best` if local calendar midnight (`00:00`) rolls over mid-run.
- **Per-round git history**: Every accepted round (`>= 1.5%` geomean improvement, neither `cold_1y_ms` nor `warm_1y_ascii_ms` regressed by `> 5%`, all gates passing) gets its own git commit on `main`. Rejected/timed-out rounds are auto-reverted, the clean `HEAD` binary is rebuilt, and the attempt is logged in `<target>/HILLCLIMB_LOG.md` (and `runs/<target>_history.jsonl`).
- **Final verification**: Neutral back-to-back benchmark (`--runs 15 --cold-runs 5` -> `final.json`) + golden reference check + fresh empty-context `omp` Astra 6.3 `xhigh` anti-cheat audit (`AUDIT.md`).

## Scale-Invariant Composite Score (Lower Is Better)

```
score = sqrt(cold_1y_ms * warm_1y_ascii_ms)
```

Geometric mean of full 365-day cold scan (`cold_1y_ms`, median of 3 cold runs after OS page-cache warmup) and warm cached 365-day startup (`warm_1y_ascii_ms`, median of 10 warm runs). A 2× speedup in **either** cold or warm improves the score by the exact same factor (`29.3%`), regardless of scale.

## Anti-Cheat & Parity Gates Enforced by `bench.py`

1. **Timeouts & closed stdin**: `stdin=DEVNULL` + `30s` per binary invocation (`300s` build/test) prevents interactive-TUI or deadlock hangs during unattended runs.
2. **Full test suite**: `cargo test` for Rust; `blood check && BLOOD_NO_VERDICT_CACHE=1 blood test --release` for Blood.
3. **Full 6-harness + model + metric + heatmap parity**:
   - Byte-for-byte `cold == warm` determinism across `30d`, `1y`, and `30d -g model -m cost`.
   - Live JS parity against `/Users/cal/Code/nix-config/modules/pi/agent-breakdown.mjs` (`codex:1y`, `claude:1y`, `opencode:1y`, `pi:30d`).
   - Full stripped-output comparison against the staged T=0 golden binary (`--ref-bin`) across `1y`, `30d -g model -m cost`, `90d -m messages`, and `7d -g model -m sessions` (covering all 6 harnesses, top-10 models, all 4 metrics, and all 7 heatmap rows in ~0.2s).
4. **Multi-harness nested-subdir `stat()` invalidation test**: Synthetic isolated `HOME` with nested leaf fixtures across **Pi**, **OMP**, **Claude**, and **Antigravity** (`5,000` tokens across `4` sessions) verifying cache creation → warm byte-for-byte hit → in-place leaf mutation + `+2s` mtime invalidation (`7,000` tokens across all 4 rows) → leaf deletion eviction (`4,500` tokens, `2` sessions).

## Usage

### Run baseline or single-target benchmark
```sh
python3 bench.py both --build --runs 10 --cold-runs 3
python3 bench.py rust --build --runs 10 --ref-bin rust/target/release/agent-breakdown-tui
python3 bench.py blood --build --runs 10 --ref-bin blood/agent-breakdown-blood-tui
```

### Dry-run the hillclimb harness ($0 spend)
```sh
python3 hillclimb.py --dry-run
```

### Launch the experiment (when away from your Mac)
```sh
caffeinate -i python3 ~/Code/agent-breakdown-bench/hillclimb.py --budget-usd 25
```

See [RESULTS.md](RESULTS.md) for the live scoreboard and [baseline.json](baseline.json) for starting metrics.
