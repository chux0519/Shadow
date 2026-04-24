#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${SHADOW_BIN:-$ROOT/target/debug/shadow-agent}"
SESSION="${SHADOW_TUI_TEST_SESSION:-shadow-tui-test-$$}"
SID=""
HT_BIN="${SHADOW_HT_BIN:-$ROOT/.shadow/bin/ht}"

if [ -x "$HT_BIN" ]; then
  HT="$HT_BIN"
elif command -v ht >/dev/null 2>&1; then
  HT="$(command -v ht)"
else
  cat >&2 <<'MSG'
skip: `ht` was not found.

Install into this workspace (recommended):
  mkdir -p .shadow/bin
  curl -L https://github.com/montanaflynn/headless-terminal/releases/download/v0.3.0/ht-v0.3.0-linux-amd64.tar.gz | tar xz
  install -m 0755 ht .shadow/bin/ht
MSG
  exit 77
fi

if [ ! -x "$BIN" ]; then
  cargo build --features discord,https --quiet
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
SID="$("$HT" run --size 100x30 --name "$SESSION" "$BIN" cli \
  --workdir "$ROOT" \
  --session "cli-headless-$SESSION" \
  --new \
  --max-iters 2 | sed -n 's/.*"id": "\([^"]*\)".*/\1/p' | head -n1)"

if [ -z "$SID" ]; then
  echo "failed to start headless terminal session" >&2
  exit 1
fi

"$HT" wait --timeout 10s --text "Shadow CLI" "$SID"
"$HT" send --wait-text "commands:" --timeout 10s "$SID" "/help<CR>"
"$HT" view --format plain "$SID" | grep -q "Ctrl+J newline"

"$HT" send --wait-text "tool details:" --timeout 10s "$SID" "/tools<CR>"
"$HT" send --wait-text "recent sessions:" --timeout 10s "$SID" "/runs<CR>"
"$HT" send --wait-text "transcript cleared." --timeout 10s "$SID" "/clear<CR>"
"$HT" send --wait-exit "$SID" "/exit<CR>"

echo "headless TUI smoke test passed"
