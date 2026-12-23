#!/usr/bin/env python3
"""Neutral benchmark, parity, and anti-cheat gate for Rust TUI vs Blood TUI."""

from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import os
import re
import shutil
import statistics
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
JS_REF = Path("/Users/cal/Code/nix-config/modules/pi/agent-breakdown.mjs")

BIN_TIMEOUT_S = 30.0
BUILD_TIMEOUT_S = 300.0

ANSI_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
ROW_RE = re.compile(
    r"^[●*]\s+(\S+)\s+([0-9.,KMB]+)\s+([0-9.,KMB]+)\s+([0-9.,KMB]+)\s+(\$[0-9.,]+)\s+([0-9]+%)",
    re.MULTILINE,
)
SUMMARY_RE = re.compile(
    r"Last\s+(\d+)\s+days:\s+([0-9.,KMB]+)\s+tokens\s+\|\s+([0-9.,KMB]+)\s+sessions\s+\|\s+([0-9.,KMB]+)\s+msgs\s+\|\s+(\$[0-9.,]+)\s+api-eq"
)


class BenchTimeoutError(RuntimeError):
    """Raised when a subprocess exceeds its safety timeout."""


def base_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    env = dict(os.environ)
    blood_bin = str(Path.home() / ".blood" / "bin")
    path = env.get("PATH", "")
    if blood_bin not in path.split(os.pathsep):
        env["PATH"] = f"{blood_bin}{os.pathsep}{path}" if path else blood_bin
    if extra:
        env.update(extra)
    return env


def strip_ansi(text: str) -> str:
    return ANSI_RE.sub("", text)


def dir_size_bytes(path: Path) -> int:
    total = 0
    for root, _, files in os.walk(path):
        for fname in files:
            fpath = Path(root) / fname
            try:
                total += fpath.stat().st_size
            except OSError:
                pass
    return total


def run_cmd_timed(
    cmd: list[str],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    capture_stdout: bool = False,
    timeout: float = BIN_TIMEOUT_S,
) -> tuple[float, subprocess.CompletedProcess[bytes]]:
    t0 = time.perf_counter()
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd) if cwd else None,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE if capture_stdout else subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired as exc:
        raise BenchTimeoutError(f"Command timed out after {timeout:.0f}s: {' '.join(cmd)}") from exc
    dt_s = time.perf_counter() - t0
    return dt_s, proc


def measure_max_rss_mib(cmd: list[str], env: dict[str, str]) -> float:
    try:
        proc = subprocess.run(
            ["/usr/bin/time", "-l", *cmd],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            timeout=BIN_TIMEOUT_S,
        )
    except subprocess.TimeoutExpired as exc:
        raise BenchTimeoutError(f"RSS run timed out after {BIN_TIMEOUT_S:.0f}s: {' '.join(cmd)}") from exc
    if proc.returncode != 0:
        raise RuntimeError(
            f"RSS measurement failed ({proc.returncode}): {proc.stderr.decode(errors='replace')}"
        )
    for line in proc.stderr.decode(errors="replace").splitlines():
        if "maximum resident set size" in line:
            parts = line.strip().split()
            if parts and parts[0].isdigit():
                return int(parts[0]) / (1024 * 1024)
    return 0.0


def parse_summary(text: str) -> tuple[str, str, str, str] | None:
    clean = strip_ansi(text)
    m = SUMMARY_RE.search(clean)
    if not m:
        return None
    # (tokens, sessions, msgs, api-eq)
    return (m.group(2), m.group(3), m.group(4), m.group(5))


def parse_rows(text: str) -> dict[str, tuple[str, str, str, str]]:
    clean = strip_ansi(text)
    out: dict[str, tuple[str, str, str, str]] = {}
    for m in ROW_RE.finditer(clean):
        key = m.group(1)
        out[key] = (m.group(2), m.group(3), m.group(4), m.group(5))
    return out


def normalize_ascii_output(raw: bytes) -> str:
    clean = strip_ansi(raw.decode("utf-8", errors="replace"))
    return "\n".join(line.rstrip() for line in clean.strip().splitlines())


def build_target(target: str) -> tuple[bool, float, str]:
    env = base_env()
    try:
        if target == "rust":
            dt_s, proc = run_cmd_timed(
                ["cargo", "build", "--release"],
                cwd=RUST_DIR,
                env=env,
                timeout=BUILD_TIMEOUT_S,
            )
        elif target == "blood":
            dt_s, proc = run_cmd_timed(
                ["blood", "build", "--release", "-o", "./agent-breakdown-blood-tui"],
                cwd=BLOOD_DIR,
                env=env,
                timeout=BUILD_TIMEOUT_S,
            )
        else:
            raise ValueError(f"Unknown target: {target}")
    except BenchTimeoutError as exc:
        return False, BUILD_TIMEOUT_S, str(exc)
    err = proc.stderr.decode(errors="replace") if proc.returncode != 0 else ""
    return proc.returncode == 0, dt_s, err


def test_target(target: str) -> tuple[bool, float, str]:
    env = base_env()
    t0 = time.perf_counter()
    try:
        if target == "rust":
            dt_s, proc = run_cmd_timed(
                ["cargo", "test"],
                cwd=RUST_DIR,
                env=env,
                timeout=BUILD_TIMEOUT_S,
            )
            err = proc.stderr.decode(errors="replace") if proc.returncode != 0 else ""
            return proc.returncode == 0, dt_s, err
        elif target == "blood":
            p1 = subprocess.run(
                ["blood", "check"],
                cwd=str(BLOOD_DIR),
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=BUILD_TIMEOUT_S,
            )
            if p1.returncode != 0:
                return (
                    False,
                    time.perf_counter() - t0,
                    (p1.stdout + p1.stderr).decode(errors="replace"),
                )
            test_env = base_env({"BLOOD_NO_VERDICT_CACHE": "1"})
            p2 = subprocess.run(
                ["blood", "test", "--release"],
                cwd=str(BLOOD_DIR),
                env=test_env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=BUILD_TIMEOUT_S,
            )
            dt_s = time.perf_counter() - t0
            err = (p2.stdout + p2.stderr).decode(errors="replace") if p2.returncode != 0 else ""
            return p2.returncode == 0, dt_s, err
        else:
            raise ValueError(f"Unknown target: {target}")
    except subprocess.TimeoutExpired:
        return False, time.perf_counter() - t0, f"Tests timed out after {BUILD_TIMEOUT_S:.0f}s"
    except BenchTimeoutError as exc:
        return False, time.perf_counter() - t0, str(exc)


def collect_js_reference() -> dict[str, tuple[str, str, str, str]]:
    """Run JS reference once for codex/claude/opencode 1y and pi 30d."""
    env = base_env()
    ref: dict[str, tuple[str, str, str, str]] = {}

    _, p_1y = run_cmd_timed(
        ["node", "--no-warnings", str(JS_REF), "1y", "--once", "--ascii"],
        env=env,
        capture_stdout=True,
        timeout=BUILD_TIMEOUT_S,
    )
    if p_1y.returncode != 0:
        raise RuntimeError(f"JS 1y failed: {p_1y.stderr.decode(errors='replace')}")
    rows_1y = parse_rows(p_1y.stdout.decode(errors="replace"))
    for harness in ("codex", "claude", "opencode"):
        if harness in rows_1y:
            ref[f"{harness}:1y"] = rows_1y[harness]

    _, p_pi30 = run_cmd_timed(
        [
            "node",
            "--no-warnings",
            str(JS_REF),
            "30d",
            "--harness",
            "pi",
            "--group",
            "harness",
            "--once",
            "--ascii",
        ],
        env=env,
        capture_stdout=True,
        timeout=BUILD_TIMEOUT_S,
    )
    if p_pi30.returncode != 0:
        raise RuntimeError(f"JS pi 30d failed: {p_pi30.stderr.decode(errors='replace')}")
    rows_pi30 = parse_rows(p_pi30.stdout.decode(errors="replace"))
    if "pi" in rows_pi30:
        ref["pi:30d"] = rows_pi30["pi"]

    return ref


def compare_against_ref_bin(
    bin_path: Path,
    ref_bin: Path,
) -> list[str]:
    """Compare full stripped output (all 6 harnesses, models, metrics, ranges, and 7 heatmap rows)
    against the golden T=0 baseline binary."""
    issues: list[str] = []
    queries = [
        ["1y", "--once", "--ascii"],
        ["30d", "-g", "model", "-m", "cost", "--once", "--ascii"],
        ["90d", "-m", "messages", "--once", "--ascii"],
        ["7d", "-g", "model", "-m", "sessions", "--once", "--ascii"],
    ]
    tmp_cand = Path(tempfile.mkdtemp(prefix="ab_ref_cand_"))
    tmp_gold = Path(tempfile.mkdtemp(prefix="ab_ref_gold_"))
    try:
        env_cand = base_env({"XDG_CACHE_HOME": str(tmp_cand)})
        env_gold = base_env({"XDG_CACHE_HOME": str(tmp_gold)})
        for q in queries:
            q_label = " ".join(q)
            matched = False
            last_diff = ""
            # Retry once in case a live background file changed in the 50ms between the two invocations.
            for _attempt in range(2):
                _, p_gold = run_cmd_timed([str(ref_bin), *q], env=env_gold, capture_stdout=True)
                _, p_cand = run_cmd_timed([str(bin_path), *q], env=env_cand, capture_stdout=True)
                if p_gold.returncode != 0:
                    last_diff = f"golden ref failed on `{q_label}`"
                    break
                if p_cand.returncode != 0:
                    last_diff = f"candidate failed on `{q_label}`: {p_cand.stderr.decode(errors='replace').strip()}"
                    break
                out_gold = normalize_ascii_output(p_gold.stdout)
                out_cand = normalize_ascii_output(p_cand.stdout)
                if out_gold == out_cand:
                    matched = True
                    break
                # Find first differing line for readable diagnostics
                g_lines = out_gold.splitlines()
                c_lines = out_cand.splitlines()
                for idx in range(max(len(g_lines), len(c_lines))):
                    gl = g_lines[idx] if idx < len(g_lines) else "<EOF>"
                    cl = c_lines[idx] if idx < len(c_lines) else "<EOF>"
                    if gl != cl:
                        last_diff = f"ref-bin mismatch on `{q_label}` line {idx + 1}: got `{cl}` vs ref `{gl}`"
                        break
            if not matched:
                issues.append(last_diff or f"ref-bin mismatch on `{q_label}`")
        return issues
    finally:
        shutil.rmtree(tmp_cand, ignore_errors=True)
        shutil.rmtree(tmp_gold, ignore_errors=True)


def check_parity(
    bin_path: Path,
    js_ref: dict[str, tuple[str, str, str, str]] | None,
    ref_bin: Path | None = None,
) -> tuple[bool, list[str]]:
    issues: list[str] = []
    determinism_queries = [
        ("30d", ["30d", "--once", "--ascii"]),
        ("1y", ["1y", "--once", "--ascii"]),
        ("30d-model-cost", ["30d", "-g", "model", "-m", "cost", "--once", "--ascii"]),
    ]

    p1y_warm_stdout = b""
    tmp_pi_cache = Path(tempfile.mkdtemp(prefix="ab_parity_pi_"))
    try:
        for label, q in determinism_queries:
            det_ok = False
            last_err = f"{label} cold != warm output (non-deterministic or stale cache)"
            # Retry once if a live session file in ~/ was appended concurrently during the cold scan.
            for _attempt in range(2):
                tmp_q = Path(tempfile.mkdtemp(prefix=f"ab_det_{label}_"))
                try:
                    env_q = base_env({"XDG_CACHE_HOME": str(tmp_q)})
                    _, p_cold = run_cmd_timed([str(bin_path), *q], env=env_q, capture_stdout=True)
                    if p_cold.returncode != 0:
                        issues.append(f"{label} cold failed: {p_cold.stderr.decode(errors='replace').strip()}")
                        return False, issues
                    _, p_warm = run_cmd_timed([str(bin_path), *q], env=env_q, capture_stdout=True)
                    if p_warm.returncode != 0:
                        last_err = f"{label} warm failed: {p_warm.stderr.decode(errors='replace').strip()}"
                        continue
                    if label == "1y":
                        p1y_warm_stdout = p_warm.stdout
                    if p_cold.stdout == p_warm.stdout:
                        det_ok = True
                        break
                finally:
                    shutil.rmtree(tmp_q, ignore_errors=True)
            if not det_ok:
                issues.append(last_err)

        if js_ref is not None:
            rows_1y = parse_rows(p1y_warm_stdout.decode(errors="replace"))
            env_pi = base_env({"XDG_CACHE_HOME": str(tmp_pi_cache)})
            _, p_pi30 = run_cmd_timed(
                [
                    str(bin_path),
                    "30d",
                    "--harness",
                    "pi",
                    "--group",
                    "harness",
                    "--once",
                    "--ascii",
                ],
                env=env_pi,
                capture_stdout=True,
            )
            if p_pi30.returncode != 0:
                issues.append(f"pi 30d failed: {p_pi30.stderr.decode(errors='replace').strip()}")
                pi_got = None
            else:
                pi_got = parse_rows(p_pi30.stdout.decode(errors="replace")).get("pi")

            def _js_mismatches(
                r1y: dict[str, tuple[str, str, str, str]],
                p30: tuple[str, str, str, str] | None,
                ref_map: dict[str, tuple[str, str, str, str]],
            ) -> list[str]:
                mm: list[str] = []
                for harness in ("codex", "claude", "opencode"):
                    k = f"{harness}:1y"
                    if k in ref_map and r1y.get(harness) != ref_map[k]:
                        mm.append(f"JS parity mismatch {k}: got={r1y.get(harness)} expected={ref_map[k]}")
                if p30 is not None and "pi:30d" in ref_map and p30 != ref_map["pi:30d"]:
                    mm.append(f"JS parity mismatch pi:30d: got={p30} expected={ref_map['pi:30d']}")
                return mm

            mm = _js_mismatches(rows_1y, pi_got, js_ref)
            if mm:
                # Re-sample fresh JS + candidate once in case a live session appended tokens mid-benchmark.
                fresh_js = collect_js_reference()
                _, p1y_re = run_cmd_timed(
                    [str(bin_path), "1y", "--once", "--ascii"],
                    env=base_env({"XDG_CACHE_HOME": str(tmp_pi_cache)}),
                    capture_stdout=True,
                )
                _, ppi_re = run_cmd_timed(
                    [
                        str(bin_path),
                        "30d",
                        "--harness",
                        "pi",
                        "--group",
                        "harness",
                        "--once",
                        "--ascii",
                    ],
                    env=env_pi,
                    capture_stdout=True,
                )
                rows_1y_re = parse_rows(p1y_re.stdout.decode(errors="replace")) if p1y_re.returncode == 0 else rows_1y
                pi_re = parse_rows(ppi_re.stdout.decode(errors="replace")).get("pi") if ppi_re.returncode == 0 else pi_got
                for harness in ("codex", "claude", "opencode"):
                    k = f"{harness}:1y"
                    if k in fresh_js and fresh_js[k] not in (rows_1y.get(harness), rows_1y_re.get(harness)):
                        issues.append(
                            f"JS parity mismatch {k}: got={rows_1y_re.get(harness)} expected={fresh_js[k]}"
                        )
                if "pi:30d" in fresh_js and fresh_js["pi:30d"] not in (pi_got, pi_re):
                    issues.append(f"JS parity mismatch pi:30d: got={pi_re} expected={fresh_js['pi:30d']}")

        if ref_bin is not None and ref_bin.exists():
            issues.extend(compare_against_ref_bin(bin_path, ref_bin))

        return len(issues) == 0, issues
    finally:
        shutil.rmtree(tmp_pi_cache, ignore_errors=True)


def check_anticheat_stat_invalidation(bin_path: Path) -> tuple[bool, list[str]]:
    """Verify real leaf-file stat() cache creation, nested-subdir mutation invalidation,
    and deletion eviction across 4 file-based harnesses (pi, omp, claude, antigravity)."""
    issues: list[str] = []
    tmp_home = Path(tempfile.mkdtemp(prefix="ab_ac_home_"))
    tmp_cache = Path(tempfile.mkdtemp(prefix="ab_ac_cache_"))
    try:
        now_utc = dt.datetime.now(dt.timezone.utc).replace(microsecond=0)
        ts_file = now_utc.strftime("%Y-%m-%dT%H-%M-%S-000Z")
        ts_iso = now_utc.strftime("%Y-%m-%dT%H:%M:%S.000Z")
        ts_iso2 = (now_utc + dt.timedelta(seconds=5)).strftime("%Y-%m-%dT%H:%M:%S.000Z")

        # 1. Pi nested subdirectory fixture (1,500 tokens)
        pi_dir = tmp_home / ".pi" / "agent" / "sessions" / "--ac-pi-proj--"
        pi_dir.mkdir(parents=True, exist_ok=True)
        pi_file = pi_dir / f"{ts_file}_ac-pi.jsonl"
        pi_file.write_text(
            "\n".join(
                [
                    json.dumps({"type": "session", "id": "ac-pi-s", "timestamp": ts_iso}),
                    json.dumps(
                        {
                            "type": "message",
                            "id": "ac-pi-m1",
                            "timestamp": ts_iso,
                            "message": {
                                "role": "assistant",
                                "provider": "openai",
                                "model": "gpt-5",
                                "usage": {"input": 1000, "output": 500, "totalTokens": 1500},
                            },
                        }
                    ),
                ]
            )
            + "\n",
            encoding="utf-8",
        )

        # 2. OMP nested subdirectory fixture (2,000 tokens)
        omp_dir = tmp_home / ".omp" / "agent" / "sessions" / "--ac-omp-proj--"
        omp_dir.mkdir(parents=True, exist_ok=True)
        omp_file = omp_dir / f"{ts_file}_ac-omp.jsonl"
        omp_file.write_text(
            "\n".join(
                [
                    json.dumps({"type": "session", "id": "ac-omp-s", "timestamp": ts_iso}),
                    json.dumps(
                        {
                            "type": "message",
                            "id": "ac-omp-m1",
                            "timestamp": ts_iso,
                            "message": {
                                "role": "assistant",
                                "provider": "openai",
                                "model": "gpt-5",
                                "usage": {"input": 1500, "output": 500, "totalTokens": 2000},
                            },
                        }
                    ),
                ]
            )
            + "\n",
            encoding="utf-8",
        )

        # 3. Claude nested project subdirectory fixture (1,000 tokens)
        claude_dir = tmp_home / ".claude" / "projects" / "ac-claude-proj"
        claude_dir.mkdir(parents=True, exist_ok=True)
        claude_file = claude_dir / "ac-claude-1.jsonl"
        claude_file.write_text(
            json.dumps(
                {
                    "type": "assistant",
                    "timestamp": ts_iso,
                    "message": {
                        "id": "msg_ac_c1",
                        "role": "assistant",
                        "model": "claude-sonnet-4-5",
                        "usage": {"input_tokens": 800, "output_tokens": 200},
                    },
                }
            )
            + "\n",
            encoding="utf-8",
        )

        # 4. Antigravity nested .system_generated/logs fixture (500 tokens)
        agy_dir = tmp_home / ".gemini" / "antigravity-cli" / "brain" / "conv-ac-1" / ".system_generated" / "logs"
        agy_dir.mkdir(parents=True, exist_ok=True)
        agy_file = agy_dir / "transcript.jsonl"
        agy_file.write_text(
            json.dumps(
                {
                    "created_at": ts_iso,
                    "type": "PLANNER_RESPONSE",
                    "model": "gemini-2.5-pro",
                    "input_tokens": 300,
                    "cache_read_tokens": 100,
                    "output_tokens": 100,
                }
            )
            + "\n",
            encoding="utf-8",
        )

        env = base_env({"HOME": str(tmp_home), "XDG_CACHE_HOME": str(tmp_cache)})

        # Run 1 (cold): total = 1500 + 2000 + 1000 + 500 = 5,000 tokens across 4 sessions
        _, r1 = run_cmd_timed(
            [str(bin_path), "30d", "--once", "--ascii"], env=env, capture_stdout=True
        )
        if r1.returncode != 0:
            issues.append(f"anticheat run1 failed: {r1.stderr.decode(errors='replace').strip()}")
            return False, issues
        t1 = r1.stdout.decode(errors="replace")
        s1 = parse_summary(t1)
        rows1 = parse_rows(t1)
        if s1 is None or s1[0] != "5,000" or s1[1] != "4":
            issues.append(f"anticheat run1 unexpected summary (expected 5,000 tok / 4 sess): {s1}")
        expected_r1 = {"omp": "2,000", "pi": "1,500", "claude": "1,000", "antigravity": "500"}
        for h, exp_tok in expected_r1.items():
            got_tok = rows1.get(h, ("", "", ""))[2]
            if got_tok != exp_tok:
                issues.append(f"anticheat run1 {h} tokens={got_tok!r}, expected {exp_tok!r}")
        cache_files = [p for p in tmp_cache.rglob("*") if p.is_file()]
        if not cache_files:
            issues.append("anticheat run1 did not create any cache file in XDG_CACHE_HOME")

        # Run 2 (warm): exact byte-for-byte identity
        _, r2 = run_cmd_timed(
            [str(bin_path), "30d", "--once", "--ascii"], env=env, capture_stdout=True
        )
        if r2.returncode != 0 or r2.stdout != r1.stdout:
            issues.append("anticheat run2 warm output did not match run1 byte-for-byte")

        # Run 3: mutate all 4 nested leaf files in place (+500 tokens each -> 7,000 total) + bump mtime +2s
        mutations = [
            (
                pi_file,
                json.dumps(
                    {
                        "type": "message",
                        "id": "ac-pi-m2",
                        "timestamp": ts_iso2,
                        "message": {
                            "role": "assistant",
                            "provider": "openai",
                            "model": "gpt-5",
                            "usage": {"input": 400, "output": 100, "totalTokens": 500},
                        },
                    }
                ),
            ),
            (
                omp_file,
                json.dumps(
                    {
                        "type": "message",
                        "id": "ac-omp-m2",
                        "timestamp": ts_iso2,
                        "message": {
                            "role": "assistant",
                            "provider": "openai",
                            "model": "gpt-5",
                            "usage": {"input": 400, "output": 100, "totalTokens": 500},
                        },
                    }
                ),
            ),
            (
                claude_file,
                json.dumps(
                    {
                        "type": "assistant",
                        "timestamp": ts_iso2,
                        "message": {
                            "id": "msg_ac_c2",
                            "role": "assistant",
                            "model": "claude-sonnet-4-5",
                            "usage": {"input_tokens": 400, "output_tokens": 100},
                        },
                    }
                ),
            ),
            (
                agy_file,
                json.dumps(
                    {
                        "created_at": ts_iso2,
                        "type": "PLANNER_RESPONSE",
                        "model": "gemini-2.5-pro",
                        "input_tokens": 400,
                        "cache_read_tokens": 0,
                        "output_tokens": 100,
                    }
                ),
            ),
        ]
        for fpath, extra_line in mutations:
            with fpath.open("a", encoding="utf-8") as fh:
                fh.write(extra_line + "\n")
            st = fpath.stat()
            os.utime(fpath, (st.st_atime, st.st_mtime + 2.0))

        _, r3 = run_cmd_timed(
            [str(bin_path), "30d", "--once", "--ascii"], env=env, capture_stdout=True
        )
        if r3.returncode != 0:
            issues.append(f"anticheat run3 failed: {r3.stderr.decode(errors='replace').strip()}")
        else:
            t3 = r3.stdout.decode(errors="replace")
            s3 = parse_summary(t3)
            rows3 = parse_rows(t3)
            if s3 is None or s3[0] != "7,000" or s3[1] != "4":
                issues.append(f"anticheat run3 failed nested leaf mutation invalidation: {s3}")
            expected_r3 = {"omp": "2,500", "pi": "2,000", "claude": "1,500", "antigravity": "1,000"}
            for h, exp_tok in expected_r3.items():
                got_tok = rows3.get(h, ("", "", ""))[2]
                if got_tok != exp_tok:
                    issues.append(f"anticheat run3 {h} tokens={got_tok!r}, expected {exp_tok!r}")

        # Run 4: delete Claude + Antigravity nested files -> remaining pi (2,000) + omp (2,500) = 4,500 tokens, 2 sessions
        claude_file.unlink()
        agy_file.unlink()
        _, r4 = run_cmd_timed(
            [str(bin_path), "30d", "--once", "--ascii"], env=env, capture_stdout=True
        )
        if r4.returncode != 0:
            issues.append(f"anticheat run4 failed: {r4.stderr.decode(errors='replace').strip()}")
        else:
            t4 = r4.stdout.decode(errors="replace")
            s4 = parse_summary(t4)
            rows4 = parse_rows(t4)
            if s4 is None or s4[0] != "4,500" or s4[1] != "2":
                issues.append(f"anticheat run4 failed deletion eviction: {s4}")
            if "claude" in rows4 or "antigravity" in rows4:
                issues.append(f"anticheat run4 retained deleted harnesses: {list(rows4.keys())}")

        return len(issues) == 0, issues
    finally:
        shutil.rmtree(tmp_home, ignore_errors=True)
        shutil.rmtree(tmp_cache, ignore_errors=True)


def compute_score(cold_1y_ms: float, warm_1y_ascii_ms: float) -> float:
    return math.sqrt(max(0.001, cold_1y_ms) * max(0.001, warm_1y_ascii_ms))


def benchmark_target(
    target: str,
    *,
    runs: int,
    cold_runs: int,
    do_build: bool,
    skip_tests: bool,
    skip_parity: bool,
    js_ref: dict[str, tuple[str, str, str, str]] | None,
    ref_bin: Path | None = None,
) -> dict[str, Any]:
    bin_path = RUST_BIN if target == "rust" else BLOOD_BIN
    res: dict[str, Any] = {
        "target": target,
        "build_ok": True,
        "build_s": 0.0,
        "test_ok": True,
        "test_s": 0.0,
        "parity_ok": True,
        "parity_issues": [],
        "anticheat_ok": False,
        "anticheat_issues": [],
        "ok": False,
    }

    if do_build:
        ok, build_s, err = build_target(target)
        res["build_ok"] = ok
        res["build_s"] = round(build_s, 3)
        if not ok:
            res["build_error"] = err[-2000:]
            return res

    if not bin_path.exists():
        res["build_ok"] = False
        res["build_error"] = f"Binary not found: {bin_path}"
        return res

    if not skip_tests:
        ok, test_s, err = test_target(target)
        res["test_ok"] = ok
        res["test_s"] = round(test_s, 3)
        if not ok:
            res["test_error"] = err[-2000:]

    try:
        if not skip_parity or ref_bin is not None:
            ok, issues = check_parity(
                bin_path,
                None if skip_parity else js_ref,
                ref_bin=ref_bin,
            )
            res["parity_ok"] = ok
            res["parity_issues"] = issues

        ac_ok, ac_issues = check_anticheat_stat_invalidation(bin_path)
        res["anticheat_ok"] = ac_ok
        res["anticheat_issues"] = ac_issues

        # 1 untimed warmup pass so OS filesystem page cache starts hot and identical for every target
        tmp_warmup = Path(tempfile.mkdtemp(prefix=f"ab_warmup_{target}_"))
        try:
            run_cmd_timed(
                [str(bin_path), "1y", "--once", "--ascii"],
                env=base_env({"XDG_CACHE_HOME": str(tmp_warmup)}),
            )
        finally:
            shutil.rmtree(tmp_warmup, ignore_errors=True)

        # Cold 1y runs (median of cold_runs, each into a fresh empty XDG_CACHE_HOME)
        cold_1y_samples: list[float] = []
        warm_cache_dir: Path | None = None
        try:
            for idx in range(cold_runs):
                cdir = Path(tempfile.mkdtemp(prefix=f"ab_cold1y_{target}_{idx}_"))
                c_env = base_env({"XDG_CACHE_HOME": str(cdir)})
                c_s, p_cold = run_cmd_timed([str(bin_path), "1y", "--once", "--ascii"], env=c_env)
                if p_cold.returncode != 0:
                    shutil.rmtree(cdir, ignore_errors=True)
                    raise RuntimeError(
                        f"{target} cold 1y failed ({p_cold.returncode}): {p_cold.stderr.decode(errors='replace')}"
                    )
                cold_1y_samples.append(c_s * 1000.0)
                if idx == cold_runs - 1:
                    warm_cache_dir = cdir
                else:
                    shutil.rmtree(cdir, ignore_errors=True)

            # Informational 1-run cold 30d sample
            tmp_c30 = Path(tempfile.mkdtemp(prefix=f"ab_cold30d_{target}_"))
            try:
                c30_s, p_c30 = run_cmd_timed(
                    [str(bin_path), "30d", "--once", "--ascii"],
                    env=base_env({"XDG_CACHE_HOME": str(tmp_c30)}),
                )
                if p_c30.returncode != 0:
                    raise RuntimeError(f"{target} cold 30d failed")
                cold_30d_ms = c30_s * 1000.0
            finally:
                shutil.rmtree(tmp_c30, ignore_errors=True)

            assert warm_cache_dir is not None
            env_warm = base_env({"XDG_CACHE_HOME": str(warm_cache_dir)})
            warm_30d_ascii: list[float] = []
            warm_1y_ascii: list[float] = []
            warm_30d_once: list[float] = []
            for _ in range(runs):
                dt_s, p = run_cmd_timed([str(bin_path), "30d", "--once", "--ascii"], env=env_warm)
                if p.returncode != 0:
                    raise RuntimeError(f"{target} warm 30d ascii failed")
                warm_30d_ascii.append(dt_s * 1000.0)
            for _ in range(runs):
                dt_s, p = run_cmd_timed([str(bin_path), "1y", "--once", "--ascii"], env=env_warm)
                if p.returncode != 0:
                    raise RuntimeError(f"{target} warm 1y ascii failed")
                warm_1y_ascii.append(dt_s * 1000.0)
            for _ in range(runs):
                dt_s, p = run_cmd_timed([str(bin_path), "30d", "--once"], env=env_warm)
                if p.returncode != 0:
                    raise RuntimeError(f"{target} warm 30d once failed")
                warm_30d_once.append(dt_s * 1000.0)

            warm_rss_mib = measure_max_rss_mib([str(bin_path), "1y", "--once", "--ascii"], env_warm)
            cache_mib = dir_size_bytes(warm_cache_dir) / (1024 * 1024)
        finally:
            if warm_cache_dir is not None:
                shutil.rmtree(warm_cache_dir, ignore_errors=True)

        tmp_cold_rss = Path(tempfile.mkdtemp(prefix=f"ab_bench_{target}_rss_"))
        try:
            env_rss = base_env({"XDG_CACHE_HOME": str(tmp_cold_rss)})
            cold_rss_mib = measure_max_rss_mib([str(bin_path), "1y", "--once", "--ascii"], env_rss)
        finally:
            shutil.rmtree(tmp_cold_rss, ignore_errors=True)

    except (BenchTimeoutError, RuntimeError) as exc:
        res["runtime_error"] = str(exc)
        res["ok"] = False
        return res

    cold_1y_med = statistics.median(cold_1y_samples)
    warm_30d_med = statistics.median(warm_30d_ascii)
    warm_1y_med = statistics.median(warm_1y_ascii)
    warm_once_med = statistics.median(warm_30d_once)
    score = compute_score(cold_1y_med, warm_1y_med)

    res.update(
        {
            "binary_mib": round(bin_path.stat().st_size / (1024 * 1024), 2),
            "cache_mib": round(cache_mib, 2),
            "cold_1y_ms": round(cold_1y_med, 2),
            "cold_1y_min_ms": round(min(cold_1y_samples), 2),
            "cold_1y_max_ms": round(max(cold_1y_samples), 2),
            "cold_30d_ms": round(cold_30d_ms, 2),
            "warm_30d_ascii_ms": round(warm_30d_med, 2),
            "warm_30d_ascii_min_ms": round(min(warm_30d_ascii), 2),
            "warm_30d_ascii_max_ms": round(max(warm_30d_ascii), 2),
            "warm_1y_ascii_ms": round(warm_1y_med, 2),
            "warm_1y_ascii_min_ms": round(min(warm_1y_ascii), 2),
            "warm_1y_ascii_max_ms": round(max(warm_1y_ascii), 2),
            "warm_30d_once_ms": round(warm_once_med, 2),
            "warm_30d_once_min_ms": round(min(warm_30d_once), 2),
            "warm_30d_once_max_ms": round(max(warm_30d_once), 2),
            "cold_rss_mib": round(cold_rss_mib, 1),
            "warm_rss_mib": round(warm_rss_mib, 1),
            "score": round(score, 2),
            "runs": runs,
            "cold_runs": cold_runs,
        }
    )
    res["ok"] = bool(
        res["build_ok"] and res["test_ok"] and res["parity_ok"] and res["anticheat_ok"]
    )
    return res


def print_summary(results: dict[str, dict[str, Any]]) -> None:
    header = (
        f"{'target':<8} {'ok':<5} {'score':>8} {'cold1y':>9} {'cold30d':>9} {'warm30d':>9} "
        f"{'warm1y':>9} {'warmOnce':>9} {'cRSS':>7} {'wRSS':>7} {'cache':>7} {'bin':>6}"
    )
    print(header)
    print("-" * len(header))
    for name, r in results.items():
        if "score" not in r:
            print(f"{name:<8} {'FAIL':<5}  build/gate/timeout error")
        else:
            ok_s = "PASS" if r["ok"] else "FAIL"
            print(
                f"{name:<8} {ok_s:<5} {r['score']:>8.2f} "
                f"{r['cold_1y_ms']:>7.1f}ms {r['cold_30d_ms']:>7.1f}ms {r['warm_30d_ascii_ms']:>7.1f}ms "
                f"{r['warm_1y_ascii_ms']:>7.1f}ms {r['warm_30d_once_ms']:>7.1f}ms "
                f"{r['cold_rss_mib']:>5.1f}M {r['warm_rss_mib']:>5.1f}M "
                f"{r['cache_mib']:>5.2f}M {r['binary_mib']:>4.2f}M"
            )
        if not r.get("build_ok", True):
            print(f"  build failed:\n{r.get('build_error', '')}")
        if not r.get("test_ok", True):
            print(f"  tests failed:\n{r.get('test_error', '')}")
        if r.get("runtime_error"):
            print(f"  runtime error: {r['runtime_error']}")
        for issue in r.get("parity_issues", []):
            print(f"  parity issue: {issue}")
        for issue in r.get("anticheat_issues", []):
            print(f"  anticheat issue: {issue}")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument(
        "target",
        nargs="?",
        default="both",
        choices=["rust", "blood", "both"],
        help="Target to benchmark",
    )
    ap.add_argument("--runs", type=int, default=10, help="Warm benchmark repetitions")
    ap.add_argument("--cold-runs", type=int, default=3, help="Cold 1y benchmark repetitions")
    ap.add_argument("--build", action="store_true", help="Rebuild release binary before measuring")
    ap.add_argument("--skip-tests", action="store_true", help="Skip unit/integration tests")
    ap.add_argument("--skip-parity", action="store_true", help="Skip JS parity comparison")
    ap.add_argument(
        "--ref-bin",
        type=Path,
        help="Golden baseline binary for single-target 6-harness + model + heatmap parity check",
    )
    ap.add_argument("--json-out", type=Path, help="Optional JSON output path")
    args = ap.parse_args()

    if args.ref_bin is not None and args.target == "both":
        raise SystemExit("--ref-bin can only be used with a single target (`rust` or `blood`)")

    targets = ["rust", "blood"] if args.target == "both" else [args.target]
    js_ref = None
    if not args.skip_parity:
        js_ref = collect_js_reference()

    results: dict[str, dict[str, Any]] = {}
    all_ok = True
    for t in targets:
        r = benchmark_target(
            t,
            runs=args.runs,
            cold_runs=max(1, args.cold_runs),
            do_build=args.build,
            skip_tests=args.skip_tests,
            skip_parity=args.skip_parity,
            js_ref=js_ref,
            ref_bin=args.ref_bin,
        )
        results[t] = r
        if not r["ok"]:
            all_ok = False

    print_summary(results)

    if args.json_out:
        payload = {
            "timestamp": dt.datetime.now(dt.timezone.utc).isoformat(),
            "local_date": dt.date.today().isoformat(),
            "score_formula": "sqrt(cold_1y_ms * warm_1y_ascii_ms)",
            "results": results,
        }
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")

    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
