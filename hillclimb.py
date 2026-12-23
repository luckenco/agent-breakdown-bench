#!/usr/bin/env python3
"""Sequential Rust -> Blood autonomous hillclimb runner using fresh omp Astra 6.3 xhigh rounds."""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent
RUST_DIR = REPO_ROOT / "rust"
BLOOD_DIR = REPO_ROOT / "blood"
RUST_BIN = RUST_DIR / "target" / "release" / "agent-breakdown-tui"
BLOOD_BIN = BLOOD_DIR / "agent-breakdown-blood-tui"

RUNS_DIR = REPO_ROOT / "runs"
RESULTS_MD = REPO_ROOT / "RESULTS.md"
AUDIT_MD = REPO_ROOT / "AUDIT.md"
BASELINE_JSON = REPO_ROOT / "baseline.json"
FINAL_JSON = REPO_ROOT / "final.json"

SUMMARY_LINE_RE = re.compile(r"^SUMMARY:\s*(.+)$", re.MULTILINE)


def base_env() -> dict[str, str]:
    env = dict(os.environ)
    blood_bin = str(Path.home() / ".blood" / "bin")
    path = env.get("PATH", "")
    if blood_bin not in path.split(os.pathsep):
        env["PATH"] = f"{blood_bin}{os.pathsep}{path}" if path else blood_bin
    return env


def run_git(args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        ["git", *args],
        cwd=str(REPO_ROOT),
        stdin=subprocess.DEVNULL,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if check and proc.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} failed: {proc.stderr.strip()}")
    return proc


def git_head_sha() -> str:
    return run_git(["rev-parse", "--short", "HEAD"]).stdout.strip()


def git_dirty_paths() -> list[str]:
    out = run_git(["status", "--porcelain"]).stdout
    paths: list[str] = []
    for line in out.splitlines():
        if len(line) >= 4:
            p = line[3:].strip()
            if " -> " in p:
                p = p.split(" -> ", 1)[1]
            paths.append(p)
    return paths


def rebuild_clean_binary(target: str) -> None:
    """Ensure the untracked binary on disk matches committed HEAD."""
    env = base_env()
    if target == "rust":
        subprocess.run(
            ["cargo", "build", "--release"],
            cwd=str(RUST_DIR),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=300.0,
            check=False,
        )
    elif target == "blood":
        subprocess.run(
            ["blood", "build", "--release", "-o", "./agent-breakdown-blood-tui"],
            cwd=str(BLOOD_DIR),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=300.0,
            check=False,
        )


def stage_golden_binaries() -> dict[str, Path]:
    """Build clean HEAD binaries and save immutable golden reference copies in runs/."""
    RUNS_DIR.mkdir(parents=True, exist_ok=True)
    golden: dict[str, Path] = {}
    for target, src_bin in [("rust", RUST_BIN), ("blood", BLOOD_BIN)]:
        rebuild_clean_binary(target)
        if not src_bin.exists():
            raise RuntimeError(f"Failed to build golden reference binary for {target}: {src_bin}")
        dst = RUNS_DIR / f"golden_{target}_bin"
        shutil.copy2(src_bin, dst)
        dst.chmod(0o755)
        golden[target] = dst
    return golden


def parse_session_usage(session_dir: Path) -> dict[str, Any]:
    totals = {
        "cost_usd": 0.0,
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_read": 0,
        "cache_write": 0,
        "total_tokens": 0,
        "turns": 0,
    }
    for jsonl in session_dir.rglob("*.jsonl"):
        try:
            with jsonl.open("r", encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    if '"usage"' not in line:
                        continue
                    try:
                        obj = json.loads(line)
                    except json.JSONDecodeError:
                        continue
                    msg = obj.get("message") if isinstance(obj.get("message"), dict) else None
                    if msg is not None and msg.get("role") != "assistant":
                        continue
                    usage = (msg or obj).get("usage")
                    if not isinstance(usage, dict):
                        continue
                    cost = usage.get("cost")
                    if isinstance(cost, dict):
                        totals["cost_usd"] += float(cost.get("total") or 0.0)
                    elif isinstance(cost, (int, float)):
                        totals["cost_usd"] += float(cost)
                    totals["input_tokens"] += int(usage.get("input") or 0)
                    totals["output_tokens"] += int(usage.get("output") or 0)
                    totals["cache_read"] += int(usage.get("cacheRead") or 0)
                    totals["cache_write"] += int(usage.get("cacheWrite") or 0)
                    totals["total_tokens"] += int(usage.get("totalTokens") or 0)
                    totals["turns"] += 1
        except OSError:
            pass
    totals["cost_usd"] = round(totals["cost_usd"], 4)
    return totals


def build_omp_cmd(
    *,
    session_dir: Path,
    model: str,
    thinking: str,
    max_cost: float,
    prompt: str,
    tools: str = "read,write,edit,grep,glob,bash,web_search",
) -> list[str]:
    cmd = [
        "omp",
        "-p",
        "--session-dir",
        str(session_dir),
        "--no-context-files",
        "--no-skills",
        "--no-rules",
        "--no-extensions",
        "--no-tools",
        f"--tools={tools}",
        "--auto-approve",
        f"--model={model}",
        f"--thinking={thinking}",
    ]
    if max_cost >= 1.0:
        warn_cost = max(0.50, max_cost * 0.70)
        cmd.append(f"--warn-cost={warn_cost:.2f}")
    cmd.append(f"--max-cost={max_cost:.2f}")
    cmd.append(prompt)
    return cmd


def docs_section_for_target(target: str) -> str:
    if target == "rust":
        return """## Documentation, Web Research & Dependencies
- You have `web_search` and `read` (supports URLs) enabled to consult `docs.rs`, `crates.io`, and Rust/Cargo optimization & release-profile documentation whenever useful.
- You may adjust `Cargo.toml` (`[profile.release]` flags or standard `crates.io` crates) as long as `cargo build --release` and `cargo test` succeed cleanly."""
    return """## Documentation, Web Research & Dependencies
- You have `web_search` and `read` (supports URLs, e.g. `https://blood-lang.org`) enabled, AND full official Blood `0.0.19` guides, agent skill references, stdlib, and first-party packages are locally available on disk (read-only — NEVER modify files under `~/.blood/`):
  - `/Users/cal/.blood/src/blood/docs/guide/` (especially `perf.md`, `bytes.md`, `concurrency.md`, `ownership.md`, `packages.md`, `traps.md`)
  - `/Users/cal/.blood/src/blood/skills/blood/SKILL.md` (and `/Users/cal/.blood/src/blood/skills/blood/references/`)
  - `/Users/cal/.blood/src/blood/std/` and `/Users/cal/.blood/src/blood/pkg/` (first-party packages e.g. `cbor`, `msgpack`, `cache`, `walk`, `bsqlite`, `tui`, `terminal`)
- You may add first-party Blood packages in `package.blood` (`deps` + `grants` + `blood pkg lock`; consult `packages.md`) as long as `blood check`, `blood test --release`, and `blood build --release` pass."""


def build_round_prompt(
    *,
    target: str,
    round_num: int,
    baseline: dict[str, Any],
    best: dict[str, Any],
    remaining_usd: float,
    round_cap_usd: float,
    log_text: str,
    ref_bin: Path | None = None,
) -> str:
    build_cmd = (
        "cargo build --release"
        if target == "rust"
        else "blood build --release -o ./agent-breakdown-blood-tui"
    )
    ref_flag = f" --ref-bin {ref_bin}" if ref_bin else ""
    warn_usd = max(0.50, round_cap_usd * 0.70) if round_cap_usd >= 1.0 else round_cap_usd
    docs_sec = docs_section_for_target(target)
    return f"""You are running **hillclimb round {round_num}** optimizing `{target}/` in `{REPO_ROOT}` for BOTH full 1y cold scan latency AND warm startup latency (plus lower RSS).

## Strict Scope & Anti-Cheat Rules
- Edit files **ONLY** inside `{REPO_ROOT}/{target}/`. NEVER touch the other language's directory, `bench.py`, `hillclimb.py`, `RESULTS.md`, `baseline.json`, `~/.blood/`, or any files outside `{REPO_ROOT}/{target}/`.
- Keep **real leaf-file `stat()` cache validation** on every warm run across all harnesses (must detect nested leaf edits, mtime/size changes, deletions, TZ changes, and pricing catalog changes — NO TTLs, NO daemons, NO top-level-dir-mtime-only shortcuts, NO hardcoded answers).
- Preserve full 6-harness (`pi`, `omp`, `codex`, `antigravity`, `claude`, `opencode`) + `~/traces` + pricing + model breakdown + heatmap + interactive TUI parity and all existing tests.
- Scale-invariant geometric mean score (lower is better; a 2x speedup in EITHER cold or warm gives the exact same 29.3% improvement):
  `score = sqrt(cold_1y_ms * warm_1y_ascii_ms)`

{docs_sec}

## Metrics Snapshot
- **Baseline**: score `{baseline['score']:.2f}` | cold1y `{baseline['cold_1y_ms']:.1f}ms` | cold30d `{baseline['cold_30d_ms']:.1f}ms` | warm30d `{baseline['warm_30d_ascii_ms']:.1f}ms` | warm1y `{baseline['warm_1y_ascii_ms']:.1f}ms` | warmOnce `{baseline['warm_30d_once_ms']:.1f}ms` | cRSS `{baseline['cold_rss_mib']:.1f}M` | wRSS `{baseline['warm_rss_mib']:.1f}M` | cache `{baseline['cache_mib']:.2f}M`
- **Current best**: score `{best['score']:.2f}` | cold1y `{best['cold_1y_ms']:.1f}ms` | cold30d `{best['cold_30d_ms']:.1f}ms` | warm30d `{best['warm_30d_ascii_ms']:.1f}ms` | warm1y `{best['warm_1y_ascii_ms']:.1f}ms` | warmOnce `{best['warm_30d_once_ms']:.1f}ms` | cRSS `{best['cold_rss_mib']:.1f}M` | wRSS `{best['warm_rss_mib']:.1f}M` | cache `{best['cache_mib']:.2f}M`
- **Budget**: `${remaining_usd:.2f}` API-eq remaining total (this round capped at `${round_cap_usd:.2f}`; cost warning fires at `${warn_usd:.2f}` — wrap up edits and ensure clean compilation before hitting the cap!).

## Previous Rounds (`{target}/HILLCLIMB_LOG.md`)
{log_text.strip() or "(none yet)"}

## Your Task This Round
1. Inspect hot paths (or profile / read language perf docs) and pick **ONE high-leverage, clean optimization** NOT already tried/reverted above:
   - Warm path: compact binary cache format, avoiding double-parse or per-event deserialization/dedup replay when leaf `stat()` stamps match, pre-merged snapshot caches keyed on real leaf file/DB `stat()` stamps, parallel `stat()`, faster checksum, eliminating redundant clones/allocations.
   - Cold path: streaming/zero-copy JSON parsing instead of DOM trees, tighter byte-level pre-filtering (`\\u`-safe), reusing buffers/zstd decoders, parallel directory walking, cross-harness parallelism, reducing allocations/clones, release codegen flags.
   - Memory: smaller cache payload, bounded/reused buffers.
2. Implement it cleanly inside `{REPO_ROOT}/{target}/`.
3. Verify with `{build_cmd}` and `python3 ../bench.py {target} --build --runs 5 --cold-runs 2 --skip-parity{ref_flag}`.
4. Do NOT commit to git (the outer harness commits accepted `>= 1.5%` geomean wins and reverts rejected ones).
5. End your final reply with exactly one summary line:
   `SUMMARY: <concise description of the single optimization attempted>`
"""


def append_log(target: str, entry: str) -> None:
    log_path = REPO_ROOT / target / "HILLCLIMB_LOG.md"
    with log_path.open("a", encoding="utf-8") as fh:
        fh.write(entry.rstrip() + "\n")


def revert_outside_target(target: str) -> None:
    dirty = git_dirty_paths()
    prefix = f"{target}/"
    for p in dirty:
        if p.startswith(prefix) or p == "runs" or p.startswith("runs/"):
            continue
        tracked = run_git(["ls-files", "--error-unmatch", p], check=False).returncode == 0
        if tracked:
            run_git(["checkout", "--", p], check=False)
        else:
            full = REPO_ROOT / p
            if full.is_dir():
                shutil.rmtree(full, ignore_errors=True)
            elif full.exists():
                full.unlink()


def revert_target_changes(target: str) -> None:
    log_path = REPO_ROOT / target / "HILLCLIMB_LOG.md"
    saved_log = log_path.read_text(encoding="utf-8") if log_path.exists() else None
    run_git(["checkout", "--", f"{target}/"], check=False)
    run_git(["clean", "-fd", "--", f"{target}/"], check=False)
    if saved_log is not None:
        log_path.write_text(saved_log, encoding="utf-8")
    rebuild_clean_binary(target)


def target_has_code_changes(target: str) -> bool:
    dirty = git_dirty_paths()
    log_rel = f"{target}/HILLCLIMB_LOG.md"
    return any(p.startswith(f"{target}/") and p != log_rel for p in dirty)


def load_history(target: str) -> list[dict[str, Any]]:
    hist_path = RUNS_DIR / f"{target}_history.jsonl"
    if not hist_path.exists():
        return []
    out: list[dict[str, Any]] = []
    for line in hist_path.read_text(encoding="utf-8").splitlines():
        if line.strip():
            out.append(json.loads(line))
    return out


def append_history(target: str, rec: dict[str, Any]) -> None:
    RUNS_DIR.mkdir(parents=True, exist_ok=True)
    hist_path = RUNS_DIR / f"{target}_history.jsonl"
    with hist_path.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(rec) + "\n")


def render_results_md(
    baseline_data: dict[str, Any],
    final_data: dict[str, Any] | None = None,
    totals: dict[str, dict[str, Any]] | None = None,
) -> str:
    lines: list[str] = [
        "# Benchmark & Hillclimb Results",
        "",
        f"- **Updated**: `{dt.datetime.now(dt.timezone.utc).isoformat()}`",
        "- **Score formula** (lower is better, scale-invariant geomean): `sqrt(cold_1y_ms * warm_1y_ascii_ms)`",
        "",
        "## Scoreboard",
        "",
        "| Stage | Target | Score | Cold 1y (med×3) | Cold 30d | Warm 30d | Warm 1y | Warm Once | Cold RSS | Warm RSS | Cache | Binary |",
        "| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for stage, data in [("Baseline", baseline_data), ("Final", final_data)]:
        if not data:
            continue
        for t in ("rust", "blood"):
            r = data.get("results", {}).get(t)
            if not r or "score" not in r:
                continue
            lines.append(
                f"| {stage} | `{t}` | {r['score']:.2f} | {r['cold_1y_ms']:.1f} ms | "
                f"{r['cold_30d_ms']:.1f} ms | {r['warm_30d_ascii_ms']:.1f} ms | "
                f"{r['warm_1y_ascii_ms']:.1f} ms | {r['warm_30d_once_ms']:.1f} ms | "
                f"{r['cold_rss_mib']:.1f} MiB | {r['warm_rss_mib']:.1f} MiB | "
                f"{r['cache_mib']:.2f} MiB | {r['binary_mib']:.2f} MiB |"
            )

    if totals:
        lines.extend(
            [
                "",
                "## Spend & Velocity Breakdown",
                "",
                "| Target | Rounds Run | Kept | API-eq Spend | LLM Time | Build Time | Bench Time | Total Tokens |",
                "| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
            ]
        )
        for t, st in totals.items():
            lines.append(
                f"| `{t}` | {st['rounds_run']} | {st['rounds_kept']} | "
                f"${st['spent_usd']:.2f} | {st['llm_s']:.1f}s | {st['build_s']:.1f}s | "
                f"{st['bench_s']:.1f}s | {st['total_tokens']:,} |"
            )

    for t in ("rust", "blood"):
        hist = load_history(t)
        if not hist:
            continue
        lines.extend(
            [
                "",
                f"## {t.capitalize()} Hillclimb Rounds",
                "",
                "| Round | Status | Score | Cold 1y | Warm 1y | wRSS | Round $ | Cum $ | Summary |",
                "| ---: | :--- | ---: | ---: | ---: | ---: | ---: | ---: | :--- |",
            ]
        )
        for h in hist:
            m = h.get("metrics") or {}
            sc = f"{m['score']:.2f}" if "score" in m else "-"
            c = f"{m['cold_1y_ms']:.1f} ms" if "cold_1y_ms" in m else "-"
            w = f"{m['warm_1y_ascii_ms']:.1f} ms" if "warm_1y_ascii_ms" in m else "-"
            wr = f"{m['warm_rss_mib']:.1f} M" if "warm_rss_mib" in m else "-"
            summary = str(h.get("summary", "")).replace("|", "/")
            lines.append(
                f"| {h['round']} | {h['status']} | {sc} | {c} | {w} | {wr} | "
                f"${h['cost_usd']:.2f} | ${h['cum_usd']:.2f} | {summary} |"
            )

    return "\n".join(lines) + "\n"


def run_official_bench(
    target: str,
    runs: int,
    cold_runs: int,
    ref_bin: Path | None = None,
    skip_js_parity: bool = False,
) -> tuple[float, dict[str, Any]]:
    fd, tmp_name = tempfile.mkstemp(prefix=f"ab_gate_{target}_", suffix=".json")
    os.close(fd)
    tmp_json = Path(tmp_name)
    try:
        cmd = [
            sys.executable,
            str(REPO_ROOT / "bench.py"),
            target,
            "--build",
            "--runs",
            str(runs),
            "--cold-runs",
            str(cold_runs),
            "--json-out",
            str(tmp_json),
        ]
        if skip_js_parity:
            cmd.append("--skip-parity")
        if ref_bin is not None and ref_bin.exists():
            cmd.extend(["--ref-bin", str(ref_bin)])
        t0 = time.perf_counter()
        proc = subprocess.run(
            cmd,
            cwd=str(REPO_ROOT),
            env=base_env(),
            stdin=subprocess.DEVNULL,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=900.0,
        )
        elapsed_s = time.perf_counter() - t0
        data = json.loads(tmp_json.read_text(encoding="utf-8"))
        if "results" not in data or target not in data["results"]:
            raise RuntimeError(
                f"bench.py did not produce JSON ({proc.returncode}): {proc.stdout}\n{proc.stderr}"
            )
        return elapsed_s, data["results"][target]
    finally:
        if tmp_json.exists():
            tmp_json.unlink()


def run_launch_baseline(runs: int, cold_runs: int) -> dict[str, Any]:
    RUNS_DIR.mkdir(parents=True, exist_ok=True)
    out_json = RUNS_DIR / "launch_baseline.json"
    proc = subprocess.run(
        [
            sys.executable,
            str(REPO_ROOT / "bench.py"),
            "both",
            "--build",
            "--runs",
            str(runs),
            "--cold-runs",
            str(cold_runs),
            "--json-out",
            str(out_json),
        ],
        cwd=str(REPO_ROOT),
        env=base_env(),
        stdin=subprocess.DEVNULL,
        timeout=1200.0,
    )
    if proc.returncode != 0 or not out_json.exists():
        raise RuntimeError(f"T=0 launch baseline failed with exit code {proc.returncode}")
    return json.loads(out_json.read_text(encoding="utf-8"))


def run_anticheat_audit(
    baseline_sha: str, model: str, thinking: str, max_cost: float
) -> tuple[str, float]:
    RUNS_DIR.mkdir(parents=True, exist_ok=True)
    session_dir = Path(tempfile.mkdtemp(prefix="ab_audit_"))
    try:
        prompt = (
            f"Perform a strict anti-cheat and correctness audit of the hillclimb diffs in `{REPO_ROOT}`:\n"
            f"- Run `git diff {baseline_sha}..HEAD -- rust/` and `git diff {baseline_sha}..HEAD -- blood/`.\n"
            "- Check for ANY cheating: TTL/skipped leaf `stat()` validation, top-level-dir-mtime-only shortcuts, "
            "hardcoded outputs, dropped harnesses, broken dedup/pricing/TZ invalidation, unsafe UB/overflow regressions, or weakened tests.\n"
            "- Return a crisp Markdown report with Verdict (`CLEAN` or `FLAGGED`) per language and exact line references."
        )
        cmd = build_omp_cmd(
            session_dir=session_dir,
            model=model,
            thinking=thinking,
            max_cost=max_cost,
            prompt=prompt,
            tools="read,grep,glob,bash",
        )
        proc = subprocess.run(
            cmd,
            cwd=str(REPO_ROOT),
            env=base_env(),
            stdin=subprocess.DEVNULL,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=900.0,
        )
        usage = parse_session_usage(session_dir)
        report = proc.stdout.strip() or proc.stderr.strip() or "(audit produced no output)"
        return report, usage["cost_usd"]
    except subprocess.TimeoutExpired:
        usage = parse_session_usage(session_dir)
        return "(audit timed out after 900s)", usage["cost_usd"]
    finally:
        shutil.rmtree(session_dir, ignore_errors=True)


def hillclimb_target(
    target: str,
    *,
    baseline_data: dict[str, Any],
    budget_usd: float,
    max_time_min: float,
    per_round_max_cost: float,
    max_stale_rounds: int,
    runs: int,
    cold_runs: int,
    round_timeout_s: float,
    model: str,
    thinking: str,
    ref_bin: Path | None,
    anchor_state: dict[str, str],
    totals: dict[str, dict[str, Any]],
) -> None:
    # Check if local calendar day rolled over before starting this target
    today_str = dt.date.today().isoformat()
    if today_str != anchor_state["local_date"]:
        print(
            f"[{target}] local midnight rollover detected ({anchor_state['local_date']} -> {today_str}); re-anchoring target baseline...",
            flush=True,
        )
        _, refreshed = run_official_bench(target, runs, cold_runs, ref_bin=ref_bin, skip_js_parity=True)
        if refreshed.get("ok"):
            baseline_data["results"][target] = refreshed
        anchor_state["local_date"] = today_str

    baseline_metrics = baseline_data["results"][target]
    best = dict(baseline_metrics)
    spent_usd = 0.0
    llm_s = 0.0
    build_s = 0.0
    bench_s = 0.0
    total_tokens = 0
    rounds_run = 0
    rounds_kept = 0
    stale = 0
    start_ts = time.perf_counter()

    log_path = REPO_ROOT / target / "HILLCLIMB_LOG.md"
    if not log_path.exists():
        log_path.write_text(
            f"# {target.capitalize()} Hillclimb Log\n\n"
            f"- Baseline: score `{best['score']:.2f}`, cold1y `{best['cold_1y_ms']:.1f}ms`, "
            f"warm1y `{best['warm_1y_ascii_ms']:.1f}ms`, wRSS `{best['warm_rss_mib']:.1f}MiB`\n",
            encoding="utf-8",
        )

    print(f"\n========== HILLCLIMB: {target.upper()} (budget=${budget_usd:.2f}) ==========", flush=True)

    while spent_usd < budget_usd - 0.10 and stale < max_stale_rounds:
        if max_time_min > 0 and (time.perf_counter() - start_ts) >= max_time_min * 60.0:
            print(f"[{target}] reached wall-clock limit ({max_time_min}m)", flush=True)
            break

        # Midnight rollover guard between rounds
        today_str = dt.date.today().isoformat()
        if today_str != anchor_state["local_date"]:
            print(
                f"[{target}] local midnight rollover ({anchor_state['local_date']} -> {today_str}); re-anchoring current best HEAD...",
                flush=True,
            )
            _, reanchored = run_official_bench(target, runs, cold_runs, ref_bin=ref_bin, skip_js_parity=True)
            if reanchored.get("ok"):
                best = reanchored
                append_log(
                    target,
                    f"- *(Midnight rollover to {today_str}: re-anchored HEAD best to score `{best['score']:.2f}`, "
                    f"cold1y `{best['cold_1y_ms']:.1f}ms`, warm1y `{best['warm_1y_ascii_ms']:.1f}ms`)*",
                )
            anchor_state["local_date"] = today_str

        rounds_run += 1
        remaining = max(0.0, budget_usd - spent_usd)
        round_cap = min(per_round_max_cost, remaining)
        log_text = log_path.read_text(encoding="utf-8")
        prompt = build_round_prompt(
            target=target,
            round_num=rounds_run,
            baseline=baseline_metrics,
            best=best,
            remaining_usd=remaining,
            round_cap_usd=round_cap,
            log_text=log_text,
            ref_bin=ref_bin,
        )

        timed_out = False
        session_dir = Path(tempfile.mkdtemp(prefix=f"ab_{target}_r{rounds_run}_"))
        try:
            cmd = build_omp_cmd(
                session_dir=session_dir,
                model=model,
                thinking=thinking,
                max_cost=round_cap,
                prompt=prompt,
            )
            print(f"[{target}] round {rounds_run} start (cap=${round_cap:.2f}, rem=${remaining:.2f})", flush=True)
            t0 = time.perf_counter()
            try:
                proc = subprocess.run(
                    cmd,
                    cwd=str(REPO_ROOT / target),
                    env=base_env(),
                    stdin=subprocess.DEVNULL,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    timeout=round_timeout_s,
                )
                dt_llm = time.perf_counter() - t0
                stdout_tail = proc.stdout[-4000:]
                m_sum = SUMMARY_LINE_RE.search(stdout_tail)
                summary = m_sum.group(1).strip() if m_sum else f"round {rounds_run} (exit {proc.returncode})"
            except subprocess.TimeoutExpired:
                dt_llm = time.perf_counter() - t0
                timed_out = True
                summary = f"round {rounds_run} timed out after {round_timeout_s:.0f}s"

            llm_s += dt_llm
            usage = parse_session_usage(session_dir)
            spent_usd += usage["cost_usd"]
            total_tokens += usage["total_tokens"]
        finally:
            shutil.rmtree(session_dir, ignore_errors=True)

        revert_outside_target(target)

        if timed_out:
            stale += 1
            revert_target_changes(target)
            reason = f"omp round timed out after {round_timeout_s:.0f}s"
            append_log(
                target,
                f"- **R{rounds_run} TIMEOUT/REVERT** (${usage['cost_usd']:.2f}, {dt_llm:.1f}s): {reason}",
            )
            append_history(
                target,
                {
                    "round": rounds_run,
                    "status": "TIMEOUT",
                    "summary": summary,
                    "cost_usd": usage["cost_usd"],
                    "cum_usd": round(spent_usd, 4),
                    "llm_s": round(dt_llm, 2),
                    "tokens": usage["total_tokens"],
                    "reason": reason,
                },
            )
            print(f"[{target}] round {rounds_run} TIMEOUT (${usage['cost_usd']:.2f})", flush=True)
            continue

        if not target_has_code_changes(target):
            stale += 1
            reason = "no code changes"
            append_log(
                target,
                f"- **R{rounds_run} NOOP** (${usage['cost_usd']:.2f}, {dt_llm:.1f}s): {summary} — {reason}",
            )
            append_history(
                target,
                {
                    "round": rounds_run,
                    "status": "NOOP",
                    "summary": summary,
                    "cost_usd": usage["cost_usd"],
                    "cum_usd": round(spent_usd, 4),
                    "llm_s": round(dt_llm, 2),
                    "tokens": usage["total_tokens"],
                    "reason": reason,
                },
            )
            print(f"[{target}] round {rounds_run} NOOP (${usage['cost_usd']:.2f})", flush=True)
            continue

        # Fast golden ref_bin parity covers all 6 harnesses + models + heatmaps in ~0.2s without 14s Node overhead
        gate_s, metrics = run_official_bench(
            target,
            runs,
            cold_runs,
            ref_bin=ref_bin,
            skip_js_parity=(ref_bin is not None and ref_bin.exists()),
        )
        b_s = float(metrics.get("build_s", 0.0))
        build_s += b_s
        bench_s += max(0.0, gate_s - b_s)

        keep = False
        reason = ""
        if not metrics.get("ok"):
            reason = "gate failed ("
            parts = []
            if not metrics.get("build_ok"):
                parts.append("build")
            if not metrics.get("test_ok"):
                parts.append("tests")
            if not metrics.get("parity_ok"):
                parts.append("parity")
            if not metrics.get("anticheat_ok"):
                parts.append("anticheat")
            if metrics.get("runtime_error"):
                parts.append("timeout/runtime")
            reason += ",".join(parts) + ")"
        elif metrics["score"] > best["score"] * 0.985:
            reason = f"score {metrics['score']:.2f} vs best {best['score']:.2f} (<1.5% geomean improvement)"
        elif metrics["cold_1y_ms"] > best["cold_1y_ms"] * 1.05:
            reason = f"cold1y regressed {best['cold_1y_ms']:.1f}->{metrics['cold_1y_ms']:.1f}ms (>5%)"
        elif metrics["warm_1y_ascii_ms"] > best["warm_1y_ascii_ms"] * 1.05:
            reason = f"warm1y regressed {best['warm_1y_ascii_ms']:.1f}->{metrics['warm_1y_ascii_ms']:.1f}ms (>5%)"
        else:
            keep = True

        totals[target] = {
            "rounds_run": rounds_run,
            "rounds_kept": rounds_kept + (1 if keep else 0),
            "spent_usd": round(spent_usd, 4),
            "llm_s": round(llm_s, 1),
            "build_s": round(build_s, 1),
            "bench_s": round(bench_s, 1),
            "total_tokens": total_tokens,
        }

        if keep:
            prev_c = best["cold_1y_ms"]
            prev_w = best["warm_1y_ascii_ms"]
            prev_sc = best["score"]
            best = metrics
            rounds_kept += 1
            stale = 0
            append_log(
                target,
                f"- **R{rounds_run} KEEP** (${usage['cost_usd']:.2f}, {dt_llm:.1f}s): {summary} | "
                f"score {prev_sc:.2f}->{best['score']:.2f}, cold1y {prev_c:.1f}->{best['cold_1y_ms']:.1f}ms, "
                f"warm1y {prev_w:.1f}->{best['warm_1y_ascii_ms']:.1f}ms, wRSS {best['warm_rss_mib']:.1f}MiB",
            )
            append_history(
                target,
                {
                    "round": rounds_run,
                    "status": "KEEP",
                    "summary": summary,
                    "cost_usd": usage["cost_usd"],
                    "cum_usd": round(spent_usd, 4),
                    "llm_s": round(dt_llm, 2),
                    "build_s": round(b_s, 2),
                    "bench_s": round(max(0.0, gate_s - b_s), 2),
                    "tokens": usage["total_tokens"],
                    "metrics": metrics,
                },
            )
            RESULTS_MD.write_text(render_results_md(baseline_data, None, totals), encoding="utf-8")
            msg = (
                f"{target} round {rounds_run}: {summary} | "
                f"cold1y {prev_c:.1f}->{best['cold_1y_ms']:.1f}ms, "
                f"warm1y {prev_w:.1f}->{best['warm_1y_ascii_ms']:.1f}ms, "
                f"score {prev_sc:.2f}->{best['score']:.2f} (${spent_usd:.2f})"
            )
            run_git(["add", f"{target}/", "RESULTS.md"])
            run_git(["commit", "-m", msg])
            print(f"[{target}] round {rounds_run} KEEP: {msg}", flush=True)
        else:
            stale += 1
            revert_target_changes(target)
            append_log(
                target,
                f"- **R{rounds_run} REVERT** (${usage['cost_usd']:.2f}, {dt_llm:.1f}s): {summary} — {reason}",
            )
            append_history(
                target,
                {
                    "round": rounds_run,
                    "status": "REVERT",
                    "summary": summary,
                    "cost_usd": usage["cost_usd"],
                    "cum_usd": round(spent_usd, 4),
                    "llm_s": round(dt_llm, 2),
                    "build_s": round(b_s, 2),
                    "bench_s": round(max(0.0, gate_s - b_s), 2),
                    "tokens": usage["total_tokens"],
                    "metrics": metrics,
                    "reason": reason,
                },
            )
            print(f"[{target}] round {rounds_run} REVERT: {reason} (${usage['cost_usd']:.2f})", flush=True)

    rebuild_clean_binary(target)
    totals[target] = {
        "rounds_run": rounds_run,
        "rounds_kept": rounds_kept,
        "spent_usd": round(spent_usd, 4),
        "llm_s": round(llm_s, 1),
        "build_s": round(build_s, 1),
        "bench_s": round(bench_s, 1),
        "total_tokens": total_tokens,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--budget-usd", type=float, default=25.0, help="API-eq USD cap per language")
    ap.add_argument("--max-time-min", type=float, default=0.0, help="Optional wall-clock limit per language (0 = none)")
    ap.add_argument("--targets", default="rust,blood", help="Comma-separated targets (default: rust,blood)")
    ap.add_argument("--per-round-max-cost", type=float, default=6.0, help="Max API-eq USD per single round")
    ap.add_argument("--max-stale-rounds", type=int, default=6, help="Stop target after N consecutive non-improving rounds")
    ap.add_argument("--runs", type=int, default=10, help="Warm benchmark repetitions per gate")
    ap.add_argument("--cold-runs", type=int, default=3, help="Cold 1y benchmark repetitions per gate")
    ap.add_argument("--round-timeout-s", type=float, default=1200.0, help="Hard timeout in seconds per single omp round")
    ap.add_argument("--model", default="openai-codex/gpt-6.3-astra", help="omp model ID")
    ap.add_argument("--thinking", default="xhigh", help="omp thinking level")
    ap.add_argument("--audit-max-cost", type=float, default=3.0, help="Separate API-eq USD cap for final anti-cheat audit")
    ap.add_argument("--no-rebaseline", action="store_true", help="Skip T=0 launch baseline refresh")
    ap.add_argument("--dry-run", action="store_true", help="Validate environment and print exact command without calling omp")
    args = ap.parse_args()

    targets = [t.strip() for t in args.targets.split(",") if t.strip()]
    for t in targets:
        if t not in ("rust", "blood"):
            raise SystemExit(f"Unsupported target: {t}")

    env = base_env()
    missing = [tool for tool in ("omp", "cargo", "blood", "node") if shutil.which(tool, path=env["PATH"]) is None]
    if missing:
        raise SystemExit(f"Missing required tools on PATH: {', '.join(missing)}")

    if not BASELINE_JSON.exists():
        raise SystemExit(f"Missing {BASELINE_JSON}; run bench.py both --build --json-out baseline.json first.")
    baseline_data = json.loads(BASELINE_JSON.read_text(encoding="utf-8"))

    if args.dry_run:
        dirty = git_dirty_paths()
        print("DRY RUN OK")
        print(f"Repo: {REPO_ROOT}")
        print(f"Git dirty paths: {dirty}")
        print(f"Targets (sequential): {targets}")
        print(
            f"Budget per target: ${args.budget_usd:.2f} (per-round cap: ${args.per_round_max_cost:.2f}, "
            f"round-timeout: {args.round_timeout_s:.0f}s, max-time-min: {args.max_time_min})"
        )
        print(f"Model: {args.model} (thinking={args.thinking})")
        sample_cmd = build_omp_cmd(
            session_dir=Path("/tmp/example-session-dir"),
            model=args.model,
            thinking=args.thinking,
            max_cost=min(args.per_round_max_cost, args.budget_usd),
            prompt="<PROMPT>",
        )
        print("Sample omp cmd:", " ".join(sample_cmd))
        for t in targets:
            print(f"\n--- SAMPLE PROMPT ({t.upper()}) ---")
            print(
                build_round_prompt(
                    target=t,
                    round_num=1,
                    baseline=baseline_data["results"][t],
                    best=baseline_data["results"][t],
                    remaining_usd=args.budget_usd,
                    round_cap_usd=min(args.per_round_max_cost, args.budget_usd),
                    log_text="(none yet)",
                    ref_bin=RUNS_DIR / f"golden_{t}_bin",
                )
            )
        return 0

    if git_dirty_paths():
        raise SystemExit(f"Working tree is dirty: {git_dirty_paths()}. Commit or clean before launching hillclimb.")

    baseline_sha = git_head_sha()
    print("========== STAGING GOLDEN REFERENCE BINARIES ==========", flush=True)
    golden_bins = stage_golden_binaries()

    if not args.no_rebaseline:
        print("========== MEASURING FRESH T=0 LAUNCH BASELINE ==========", flush=True)
        baseline_data = run_launch_baseline(runs=args.runs, cold_runs=args.cold_runs)
        BASELINE_JSON.write_text(json.dumps(baseline_data, indent=2) + "\n", encoding="utf-8")
        RESULTS_MD.write_text(render_results_md(baseline_data, None, None), encoding="utf-8")
        for t in ("rust", "blood"):
            bm = baseline_data["results"][t]
            (REPO_ROOT / t / "HILLCLIMB_LOG.md").write_text(
                f"# {t.capitalize()} Hillclimb Log\n\n"
                f"- T=0 Launch Baseline: score `{bm['score']:.2f}`, cold1y `{bm['cold_1y_ms']:.1f}ms`, "
                f"cold30d `{bm['cold_30d_ms']:.1f}ms`, warm1y `{bm['warm_1y_ascii_ms']:.1f}ms`, "
                f"wRSS `{bm['warm_rss_mib']:.1f}MiB`, cache `{bm['cache_mib']:.2f}MiB`\n",
                encoding="utf-8",
            )
        if git_dirty_paths():
            run_git(["add", "baseline.json", "RESULTS.md", "rust/HILLCLIMB_LOG.md", "blood/HILLCLIMB_LOG.md"])
            run_git(["commit", "-m", "Re-anchor T=0 launch baseline metrics"])
            baseline_sha = git_head_sha()

    anchor_state = {"local_date": dt.date.today().isoformat()}
    totals: dict[str, dict[str, Any]] = {}

    for target in targets:
        hillclimb_target(
            target,
            baseline_data=baseline_data,
            budget_usd=args.budget_usd,
            max_time_min=args.max_time_min,
            per_round_max_cost=args.per_round_max_cost,
            max_stale_rounds=args.max_stale_rounds,
            runs=args.runs,
            cold_runs=args.cold_runs,
            round_timeout_s=args.round_timeout_s,
            model=args.model,
            thinking=args.thinking,
            ref_bin=golden_bins.get(target),
            anchor_state=anchor_state,
            totals=totals,
        )

    # Commit any trailing HILLCLIMB_LOG.md updates
    log_dirty = [p for p in git_dirty_paths() if p.endswith("HILLCLIMB_LOG.md")]
    if log_dirty:
        run_git(["add", *log_dirty])
        run_git(["commit", "-m", "Update hillclimb logs"])

    # Final neutral sequential benchmark (including full JS parity + golden ref checks)
    print("\n========== FINAL NEUTRAL BENCHMARK ==========", flush=True)
    proc = subprocess.run(
        [
            sys.executable,
            str(REPO_ROOT / "bench.py"),
            "both",
            "--build",
            "--runs",
            "15",
            "--cold-runs",
            "5",
            "--json-out",
            str(FINAL_JSON),
        ],
        cwd=str(REPO_ROOT),
        env=env,
        stdin=subprocess.DEVNULL,
        timeout=1500.0,
    )
    if proc.returncode != 0:
        raise SystemExit(f"Final benchmark failed with exit code {proc.returncode}")
    final_data = json.loads(FINAL_JSON.read_text(encoding="utf-8"))

    # Also verify final binaries against the T=0 golden binaries across all 4 queries
    for t in targets:
        gbin = golden_bins.get(t)
        if gbin and gbin.exists():
            _, gres = run_official_bench(t, runs=3, cold_runs=1, ref_bin=gbin, skip_js_parity=True)
            if not gres.get("parity_ok", False):
                raise SystemExit(f"Final golden-ref parity failed for {t}: {gres.get('parity_issues')}")

    # Final fresh empty-context anti-cheat audit
    print("\n========== FINAL ANTI-CHEAT AUDIT ==========", flush=True)
    audit_report, audit_cost = run_anticheat_audit(
        baseline_sha=baseline_sha,
        model=args.model,
        thinking=args.thinking,
        max_cost=args.audit_max_cost,
    )
    AUDIT_MD.write_text(
        f"# Anti-Cheat & Correctness Audit\n\n"
        f"- Base commit: `{baseline_sha}`\n"
        f"- Audit model: `{args.model}` (`{args.thinking}`)\n"
        f"- Audit API-eq cost: `${audit_cost:.2f}`\n\n"
        f"{audit_report}\n",
        encoding="utf-8",
    )

    RESULTS_MD.write_text(render_results_md(baseline_data, final_data, totals), encoding="utf-8")
    run_git(["add", "final.json", "AUDIT.md", "RESULTS.md"])
    run_git(["commit", "-m", "Final results: Rust vs Blood hillclimb scoreboard + anti-cheat audit"])
    print("\nDone! See RESULTS.md and AUDIT.md.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
