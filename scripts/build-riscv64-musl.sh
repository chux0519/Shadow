#!/usr/bin/env sh
set -eu

cd "$(dirname "$0")/.."

HOST_CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
mkdir -p "$HOST_CARGO_HOME/registry" "$HOST_CARGO_HOME/git"
FEATURES="${CARGO_FEATURES:-}"

docker run --rm \
  -v "$PWD:/home/rust/src" \
  -v "$HOST_CARGO_HOME/registry:/root/.cargo/registry" \
  -v "$HOST_CARGO_HOME/git:/root/.cargo/git" \
  -e "CARGO_NET_OFFLINE=${CARGO_NET_OFFLINE:-false}" \
  -e "CARGO_FEATURES=$FEATURES" \
  -e RUSTFLAGS='-C target-feature=+crt-static' \
  -e "HOST_UID=$(id -u)" \
  -e "HOST_GID=$(id -g)" \
  messense/rust-musl-cross:riscv64gc-musl \
  sh -lc 'if [ -n "$CARGO_FEATURES" ]; then cargo build --release --locked --features "$CARGO_FEATURES"; else cargo build --release --locked; fi && chown -R "$HOST_UID:$HOST_GID" target/riscv64gc-unknown-linux-musl'

printf '%s\n' "built: target/riscv64gc-unknown-linux-musl/release/shadow-agent"
