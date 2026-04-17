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
| `rust_bugfix` | pass | edit code and validate with `cargo test --quiet` |
| `memory_skill` | pass | persist memory and evolve a reusable skill |
| `recoverable_remove` | pass | move files to trash without permanent delete |
| `background_process` | pass | start, inspect, and stop a managed background process |

RISC-V static release target:

```sh
CARGO_NET_OFFLINE=true sh scripts/build-riscv64-musl.sh
file target/riscv64gc-unknown-linux-musl/release/shadow-agent
```

Expected artifact shape:

```text
ELF 64-bit LSB executable, UCB RISC-V, statically linked, stripped
```

## Hermes-Aligned Capabilities

- OpenAI-compatible chat completions and tool calls
- compacting agent loop for smaller context windows
- report and trajectory output
- workspace status, grep, outline, file reads, multi-file reads
- exact file edits, full writes, safe trash, restore from trash
- command execution with timeout
- managed background processes with stdout/stderr logs
- todo, thought scratchpad, snapshots, explicit finish tool
- durable project memory
- project-local and user-global skills
- skill evolution with supporting files
- HTTP/HTTPS text fetch, with HTTPS behind the optional `https` feature
- benchmark harness comparing Shadow and Hermes in isolated workspaces

## Next Gaps

- richer session resume/search
- better patch-style multi-edit tool
- stronger memory ranking and optional pruning
- more benchmark cases from real Hermes/Swival workflows
- optional interactive mode
