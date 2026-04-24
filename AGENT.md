# AGENT

This repository expects agent behavior to stay consistent across machines.
Treat the following as durable operating rules, not local preferences.

## Product Constitution

- Keep the local CLI/TUI aligned with Codex interaction style: compact, clean, and text-first.
- Avoid decorative framing. Prefer minimal separators over full boxed panels unless a border carries real information.
- Preserve momentum for the operator. While a task is still running, a later instruction should be queueable instead of discarded.
- Steering is boundary-based, not interrupt-everything-based: when a follow-up arrives mid-run, queue it and switch after the next tool-call boundary.
- Favor stable, inspectable behavior over clever UI effects. Logs and transcript text are part of the product surface.

## TUI Design Rules

- Default layout should be sparse: a small status area, plain transcript, and a light input separator.
- User-facing copy should stay short and operational.
- Headless behavior matters as much as visual behavior. If a change cannot be validated in headless mode, it is not complete.
- Do not rely on transient viewport position for correctness. Tests should wait on durable transcript text.

## Steering Rules

- Enter during an active run queues the next instruction.
- The active run may finish the current tool call, then should stop at the next safe boundary and hand off to the queued task.
- Transcript must make this visible with explicit queueing and handoff messages.
- Do not require the user to retype a follow-up because the agent was busy.

## Test Rules

- `cargo test` should cover the headless TUI smoke path and the steering queue path.
- Workspace-local tooling is acceptable for tests. Prefer `.shadow/bin/` for persisted, untracked helper binaries.
- Headless TUI tests use `ht`. If it is unavailable, tests may skip with exit code `77` rather than fail spuriously.
- Keep smoke tests focused on durable behavior:
  - startup/help/tool toggle/session list
  - queueing a follow-up during an active run
  - switching to the queued task after a tool boundary

## Environment Rules

- Machine-local values belong in `.env`, not tracked source files.
- The current local HTTP proxy baseline is `http://127.0.0.1:7890`.
- For local headless TUI validation, prefer the workspace binary at `.shadow/bin/ht`.
- For model-backed CLI paths that need HTTPS, build with `--features https`.

## Change Discipline

- When adjusting TUI behavior, update both the scripts under `scripts/` and the cargo-driven integration coverage under `tests/`.
- When changing interaction semantics, update this file in the same change if the rule is meant to persist across future machines.
- Do not commit workspace-local helper binaries, generated reports, logs, or machine-specific config.
