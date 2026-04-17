#!/usr/bin/env sh
set -eu

cd "$(dirname "$0")/.."

docker run --rm \
  -v "$PWD:/home/rust/src" \
  -e RUSTFLAGS='-C target-feature=+crt-static' \
  messense/rust-musl-cross:riscv64gc-musl \
  cargo build --release

printf '%s\n' "built: target/riscv64gc-unknown-linux-musl/release/shadow-agent"

