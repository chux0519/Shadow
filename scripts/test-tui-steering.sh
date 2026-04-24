#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${SHADOW_BIN:-$ROOT/target/debug/shadow-agent}"
HT_BIN="${SHADOW_HT_BIN:-$ROOT/.shadow/bin/ht}"
SESSION="${SHADOW_TUI_TEST_SESSION:-shadow-tui-steering-test-$$}"
PROXY="${SHADOW_HTTP_PROXY:-http://127.0.0.1:7890}"
SID=""

if [ -x "$HT_BIN" ]; then
  HT="$HT_BIN"
elif command -v ht >/dev/null 2>&1; then
  HT="$(command -v ht)"
else
  echo "skip: \`ht\` was not found." >&2
  exit 77
fi

if [ -f "$ROOT/Cargo.toml" ]; then
  cargo build --features https --quiet
fi

cleanup() {
  if [ -n "$SID" ]; then
    "$HT" kill "$SID" >/dev/null 2>&1 || true
    "$HT" remove "$SID" >/dev/null 2>&1 || true
  fi
  "$HT" kill "$SESSION" >/dev/null 2>&1 || true
  "$HT" remove "$SESSION" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cleanup
SID="$("$HT" run --size 120x30 --name "$SESSION" \
  env HTTP_PROXY="$PROXY" HTTPS_PROXY="$PROXY" SHADOW_HTTP_PROXY="$PROXY" \
  "$BIN" cli \
  --workdir "$ROOT" \
  --session "cli-headless-$SESSION" \
  --new \
  --max-iters 6 | sed -n 's/.*"id": "\([^"]*\)".*/\1/p' | head -n1)"

if [ -z "$SID" ]; then
  echo "failed to start headless terminal session" >&2
  exit 1
fi

"$HT" wait --timeout 10s --text "Shadow CLI" "$SID"
"$HT" send "$SID" "/self-check<CR>"
"$HT" send --wait-text "queued task #1" --timeout 10s "$SID" "然后检查 git status<CR>"
"$HT" wait --timeout 20s --text "steering applied: switching to queued task at next boundary." "$SID"
"$HT" wait --timeout 60s --text "starting queued task; remaining=0" "$SID"
"$HT" wait --timeout 60s --text 'tool run_command: running `git status --short --branch`' "$SID"

echo "headless TUI steering test passed"
