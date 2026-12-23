# agent-breakdown-tui

Blazing-fast standalone Rust (`ratatui` + `crossterm`) rewrite of `agent-breakdown.mjs` with full 6-harness + `~/traces` parity, persistent per-file caching, and interactive drill-down exploration.

## Supported Harnesses

- **Pi** (`~/.pi/agent/sessions`, `~/traces/pi/sessions`)
- **OMP** (`~/.omp/agent/sessions`, `~/traces/omp/sessions`)
- **Codex** (`~/.codex/state_5.sqlite`, `~/traces/codex/state_5.sqlite`, rollouts `.jsonl`/`.jsonl.zst`, `history.jsonl`/`.zst`)
- **Antigravity** (`~/.gemini/antigravity-cli/brain`, `~/.gemini/antigravity/brain`, `~/traces/antigravity*/transcripts`; prefers compact `transcript.jsonl` when fresh)
- **Claude Code** (`~/.claude/projects`, `~/traces/claude/projects`)
- **OpenCode** (`~/.local/share/opencode/opencode.db`, `~/traces/opencode/opencode.sqlite`)

## Usage

```sh
cargo build --release
./target/release/agent-breakdown-tui [7d|30d|90d|1y] [options]
```

Options:
- `--harness <all|pi|codex|antigravity|claude|omp|opencode>` — filter harnesses (comma-separated)
- `-g, --group <harness|model>` — group colors and rows (defaults to `harness` for all/multi, `model` for single)
- `-m, --metric <tokens|sessions|messages|cost>` — initial metric (default: `tokens`)
- `--once` — print a non-interactive truecolor ANSI snapshot and exit
- `--ascii` — print compact ANSI block output (parity format)
- `--sessions-dir <dir>` — override Pi sessions directory (bypasses default cache)
- `-h, --help` — show help

## Interactive Controls

| Key | Action |
| --- | --- |
| `1`–`4`, `←`/`→`, `h`/`l` | Switch range (`7d`, `30d`, `90d`, `1y`) or move day in Day View |
| `Tab` / `Shift+Tab`, `m`, `t` | Cycle metric (`tokens`, `sessions`, `messages`, `cost`) |
| `g` | Toggle grouping (`harness` / `model`) |
| `f` | Cycle harness filter |
| `↑`/`↓`, `j`/`k` | Select row in breakdown table |
| `Enter` | Drill into harness models / open model detail modal |
| `d` | Toggle Day Inspector cursor on heatmap |
| `r` | Refresh live data from disk & cache |
| `?` | Toggle keyboard shortcuts overlay |
| `Esc` / `Backspace` | Close modal / exit Day View / pop drill-down |
| `q` / `Ctrl-C` | Quit |

## Cache & Pricing

- Binary cache stored at `$XDG_CACHE_HOME/agent-breakdown-tui/cache-v3.bin` (default `~/.cache/agent-breakdown-tui/cache-v3.bin`) with magic header, schema version, 64-bit payload checksum, exact length check, `TZ` + `/etc/localtime` fingerprint, and resolved pricing catalog fingerprint.
- Keyed on `(path, mtime_nanos, size)` for JSONL/zst files and `(db_mtime, db_size, wal_mtime, wal_size)` for SQLite databases; never caches failed reads or corrupt SQLite queries, and evicts stale entries on failed reparses.
- Overlays built-in fallback API pricing rates with `@earendil-works/pi-ai` provider JSON catalogs (skipping `$0` subscription wrappers), honoring `preserve_order` first-wins precedence and tiered pricing (`allow_tiers=false` for Codex).
- Resolved rates are cached alongside the session cache in `pricing-v1.bin`. Startup and interactive refresh read and fingerprint the ordered catalog contents before reusing those rates.
- `activity-v1.bin` stores daily activity for all filters and grouping modes. Startup and refresh reuse it only after rediscovering the same ordered inputs, checking leaf files (including Codex rollout alternatives), databases and WALs, and matching the date cutoff, timezone and pricing. A change falls back to the per-file cache.
- On Unix, Pi, OMP, and Claude reuse directory listings only while every root and nested directory retains its identity and modification and change times. Every candidate session file is still checked individually on every refresh.
