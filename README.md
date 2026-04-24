# Shadow Agent

Shadow Agent is a Rust coding-agent prototype aimed at local and smaller
models. It speaks the OpenAI chat-completions tool-calling format used by LM
Studio and other local inference servers.

The implementation is intentionally conservative for RISC-V deployment:

- single Rust binary at runtime
- bundled SQLite memory/session store at `.shadow/shadow.db`
- plain HTTP client implemented on `std::net::TcpStream`
- no OpenSSL or system TLS dependency
- tool loop compatible with OpenAI-style `tools` and `tool_calls`
- core file and command tools inspired by Swival
- trajectory JSONL output inspired by Hermes Agent harnesses

## Quickstart

Create `.env` in this repository:

```sh
cp .env.example .env
# Edit .env, especially DISCORD_BOT_TOKEN and DISCORD_ALLOWED_USERS.
```

Run a task:

```sh
cargo run -- "Read this repo and summarize the build commands."
```

Useful flags:

```sh
cargo run -- --base-url http://127.0.0.1:1234/v1 --model qwen3-coder "Fix tests"
cargo run -- --config shadow.toml "Fix tests"
cargo run -- --workdir /path/to/project --max-iters 40 "Implement feature X"
cargo run -- --trajectory .shadow/trajectories/run.jsonl "Investigate bug"
cargo run -- --report run.json --commands none "Analyze the code"
cargo run -- --files all --commands git,cargo "Run validation"
cargo run -- --session-id bug-123 "Investigate the failing test"
cargo run -- --resume bug-123 "Continue and finish the fix"
cargo run -- --list-sessions
```

Repository-level agent conventions live in [AGENT.md](AGENT.md). Keep that file
updated when interaction rules, TUI behavior, or machine bootstrap assumptions
change.

## Configuration

Shadow reads `shadow.toml` or `.shadow/config.toml` by default. You can override
the path with `--config PATH` or `SHADOW_CONFIG`. Precedence is:

```text
CLI flags > environment/.env > shadow.toml > built-in defaults
```

Use [shadow.example.toml](shadow.example.toml) for local development, or
[shadow.riscv.toml](shadow.riscv.toml) for RISC-V gateway deployment. Put
machine-specific values and secrets in `.env`; `.env` is ignored by git.

```toml
[model]
provider = "lmstudio"
base_url = "http://192.168.1.9:1234/v1"
model = "qwen3.5-9b"
api_key_env = "OPENAI_API_KEY"

[agent]
workdir = "."
max_iters = 40
context_chars = 220000

[tools]
files = "some"
commands = "all"
read_guard = true

[gateway]
session_prefix = "discord"

[gateway.discord]
enabled = true
token_env = "DISCORD_BOT_TOKEN"
allowed_users = ["123456789012345678"]
allow_bots = false
require_mention = true
home_channel = ""
home_channel_name = ""
```

## Discord Gateway

Discord support is compiled behind the optional `discord` feature so the default
binary stays small. Build or run it with:

```sh
cargo run --features discord -- gateway discord \
  --config shadow.toml \
  -C /path/to/workspace
```

In Discord, DM the bot or mention it in a guild channel. Shadow stores one
SQLite session per DM user or channel, so follow-up messages continue the same
conversation. By default guild channels require an `@Shadow` mention, bot
authors are ignored, and `--allowed-users` can restrict who may run the agent.
Gateway-local commands are handled without calling the model:

```text
/help
/status
/sessions
/reset
/new
```

`/reset` and `/new` clear the current DM/channel session. While Shadow is
running, the gateway keeps Discord typing active and rejects a second task for
the same session until the first run finishes.

Core tool families currently include:

- workspace inspection: `workspace_status`, `file_status`, `list_files`, `grep`, `outline`
- file edits: `read_file`, `read_multiple_files`, `write_file`, `edit_file`, `multi_edit`, `trash_file`, `restore_file`
- terminal harness: `run_command`, `run_shell_command`, `start_process`, `process_status`, `process_output`, `wait_process_output`, `stop_process`
- agent state: `todo`, `think`, `snapshot`, `finish`
- self-improvement: `memory` (importance/use/prune), `session_search`, `list_skills`, `use_skill`, `evolve_skill`
- web/automation: `fetch_url`, `rss_digest_task`

The local development baseline is:

```sh
./target/release/shadow-agent \
  --base-url http://192.168.1.9:1234/v1 \
  --model qwen3.5-9b \
  "Read this repo"
```

## Static/RISC-V Build Notes

For a static Linux binary, prefer a musl target:

```sh
rustup target add riscv64gc-unknown-linux-musl
cargo build --release --target riscv64gc-unknown-linux-musl
```

On machines without a RISC-V musl linker/libc, use the Docker build script:

```sh
sh scripts/build-riscv64-musl.sh
file target/riscv64gc-unknown-linux-musl/release/shadow-agent
```

The script forces `crt-static`, producing a single static RISC-V ELF.
Optional Cargo features can be passed through the same script:

```sh
CARGO_FEATURES=https sh scripts/build-riscv64-musl.sh
```

For a Discord-enabled RISC-V build:

```sh
CARGO_FEATURES=discord sh scripts/build-riscv64-musl.sh
```

The current HTTP client supports `http://` endpoints, which matches local LM
Studio deployments. HTTPS endpoints are available for development builds with:

```sh
cargo run --features https -- "Reply exactly: ok"
```

## Benchmarks

The comparison harness runs Shadow and Hermes against the same LM Studio
OpenAI-compatible endpoint in isolated temporary workspaces. Python commands use
`uv`.

```sh
cargo build --release
uv run python bench/compare.py --agents shadow,hermes --cases all
```

Useful focused runs:

```sh
uv run python bench/compare.py --agents shadow --cases all --out bench/results/shadow.json
uv run python bench/compare.py --agents hermes --cases recoverable_remove --out bench/results/hermes-trash.json
uv run python bench/compare.py --agents shadow,hermes --cases rust_bugfix,memory_skill,recoverable_remove,background_process,multi_edit_refactor
```

For local LM Studio comparisons, the harness clears proxy variables and runs
Hermes through `bench/hermes_nonstream.py` because Hermes defaults to streaming
requests and the OpenAI SDK honors `HTTP_PROXY`.

Current cases cover:

- fixing a failing Rust test and verifying with `cargo test --quiet`
- persisting memory and evolving a reusable workspace skill
- resuming a saved SQLite session and continuing from prior context
- resuming a longer saved session from a compact summary and recent transcript
- searching saved SQLite sessions for a fact from another run
- moving a file into a recoverable trash area instead of permanently deleting it
- starting, inspecting, and stopping a managed background process
- capturing delayed stdout/stderr from a managed process and stopping it cleanly
- applying coordinated edits across multiple files with `multi_edit`
- reading edited files back and repairing missed stale values before finish
- ranking/pruning memory by relevance, importance, and prior use
- saving and running a daily RSS/Atom digest task from OPML into a Markdown report

Results are written as JSON with command lines, stdout/stderr tails, durations,
workspace paths, verifier details, report counters, and SQLite state counts.

## Headless TUI Tests

The local CLI/TUI has headless coverage for both a smoke path and queued
steering behavior:

```sh
cargo test tui_headless -- --nocapture
cargo test tui_steering -- --nocapture
```

These tests use the workspace-local `ht` binary at `.shadow/bin/ht` when
present, and the steering test builds with `--features https` before running.
