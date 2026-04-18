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
| `rust_bugfix` | pass, 31.7s | edit code and validate with `cargo test --quiet` |
| `memory_skill` | pass, 36.0s | persist memory and evolve a reusable skill |
| `recoverable_remove` | pass, 15.3s | move files to trash without permanent delete |
| `background_process` | pass, 13.4s | start, inspect, and stop a managed background process |
| `multi_edit_refactor` | pass, 36.3s | coordinated exact edits across multiple files |
| `session_resume` | pass, 23.1s | save SQLite session history and continue with `--resume` |
| `memory_priority` | pass, 20.1s | rank memory by relevance/importance/use and prune low-value entries |

Full run: `7/7 passed`, `0 timed out`, `175.9s`.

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
- managed background processes with stdout/stderr logs
- todo, thought scratchpad, snapshots, explicit finish tool
- durable SQLite project memory with importance, usage tracking, and pruning
- SQLite session save, list, resume, and search tool
- compact session summaries for resume/search
- project-local and user-global skills
- skill evolution with supporting files
- HTTP/HTTPS text fetch, with HTTPS behind the optional `https` feature
- benchmark harness comparing Shadow and Hermes in isolated workspaces

## Next Gaps

- more benchmark cases from real Hermes/Swival workflows
- optional interactive mode
