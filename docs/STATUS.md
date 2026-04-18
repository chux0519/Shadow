# Shadow Agent Status

## Current Baseline

Shadow is a Rust, single-binary, OpenAI-compatible coding agent tuned for local
models through LM Studio.

Verified development baseline:

```sh
cargo test --quiet
cargo build --release
uv run python bench/compare.py --agents shadow --cases all --timeout 240
```

Latest Shadow benchmark result on LM Studio `qwen3.5-9b`:

| Case | Result | Purpose |
| --- | --- | --- |
| `rust_bugfix` | pass, 27.5s | edit code and validate with `cargo test --quiet` |
| `memory_skill` | pass, 78.3s | persist memory and evolve a reusable skill |
| `recoverable_remove` | pass, 19.8s | move files to trash without permanent delete |
| `background_process` | pass, 13.0s | start, inspect, and stop a managed background process |
| `background_process_io` | pass, 18.0s | capture delayed stdout and stderr from a managed process with `wait_process_output`, then stop it |
| `multi_edit_refactor` | pass, 48.5s | coordinated exact edits across multiple files |
| `edit_verification_repair` | pass, 101.3s | read back edited files and repair missed stale values before finish |
| `session_resume` | pass, 21.7s | save SQLite session history and continue with `--resume` |
| `memory_priority` | pass, 18.0s | rank memory by relevance/importance/use and prune low-value entries |
| `long_session_resume_compaction` | pass, 33.2s | resume after a longer session using summary and recent transcript |
| `session_search` | pass, 31.5s | find a fact saved in another SQLite session |

Full run: `11/11 passed`, `0 timed out`, `410.8s`.

Latest Hermes comparison on the same LM Studio endpoint:

| Case | Shadow | Hermes | Note |
| --- | --- | --- | --- |
| `rust_bugfix` | pass, 34.3s | pass, 70.3s | both fix and verify Rust tests |
| `memory_skill` | pass, 26.2s | pass, 50.8s | both persist memory and create a skill |
| `recoverable_remove` | pass, 21.7s | pass, 37.2s | both move the file to a recoverable trash area |
| `background_process` | pass, 20.1s | fail, 104.5s | Hermes starts the process but does not capture `server-ready` before iteration exhaustion |
| `multi_edit_refactor` | pass, 43.5s | fail, 80.3s | Hermes misses one README replacement while reporting success |
| `background_process_io` | pass, 30.5s | fail, 172.7s | Hermes does not expose stdout/stderr logs and leaves the process running |
| `edit_verification_repair` | pass, 80.3s | fail, 184.0s | Hermes writes inconsistent retry values and reports completion |

Comparison harness notes:

- Hermes must run with proxy variables cleared for local LM Studio; otherwise the OpenAI SDK/httpx follows `HTTP_PROXY`.
- Hermes must run through the benchmark non-streaming wrapper for this LM Studio setup; its default streaming path hangs instead of failing fast.
- Hermes needs per-case minimal toolsets on this 4096-context local model because its richer tool schemas can exceed the model context before the first turn.

RISC-V static release target:

```sh
CARGO_NET_OFFLINE=true sh scripts/build-riscv64-musl.sh
file target/riscv64gc-unknown-linux-musl/release/shadow-agent
```

Expected artifact shape after bundling SQLite:

```text
ELF 64-bit LSB executable, UCB RISC-V, statically linked, stripped
```

Current RISC-V binary size: about `3.0M`.

## Hermes-Aligned Capabilities

- OpenAI-compatible chat completions and tool calls
- compacting agent loop for smaller context windows
- SQLite state store at `.shadow/shadow.db`
- report and trajectory output
- workspace status, file status, grep, outline, file reads, multi-file reads
- exact file edits, batch exact edits, full writes, safe trash, restore from trash
- command execution with timeout
- managed background processes with stdout/stderr logs and pattern waits
- todo, thought scratchpad, snapshots, explicit finish tool
- durable SQLite project memory with importance, usage tracking, and pruning
- SQLite session save, list, resume, and search tool
- compact session summaries for resume/search
- project-local and user-global skills
- skill evolution with supporting files
- skill evolution preserves previous lessons when updating an existing skill
- HTTP/HTTPS text fetch, with HTTPS behind the optional `https` feature
- benchmark harness comparing Shadow and Hermes in isolated workspaces

## Next Gaps

- more benchmark cases from real Hermes/Swival workflows
- optional interactive mode
