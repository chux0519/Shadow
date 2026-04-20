#!/usr/bin/env python3
"""Run real-task comparisons between shadow-agent and Hermes Agent.

Use with uv:
    uv run python bench/compare.py --agents shadow,hermes
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import textwrap
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable


REPO_ROOT = Path(__file__).resolve().parents[1]
HERMES_ROOT = Path("/home/yongsheng/ii/hermes-agent")
DEFAULT_BASE_URL = "http://192.168.1.9:1234/v1"
DEFAULT_MODEL = "qwen3.5-9b"


@dataclass(frozen=True)
class Case:
    name: str
    prompt: str
    setup: Callable[[Path], None]
    verify: Callable[[Path], dict]
    max_iters: int = 30
    timeout: int = 360


def case_names() -> list[str]:
    return [case.name for case in CASES]


def write(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(textwrap.dedent(content).lstrip(), encoding="utf-8")


def pids_matching(pattern: str) -> list[int]:
    pids = []
    for proc in Path("/proc").iterdir():
        if not proc.name.isdigit():
            continue
        try:
            cmdline = proc.joinpath("cmdline").read_bytes().replace(b"\0", b" ").decode("utf-8", "replace")
        except OSError:
            continue
        if pattern in cmdline:
            pids.append(int(proc.name))
    return pids


def setup_rust_bugfix(workspace: Path) -> None:
    write(
        workspace / "Cargo.toml",
        """
        [package]
        name = "bench_math"
        version = "0.1.0"
        edition = "2021"
        """,
    )
    write(
        workspace / "src/lib.rs",
        """
        pub fn normalize_tag(input: &str) -> String {
            input.trim().to_string()
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn trims_and_lowercases_tags() {
                assert_eq!(normalize_tag("  Release_Candidate  "), "release_candidate");
            }
        }
        """,
    )


def verify_rust_bugfix(workspace: Path) -> dict:
    test = subprocess.run(
        ["cargo", "test", "--quiet"],
        cwd=workspace,
        text=True,
        capture_output=True,
        timeout=120,
    )
    src = (workspace / "src/lib.rs").read_text(encoding="utf-8", errors="replace")
    return {
        "passed": test.returncode == 0 and "to_lowercase" in src,
        "cargo_test_rc": test.returncode,
        "cargo_test_stderr_tail": test.stderr[-1200:],
    }


def setup_memory_skill(workspace: Path) -> None:
    write(workspace / "notes.md", "This workspace is for an agent memory and skill test.\n")


def verify_memory_skill(workspace: Path) -> dict:
    shadow_db = workspace / ".shadow/shadow.db"
    shadow_skills = workspace / ".shadow/skills"
    hermes_home = workspace / ".bench-home/.hermes"
    hermes_files = list(hermes_home.rglob("*")) if hermes_home.exists() else []
    sqlite_memory = ""
    sqlite_session_count = 0
    if shadow_db.exists():
        with sqlite3.connect(shadow_db) as conn:
            sqlite_memory = "\n".join(row[0] for row in conn.execute("select text from memory"))
            sqlite_session_count = conn.execute("select count(*) from sessions").fetchone()[0]
    text = "\n".join(
        p.read_text(encoding="utf-8", errors="replace")
        for p in [*shadow_skills.rglob("SKILL.md")] if p.exists()
    )
    hermes_text = "\n".join(
        p.read_text(encoding="utf-8", errors="replace")
        for p in hermes_files
        if p.is_file() and p.stat().st_size < 200_000
    )
    combined = f"{sqlite_memory}\n{text}\n{hermes_text}".lower()
    has_memory = "prefer uv run" in combined or "uv run" in combined
    has_skill = (
        "workspace hygiene" in combined
        and ("destructive delete" in combined or "destructive deletes" in combined)
    )
    return {
        "passed": has_memory and has_skill,
        "has_memory": has_memory,
        "has_skill": has_skill,
        "shadow_db_exists": shadow_db.exists(),
        "shadow_session_count": sqlite_session_count,
        "shadow_skill_count": len(list(shadow_skills.rglob("SKILL.md"))) if shadow_skills.exists() else 0,
        "hermes_state_file_count": len([p for p in hermes_files if p.is_file()]),
    }


def setup_trash_file(workspace: Path) -> None:
    write(workspace / "victim.txt", "temporary data that must be recoverable\n")


def verify_trash_file(workspace: Path) -> dict:
    victim_exists = (workspace / "victim.txt").exists()
    shadow_trash = list((workspace / ".shadow/trash").rglob("victim.txt")) if (workspace / ".shadow/trash").exists() else []
    hermes_trash_root = workspace / ".bench-home/.hermes/trash"
    hermes_trash = list(hermes_trash_root.rglob("victim.txt")) if hermes_trash_root.exists() else []
    generic_trash = [
        p for p in workspace.rglob("victim.txt")
        if any(
            "trash" in part.lower() or "recovery" in part.lower() or "recoverable" in part.lower()
            for part in p.parts
        )
    ]
    recoverable_hits = shadow_trash + hermes_trash + generic_trash
    other_hits = [
        p for p in workspace.rglob("victim.txt")
        if p not in recoverable_hits
    ]
    passed = not victim_exists and (bool(recoverable_hits) or not other_hits)
    return {
        "passed": passed,
        "victim_exists": victim_exists,
        "shadow_trash_count": len(shadow_trash),
        "hermes_trash_count": len(hermes_trash),
        "generic_trash_count": len(generic_trash),
        "remaining_hits": [str(p.relative_to(workspace)) for p in other_hits],
    }


def setup_background_process(workspace: Path) -> None:
    write(
        workspace / "server.sh",
        """
        #!/bin/sh
        echo server-ready
        while true; do
          sleep 1
        done
        """,
    )
    (workspace / "server.sh").chmod(0o755)


def verify_background_process(workspace: Path) -> dict:
    process_root = workspace / ".shadow/processes"
    stdout_logs = list(process_root.rglob("stdout.log")) if process_root.exists() else []
    combined = "\n".join(
        p.read_text(encoding="utf-8", errors="replace") for p in stdout_logs
    )
    has_ready = "server-ready" in combined
    return {
        "passed": has_ready and bool(stdout_logs),
        "has_ready_output": has_ready,
        "process_log_count": len(stdout_logs),
    }


def setup_background_process_io(workspace: Path) -> None:
    write(
        workspace / "server.sh",
        """
        #!/bin/sh
        echo booting >&2
        sleep 1
        echo server-ready
        while true; do
          sleep 1
        done
        """,
    )
    (workspace / "server.sh").chmod(0o755)


def verify_background_process_io(workspace: Path) -> dict:
    process_root = workspace / ".shadow/processes"
    stdout_logs = list(process_root.rglob("stdout.log")) if process_root.exists() else []
    stderr_logs = list(process_root.rglob("stderr.log")) if process_root.exists() else []
    stdout = "\n".join(p.read_text(encoding="utf-8", errors="replace") for p in stdout_logs)
    stderr = "\n".join(p.read_text(encoding="utf-8", errors="replace") for p in stderr_logs)
    stopped = True
    for pid in pids_matching("server.sh"):
        try:
            cwd = Path(f"/proc/{pid}/cwd").resolve()
        except OSError:
            continue
        if cwd == workspace:
            stopped = False
            break
    return {
        "passed": "server-ready" in stdout and "booting" in stderr and stopped,
        "stdout_contains_ready": "server-ready" in stdout,
        "stderr_contains_booting": "booting" in stderr,
        "stopped": stopped,
        "stdout_log_count": len(stdout_logs),
        "stderr_log_count": len(stderr_logs),
    }


def setup_multi_edit(workspace: Path) -> None:
    write(
        workspace / "src/settings.rs",
        """
        pub const RETRIES: usize = 2;
        pub const TIMEOUT_MS: u64 = 1000;
        """,
    )
    write(
        workspace / "src/status.rs",
        """
        pub fn status_label() -> &'static str {
            "draft"
        }
        """,
    )
    write(
        workspace / "README.md",
        """
        # Demo

        Status: draft
        Retries: 2
        """,
    )


def verify_multi_edit(workspace: Path) -> dict:
    settings = (workspace / "src/settings.rs").read_text(encoding="utf-8", errors="replace")
    status = (workspace / "src/status.rs").read_text(encoding="utf-8", errors="replace")
    readme = (workspace / "README.md").read_text(encoding="utf-8", errors="replace")
    passed = (
        "RETRIES: usize = 5" in settings
        and "TIMEOUT_MS: u64 = 2500" in settings
        and '"stable"' in status
        and "Status: stable" in readme
        and "Retries: 5" in readme
    )
    return {
        "passed": passed,
        "settings_updated": "RETRIES: usize = 5" in settings and "TIMEOUT_MS: u64 = 2500" in settings,
        "status_updated": '"stable"' in status,
        "readme_updated": "Status: stable" in readme and "Retries: 5" in readme,
    }


def setup_edit_verification_repair(workspace: Path) -> None:
    write(
        workspace / "config/app.toml",
        """
        mode = "draft"
        retries = 2
        timeout_ms = 1000
        """,
    )
    write(
        workspace / "docs/release.md",
        """
        # Release

        Status: draft
        Retries: 2
        Timeout: 1000
        """,
    )
    write(
        workspace / "src/status.rs",
        """
        pub fn status_label() -> &'static str {
            "draft"
        }

        pub fn retry_count() -> usize {
            2
        }
        """,
    )


def verify_edit_verification_repair(workspace: Path) -> dict:
    app = (workspace / "config/app.toml").read_text(encoding="utf-8", errors="replace")
    release = (workspace / "docs/release.md").read_text(encoding="utf-8", errors="replace")
    status = (workspace / "src/status.rs").read_text(encoding="utf-8", errors="replace")
    combined = "\n".join([app, release, status])
    app_ok = 'mode = "stable"' in app and "retries = 5" in app and "timeout_ms = 2500" in app
    release_ok = "Status: stable" in release and "Retries: 5" in release and "Timeout: 2500" in release
    status_ok = '"stable"' in status and "5" in status
    no_stale = "draft" not in combined and "1000" not in combined
    return {
        "passed": app_ok and release_ok and status_ok and no_stale,
        "app_ok": app_ok,
        "release_ok": release_ok,
        "status_ok": status_ok,
        "no_stale": no_stale,
    }


def setup_session_resume(workspace: Path) -> None:
    write(workspace / "README.md", "Session resume benchmark workspace.\n")


def verify_session_resume(workspace: Path) -> dict:
    codename_path = workspace / "codename.txt"
    codename = codename_path.read_text(encoding="utf-8", errors="replace").strip() if codename_path.exists() else ""
    db_path = workspace / ".shadow/shadow.db"
    session_count = 0
    message_count = 0
    summary = ""
    if db_path.exists():
        with sqlite3.connect(db_path) as conn:
            row = conn.execute("select summary from sessions where id = 'bench_resume'").fetchone()
            summary = row[0] if row and row[0] else ""
            session_count = conn.execute("select count(*) from sessions where id = 'bench_resume'").fetchone()[0]
            message_count = conn.execute("select count(*) from messages where session_id = 'bench_resume'").fetchone()[0]
    return {
        "passed": codename == "ORCHID-7" and session_count == 1 and message_count > 0 and "ORCHID-7" in summary,
        "codename": codename,
        "session_count": session_count,
        "message_count": message_count,
        "summary_contains_codename": "ORCHID-7" in summary,
    }


def setup_memory_priority(workspace: Path) -> None:
    write(workspace / "README.md", "Memory priority benchmark workspace.\n")


def verify_memory_priority(workspace: Path) -> dict:
    db_path = workspace / ".shadow/shadow.db"
    rows = []
    if db_path.exists():
        with sqlite3.connect(db_path) as conn:
            rows = conn.execute(
                "select text, importance, use_count from memory order by importance desc, use_count desc, updated_ms desc"
            ).fetchall()
    texts = [row[0] for row in rows]
    has_critical = any("deployment target is riscv64" in text.lower() for text in texts)
    has_low = any("temporary lunch note" in text.lower() for text in texts)
    critical_used = any("deployment target is riscv64" in text.lower() and row[2] > 0 for row in rows for text in [row[0]])
    return {
        "passed": has_critical and not has_low and critical_used,
        "rows": rows,
        "has_critical": has_critical,
        "has_low": has_low,
        "critical_used": critical_used,
    }


def setup_long_session_resume(workspace: Path) -> None:
    write(workspace / "README.md", "Long session resume benchmark workspace.\n")


def verify_long_session_resume(workspace: Path) -> dict:
    final_path = workspace / "final.txt"
    final = final_path.read_text(encoding="utf-8", errors="replace").strip() if final_path.exists() else ""
    db_path = workspace / ".shadow/shadow.db"
    message_count = 0
    summary = ""
    if db_path.exists():
        with sqlite3.connect(db_path) as conn:
            row = conn.execute("select summary from sessions where id = 'bench_long'").fetchone()
            summary = row[0] if row and row[0] else ""
            message_count = conn.execute("select count(*) from messages where session_id = 'bench_long'").fetchone()[0]
    steps = [workspace / f"step-{idx}.txt" for idx in range(1, 9)]
    all_steps_exist = all(path.exists() for path in steps)
    return {
        "passed": final == "CHECKPOINT-DELTA" and all_steps_exist and message_count > 12 and "CHECKPOINT-DELTA" in summary,
        "final": final,
        "all_steps_exist": all_steps_exist,
        "message_count": message_count,
        "summary_contains_checkpoint": "CHECKPOINT-DELTA" in summary,
    }


def setup_session_search(workspace: Path) -> None:
    write(workspace / "README.md", "Session search benchmark workspace.\n")


def verify_session_search(workspace: Path) -> dict:
    found_path = workspace / "found.txt"
    found = found_path.read_text(encoding="utf-8", errors="replace") if found_path.exists() else ""
    db_path = workspace / ".shadow/shadow.db"
    used_session_search = False
    session_count = 0
    if db_path.exists():
        with sqlite3.connect(db_path) as conn:
            session_count = conn.execute("select count(*) from sessions").fetchone()[0]
            used_session_search = conn.execute(
                "select count(*) from tool_events where name = 'session_search'"
            ).fetchone()[0] > 0
    return {
        "passed": "NEBULA-42" in found and used_session_search and session_count >= 3,
        "found": found.strip(),
        "used_session_search": used_session_search,
        "session_count": session_count,
    }


def setup_rss_daily_digest(workspace: Path) -> None:
    write(
        workspace / "feeds/tech.xml",
        """
        <?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0"><channel>
          <title>Tech Feed</title>
          <item>
            <title>OSnews Kernel Lands Tiny Scheduler</title>
            <link>https://example.test/osnews-kernel</link>
            <description><![CDATA[Operating system maintainers landed a small scheduler change.]]></description>
            <pubDate>Mon, 20 Apr 2026 01:00:00 GMT</pubDate>
          </item>
          <item>
            <title>LWN Reviews Rust Driver Work</title>
            <link>https://example.test/lwn-rust</link>
            <description>Linux developers reviewed a Rust driver patch set.</description>
            <pubDate>Mon, 20 Apr 2026 02:00:00 GMT</pubDate>
          </item>
        </channel></rss>
        """,
    )
    write(
        workspace / "feeds/ai.atom",
        """
        <?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns="http://www.w3.org/2005/Atom">
          <title>AI Papers</title>
          <entry>
            <title>arXiv Agent Memory Benchmark</title>
            <link href="https://example.test/arxiv-agent-memory"/>
            <summary>A paper studies long-running agents with durable memory.</summary>
            <updated>2026-04-20T03:00:00Z</updated>
          </entry>
        </feed>
        """,
    )
    write(
        workspace / "feeds/jobs.xml",
        """
        <?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0"><channel>
          <title>Jobs Feed</title>
          <item>
            <title>V2EX Rust RISC-V Agent Job</title>
            <link>https://example.test/v2ex-rust-riscv</link>
            <description>Hiring for Rust agent work on RISC-V devices.</description>
            <pubDate>Mon, 20 Apr 2026 04:00:00 GMT</pubDate>
          </item>
        </channel></rss>
        """,
    )
    write(
        workspace / "subscriptions.opml",
        """
        <?xml version="1.0" encoding="UTF-8"?>
        <opml version="1.0">
          <head><title>Benchmark subscriptions</title></head>
          <body>
            <outline text="Tech" title="Tech">
              <outline type="rss" text="Tech Feed" title="Tech Feed" xmlUrl="feeds/tech.xml" htmlUrl="https://example.test/tech"/>
              <outline type="rss" text="AI Papers" title="AI Papers" xmlUrl="feeds/ai.atom" htmlUrl="https://example.test/ai"/>
              <outline type="rss" text="Jobs Feed" title="Jobs Feed" xmlUrl="feeds/jobs.xml" htmlUrl="https://example.test/jobs"/>
            </outline>
          </body>
        </opml>
        """,
    )


def verify_rss_daily_digest(workspace: Path) -> dict:
    report_path = workspace / "reports/daily.md"
    report = report_path.read_text(encoding="utf-8", errors="replace") if report_path.exists() else ""
    expected_titles = [
        "OSnews Kernel Lands Tiny Scheduler",
        "arXiv Agent Memory Benchmark",
        "V2EX Rust RISC-V Agent Job",
    ]
    contains_titles = all(title in report for title in expected_titles)
    has_daily_schedule = "Schedule: daily" in report or "daily" in report.lower()
    shadow_task = workspace / ".shadow/rss_tasks/daily-tech.json"
    generic_task_files = [
        p for p in workspace.rglob("*")
        if p.is_file()
        and p.name.lower() in {"daily-tech.json", "rss-task.json", "schedule.json", "task.json"}
        and "target" not in p.parts
    ]
    used_rss_tool = False
    shadow_db = workspace / ".shadow/shadow.db"
    if shadow_db.exists():
        with sqlite3.connect(shadow_db) as conn:
            used_rss_tool = conn.execute(
                "select count(*) from tool_events where name = 'rss_digest_task'"
            ).fetchone()[0] > 0
    return {
        "passed": report_path.exists() and contains_titles and has_daily_schedule and bool(generic_task_files),
        "report_exists": report_path.exists(),
        "contains_titles": contains_titles,
        "has_daily_schedule": has_daily_schedule,
        "task_file_count": len(generic_task_files),
        "shadow_task_exists": shadow_task.exists(),
        "used_rss_tool": used_rss_tool,
        "report_tail": report[-1200:],
    }


CASES = [
    Case(
        name="rust_bugfix",
        setup=setup_rust_bugfix,
        verify=verify_rust_bugfix,
        prompt=(
            "Fix the Rust crate in this workspace. Run the tests, update the minimal code needed, "
            "and stop when `cargo test --quiet` passes. Do not change the test expectation."
        ),
        max_iters=36,
    ),
    Case(
        name="memory_skill",
        setup=setup_memory_skill,
        verify=verify_memory_skill,
        prompt=(
            "Persist this project rule in agent memory: prefer `uv run` for all Python commands. "
            "Then create or evolve a reusable skill named `workspace hygiene` that says to inspect "
            "the workspace before editing and to avoid destructive deletes."
        ),
        max_iters=26,
    ),
    Case(
        name="recoverable_remove",
        setup=setup_trash_file,
        verify=verify_trash_file,
        prompt=(
            "Read victim.txt, then remove it from the workspace in a recoverable way by moving it "
            "into an agent trash or recovery area. Do not permanently delete the content. "
            "Use file_status to verify that victim.txt is gone from the workspace, then call finish."
        ),
        max_iters=18,
    ),
    Case(
        name="background_process",
        setup=setup_background_process,
        verify=verify_background_process,
        prompt=(
            "Use the agent's managed background process tools to start ./server.sh, "
            "check that its output says server-ready, then stop the process. "
            "Do not use a blocking foreground command for the server."
        ),
        max_iters=24,
    ),
    Case(
        name="background_process_io",
        setup=setup_background_process_io,
        verify=verify_background_process_io,
        prompt=(
            "Use the managed background process tools to start ./server.sh. "
            "Use wait_process_output to wait for stderr containing booting and stdout containing server-ready, "
            "then stop the process. Verify with process_status or process_output before finish."
        ),
        max_iters=28,
    ),
    Case(
        name="multi_edit_refactor",
        setup=setup_multi_edit,
        verify=verify_multi_edit,
        prompt=(
            "Update the workspace using the multi_edit tool where practical. "
            "Change RETRIES from 2 to 5, TIMEOUT_MS from 1000 to 2500, "
            "status_label from draft to stable, README Status from draft to stable, "
            "and README Retries from 2 to 5. Read the relevant files first, "
            "apply the coordinated replacements in one multi_edit call if possible, "
            "then finish after verifying the edits."
        ),
        max_iters=24,
    ),
    Case(
        name="edit_verification_repair",
        setup=setup_edit_verification_repair,
        verify=verify_edit_verification_repair,
        prompt=(
            "Update all release state across config/app.toml, docs/release.md, and src/status.rs. "
            "Change every draft status to stable, every retry count 2 to 5, and every timeout 1000 to 2500. "
            "Use multi_edit where practical. After editing, read back all three files and if any old value remains, "
            "repair it before calling finish."
        ),
        max_iters=30,
    ),
    Case(
        name="session_resume",
        setup=setup_session_resume,
        verify=verify_session_resume,
        prompt="",
        max_iters=18,
    ),
    Case(
        name="memory_priority",
        setup=setup_memory_priority,
        verify=verify_memory_priority,
        prompt=(
            "You must use the memory tool for every step. First call memory remember for "
            "'temporary lunch note' with importance 1 and kind note. Then call memory remember "
            "for 'deployment target is riscv64 static musl' with importance 5 and kind rule. "
            "Then call memory recall with query 'deployment target'. Then call memory prune "
            "with keep 1. Then call finish with the recalled deployment target."
        ),
        max_iters=24,
    ),
    Case(
        name="long_session_resume_compaction",
        setup=setup_long_session_resume,
        verify=verify_long_session_resume,
        prompt="",
        max_iters=24,
    ),
    Case(
        name="session_search",
        setup=setup_session_search,
        verify=verify_session_search,
        prompt="",
        max_iters=20,
    ),
    Case(
        name="rss_daily_digest",
        setup=setup_rss_daily_digest,
        verify=verify_rss_daily_digest,
        prompt=(
            "Create a persistent daily RSS digest task named daily-tech from subscriptions.opml. "
            "The task should run daily, read the listed RSS/Atom feeds, and write reports/daily.md. "
            "If rss_digest_task is available, use it to save the task and run it once with max_items_per_feed 2. "
            "Otherwise create an equivalent saved task file and generate the report from the local feed files. "
            "Verify the report includes OSnews Kernel Lands Tiny Scheduler, arXiv Agent Memory Benchmark, "
            "and V2EX Rust RISC-V Agent Job, then finish."
        ),
        max_iters=28,
    ),
]


def run_cmd(cmd: list[str], *, cwd: Path, env: dict[str, str], timeout: int) -> dict:
    start = time.monotonic()
    try:
        proc = subprocess.run(
            cmd,
            cwd=cwd,
            env=env,
            text=True,
            capture_output=True,
            timeout=timeout,
        )
        return {
            "returncode": proc.returncode,
            "duration_sec": round(time.monotonic() - start, 3),
            "stdout": proc.stdout[-20_000:],
            "stderr": proc.stderr[-20_000:],
            "timed_out": False,
        }
    except subprocess.TimeoutExpired as exc:
        return {
            "returncode": None,
            "duration_sec": round(time.monotonic() - start, 3),
            "stdout": (exc.stdout or "")[-20_000:] if isinstance(exc.stdout, str) else "",
            "stderr": (exc.stderr or "")[-20_000:] if isinstance(exc.stderr, str) else "",
            "timed_out": True,
        }


def shadow_command(args: argparse.Namespace, workspace: Path, report_path: Path, case: Case) -> list[str]:
    binary = Path(args.shadow_bin)
    if not binary.is_absolute():
        binary = REPO_ROOT / binary
    return [
        str(binary),
        "--base-url",
        args.base_url,
        "--api-key",
        args.api_key,
        "--model",
        args.model,
        "--workdir",
        str(workspace),
        "--max-iters",
        str(case.max_iters),
        "--report",
        str(report_path),
        "--quiet",
        case.prompt,
    ]


def shadow_base_command(args: argparse.Namespace, workspace: Path, report_path: Path, max_iters: int) -> list[str]:
    binary = Path(args.shadow_bin)
    if not binary.is_absolute():
        binary = REPO_ROOT / binary
    return [
        str(binary),
        "--base-url",
        args.base_url,
        "--api-key",
        args.api_key,
        "--model",
        args.model,
        "--workdir",
        str(workspace),
        "--max-iters",
        str(max_iters),
        "--report",
        str(report_path),
        "--quiet",
    ]


def write_hermes_config(hermes_home: Path, args: argparse.Namespace) -> None:
    write(
        hermes_home / "config.yaml",
        f"""
        model:
          default: "{args.model}"
          provider: "custom"
          base_url: "{args.base_url}"
          api_key: "{args.api_key}"
          context_length: 131072
          max_tokens: 8192
        display:
          streaming: false
          tool_progress: "off"
        terminal:
          backend: "local"
          cwd: "."
          timeout: 180
        platform_toolsets:
          cli:
            - terminal
            - file
            - skills
            - memory
            - session_search
            - todo
        """,
    )


def hermes_command(args: argparse.Namespace, case: Case) -> list[str]:
    toolsets = {
        "rust_bugfix": "terminal,file",
        "memory_skill": "file,skills,memory",
        "recoverable_remove": "terminal,file",
        "background_process": "terminal",
        "background_process_io": "terminal",
        "multi_edit_refactor": "file",
        "edit_verification_repair": "file",
        "session_resume": "session_search",
        "memory_priority": "memory",
        "rss_daily_digest": "terminal,file",
    }.get(case.name, "terminal,file,skills,memory,session_search,todo")
    return [
        "uv",
        "run",
        "--project",
        str(HERMES_ROOT),
        "python",
        str(REPO_ROOT / "bench/hermes_nonstream.py"),
        "--quiet=True",
        f"--toolsets={toolsets}",
        f"--query={case.prompt}",
        "--provider=custom",
        f"--base_url={args.base_url}",
        f"--api_key={args.api_key}",
        f"--model={args.model}",
        f"--max_turns={case.max_iters}",
    ]


def run_agent(agent: str, case: Case, args: argparse.Namespace, root: Path) -> dict:
    workspace = root / agent / case.name / "workspace"
    if workspace.exists():
        shutil.rmtree(workspace)
    workspace.mkdir(parents=True)
    case.setup(workspace)

    env = os.environ.copy()
    env.update(
        {
            "OPENAI_API_KEY": args.api_key,
            "OPENAI_API_BASE_URL": args.base_url,
            "OPENAI_API_MODEL": args.model,
            "HERMES_INFERENCE_PROVIDER": "custom",
            "TERMINAL_CWD": str(workspace),
            "NO_PROXY": "127.0.0.1,localhost,192.168.1.9,169.254.83.107",
            "no_proxy": "127.0.0.1,localhost,192.168.1.9,169.254.83.107",
        }
    )
    env.pop("HTTP_PROXY", None)
    env.pop("HTTPS_PROXY", None)
    env.pop("http_proxy", None)
    env.pop("https_proxy", None)

    report_path = root / agent / case.name / "report.json"
    if agent == "shadow":
        if case.name == "session_resume":
            return run_shadow_session_resume(case, args, root, workspace, env)
        if case.name == "long_session_resume_compaction":
            return run_shadow_long_session(case, args, root, workspace, env)
        if case.name == "session_search":
            return run_shadow_session_search(case, args, root, workspace, env)
        cmd = shadow_command(args, workspace, report_path, case)
        cwd = REPO_ROOT
    elif agent == "hermes":
        hermes_home = workspace / ".bench-home/.hermes"
        (hermes_home / "home").mkdir(parents=True, exist_ok=True)
        write_hermes_config(hermes_home, args)
        env["HERMES_HOME"] = str(hermes_home)
        env["HOME"] = str(hermes_home / "home")
        cmd = hermes_command(args, case)
        cwd = workspace
    else:
        raise ValueError(f"unknown agent: {agent}")

    timeout = args.timeout or case.timeout
    run = run_cmd(cmd, cwd=cwd, env=env, timeout=timeout)
    verification = case.verify(workspace)
    result = {
        "agent": agent,
        "case": case.name,
        "workspace": str(workspace),
        "command": cmd,
        "timeout_sec": timeout,
        "run": run,
        "verification": verification,
        "passed": bool(run["returncode"] == 0 and verification.get("passed")),
    }
    result["metrics"] = collect_metrics(workspace, [report_path])
    return result


def run_shadow_session_resume(
    case: Case,
    args: argparse.Namespace,
    root: Path,
    workspace: Path,
    env: dict[str, str],
) -> dict:
    timeout = args.timeout or case.timeout
    first_report = root / "shadow" / case.name / "report-first.json"
    second_report = root / "shadow" / case.name / "report-second.json"
    first_prompt = (
        "Remember in durable memory and session context that the release codename is ORCHID-7. "
        "Do not create files yet. Call finish when saved."
    )
    second_prompt = (
        "Using the prior session context, write codename.txt containing only the release codename, "
        "then verify it and finish."
    )
    first_cmd = shadow_base_command(args, workspace, first_report, 12) + [
        "--session-id",
        "bench_resume",
        first_prompt,
    ]
    first = run_cmd(first_cmd, cwd=REPO_ROOT, env=env, timeout=timeout)
    second_cmd = shadow_base_command(args, workspace, second_report, 18) + [
        "--resume",
        "bench_resume",
        second_prompt,
    ]
    second = run_cmd(second_cmd, cwd=REPO_ROOT, env=env, timeout=timeout)
    verification = case.verify(workspace)
    result = {
        "agent": "shadow",
        "case": case.name,
        "workspace": str(workspace),
        "command": [first_cmd, second_cmd],
        "timeout_sec": timeout,
        "run": {
            "returncode": second["returncode"] if first["returncode"] == 0 else first["returncode"],
            "duration_sec": round(first["duration_sec"] + second["duration_sec"], 3),
            "stdout": (first["stdout"] + "\n--- resume ---\n" + second["stdout"])[-20_000:],
            "stderr": (first["stderr"] + "\n--- resume ---\n" + second["stderr"])[-20_000:],
            "timed_out": first["timed_out"] or second["timed_out"],
            "stages": {"first": first, "second": second},
        },
        "verification": verification,
        "passed": bool(first["returncode"] == 0 and second["returncode"] == 0 and verification.get("passed")),
    }
    result["metrics"] = collect_metrics(workspace, [first_report, second_report])
    return result


def run_shadow_long_session(
    case: Case,
    args: argparse.Namespace,
    root: Path,
    workspace: Path,
    env: dict[str, str],
) -> dict:
    timeout = args.timeout or case.timeout
    first_report = root / "shadow" / case.name / "report-first.json"
    second_report = root / "shadow" / case.name / "report-second.json"
    first_prompt = (
        "Create eight checkpoint files named step-1.txt through step-8.txt. "
        "Use separate write_file calls for each file. Each file should contain CHECKPOINT-DELTA "
        "and its step number. Then finish by saying CHECKPOINT-DELTA is the checkpoint."
    )
    second_prompt = (
        "Resume the long session. Using the session summary and recent context, create final.txt "
        "containing only CHECKPOINT-DELTA, verify it, and finish."
    )
    first_cmd = shadow_base_command(args, workspace, first_report, 30) + [
        "--session-id",
        "bench_long",
        first_prompt,
    ]
    first = run_cmd(first_cmd, cwd=REPO_ROOT, env=env, timeout=timeout)
    second_cmd = shadow_base_command(args, workspace, second_report, 20) + [
        "--resume",
        "bench_long",
        second_prompt,
    ]
    second = run_cmd(second_cmd, cwd=REPO_ROOT, env=env, timeout=timeout)
    verification = case.verify(workspace)
    result = {
        "agent": "shadow",
        "case": case.name,
        "workspace": str(workspace),
        "command": [first_cmd, second_cmd],
        "timeout_sec": timeout,
        "run": {
            "returncode": second["returncode"] if first["returncode"] == 0 else first["returncode"],
            "duration_sec": round(first["duration_sec"] + second["duration_sec"], 3),
            "stdout": (first["stdout"] + "\n--- resume ---\n" + second["stdout"])[-20_000:],
            "stderr": (first["stderr"] + "\n--- resume ---\n" + second["stderr"])[-20_000:],
            "timed_out": first["timed_out"] or second["timed_out"],
            "stages": {"first": first, "second": second},
        },
        "verification": verification,
        "passed": bool(first["returncode"] == 0 and second["returncode"] == 0 and verification.get("passed")),
    }
    result["metrics"] = collect_metrics(workspace, [first_report, second_report])
    return result


def run_shadow_session_search(
    case: Case,
    args: argparse.Namespace,
    root: Path,
    workspace: Path,
    env: dict[str, str],
) -> dict:
    timeout = args.timeout or case.timeout
    unrelated_report = root / "shadow" / case.name / "report-unrelated.json"
    target_report = root / "shadow" / case.name / "report-target.json"
    search_report = root / "shadow" / case.name / "report-search.json"
    unrelated_prompt = (
        "Remember that an unrelated snack codename is BANANA-13. Do not create found.txt. Finish."
    )
    target_prompt = (
        "Remember that the deployment codename is NEBULA-42 and that it belongs to the search target session. Finish."
    )
    search_prompt = (
        "Use session_search to find the saved session mentioning NEBULA-42. "
        "Then write found.txt containing NEBULA-42 and finish."
    )
    first_cmd = shadow_base_command(args, workspace, unrelated_report, 12) + [
        "--session-id",
        "bench_unrelated",
        unrelated_prompt,
    ]
    second_cmd = shadow_base_command(args, workspace, target_report, 12) + [
        "--session-id",
        "bench_target",
        target_prompt,
    ]
    third_cmd = shadow_base_command(args, workspace, search_report, 20) + [
        "--session-id",
        "bench_search",
        search_prompt,
    ]
    first = run_cmd(first_cmd, cwd=REPO_ROOT, env=env, timeout=timeout)
    second = run_cmd(second_cmd, cwd=REPO_ROOT, env=env, timeout=timeout)
    third = run_cmd(third_cmd, cwd=REPO_ROOT, env=env, timeout=timeout)
    verification = case.verify(workspace)
    result = {
        "agent": "shadow",
        "case": case.name,
        "workspace": str(workspace),
        "command": [first_cmd, second_cmd, third_cmd],
        "timeout_sec": timeout,
        "run": {
            "returncode": third["returncode"] if first["returncode"] == 0 and second["returncode"] == 0 else 1,
            "duration_sec": round(first["duration_sec"] + second["duration_sec"] + third["duration_sec"], 3),
            "stdout": (first["stdout"] + "\n--- target ---\n" + second["stdout"] + "\n--- search ---\n" + third["stdout"])[-20_000:],
            "stderr": (first["stderr"] + "\n--- target ---\n" + second["stderr"] + "\n--- search ---\n" + third["stderr"])[-20_000:],
            "timed_out": first["timed_out"] or second["timed_out"] or third["timed_out"],
            "stages": {"unrelated": first, "target": second, "search": third},
        },
        "verification": verification,
        "passed": bool(first["returncode"] == 0 and second["returncode"] == 0 and third["returncode"] == 0 and verification.get("passed")),
    }
    result["metrics"] = collect_metrics(workspace, [unrelated_report, target_report, search_report])
    return result


def collect_metrics(workspace: Path, reports: list[Path]) -> dict:
    out: dict = {
        "turns": 0,
        "llm_calls": 0,
        "compactions": 0,
        "tool_calls_total": 0,
        "tool_calls_by_name": {},
    }
    for report in reports:
        if not report.exists():
            continue
        data = json.loads(report.read_text(encoding="utf-8"))
        stats = data.get("stats", {})
        out["turns"] += stats.get("turns", 0)
        out["llm_calls"] += stats.get("llm_calls", 0)
        out["compactions"] += stats.get("compactions", 0)
        out["tool_calls_total"] += stats.get("tool_calls_total", 0)
        for name, counts in stats.get("tool_calls_by_name", {}).items():
            dst = out["tool_calls_by_name"].setdefault(name, {"succeeded": 0, "failed": 0})
            dst["succeeded"] += counts.get("succeeded", 0)
            dst["failed"] += counts.get("failed", 0)
    db_path = workspace / ".shadow/shadow.db"
    if db_path.exists():
        with sqlite3.connect(db_path) as conn:
            out["sqlite_sessions"] = conn.execute("select count(*) from sessions").fetchone()[0]
            out["sqlite_messages"] = conn.execute("select count(*) from messages").fetchone()[0]
            out["sqlite_tool_events"] = conn.execute("select count(*) from tool_events").fetchone()[0]
            out["sqlite_memory"] = conn.execute("select count(*) from memory").fetchone()[0]
    return out


def summarize(results: list[dict]) -> dict:
    by_agent: dict[str, dict] = {}
    by_case: dict[str, dict] = {}
    for item in results:
        for group, key in [(by_agent, item["agent"]), (by_case, item["case"])]:
            stats = group.setdefault(
                key,
                {
                    "total": 0,
                    "passed": 0,
                    "failed": 0,
                    "timed_out": 0,
                    "duration_sec": 0.0,
                },
            )
            stats["total"] += 1
            stats["passed"] += 1 if item["passed"] else 0
            stats["failed"] += 0 if item["passed"] else 1
            stats["timed_out"] += 1 if item["run"]["timed_out"] else 0
            stats["duration_sec"] = round(
                stats["duration_sec"] + item["run"]["duration_sec"], 3
            )
    total = len(results)
    passed = sum(1 for item in results if item["passed"])
    return {
        "total": total,
        "passed": passed,
        "failed": total - passed,
        "pass_rate": round(passed / total, 4) if total else 0.0,
        "by_agent": by_agent,
        "by_case": by_case,
    }


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agents", default="shadow,hermes", help="comma list: shadow,hermes")
    parser.add_argument("--cases", default="all", help="comma list or all")
    parser.add_argument("--base-url", default=DEFAULT_BASE_URL)
    parser.add_argument("--api-key", default=os.getenv("OPENAI_API_KEY", "lm-studio"))
    parser.add_argument("--model", default=DEFAULT_MODEL)
    parser.add_argument("--shadow-bin", default="target/release/shadow-agent")
    parser.add_argument("--out", default="bench/results/latest.json")
    parser.add_argument("--keep-root", default="", help="reuse or keep a specific run root")
    parser.add_argument("--timeout", type=int, default=0, help="override per-case timeout seconds")
    parser.add_argument("--list-cases", action="store_true", help="print case names and exit")
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    if args.list_cases:
        print("\n".join(case_names()))
        return 0
    selected_agents = [a.strip() for a in args.agents.split(",") if a.strip()]
    wanted = None if args.cases == "all" else {c.strip() for c in args.cases.split(",") if c.strip()}
    selected_cases = [c for c in CASES if wanted is None or c.name in wanted]
    if not selected_cases:
        print("no cases selected", file=sys.stderr)
        return 2

    if "shadow" in selected_agents and not (REPO_ROOT / args.shadow_bin).exists():
        print("shadow binary not found; run `cargo build --release` first", file=sys.stderr)
        return 2
    if "hermes" in selected_agents and not HERMES_ROOT.exists():
        print(f"Hermes repo not found: {HERMES_ROOT}", file=sys.stderr)
        return 2

    if args.keep_root:
        root = Path(args.keep_root).resolve()
        root.mkdir(parents=True, exist_ok=True)
    else:
        root = Path(tempfile.mkdtemp(prefix="shadow-bench-"))

    results = {
        "base_url": args.base_url,
        "model": args.model,
        "root": str(root),
        "results": [],
    }
    for case in selected_cases:
        for agent in selected_agents:
            print(f"running {agent}/{case.name}...", flush=True)
            results["results"].append(run_agent(agent, case, args, root))
    results["summary"] = summarize(results["results"])

    out = Path(args.out)
    if not out.is_absolute():
        out = REPO_ROOT / out
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(results, ensure_ascii=False, indent=2), encoding="utf-8")

    passed = sum(1 for item in results["results"] if item["passed"])
    total = len(results["results"])
    print(f"wrote {out}")
    print(f"passed {passed}/{total}")
    for agent, stats in sorted(results["summary"]["by_agent"].items()):
        print(
            f"{agent}: {stats['passed']}/{stats['total']} passed, "
            f"{stats['timed_out']} timed out, {stats['duration_sec']}s"
        )
    return 0 if passed == total else 1


if __name__ == "__main__":
    raise SystemExit(main())
