#!/usr/bin/env bash
set -euo pipefail

echo "==> 1/6 cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> 2/6 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> 3/6 cargo test --workspace --all-targets"
cargo test --workspace --all-targets

echo "==> 4/6 RTSAN_ENABLE=1 cargo test --workspace --all-targets"
RTSAN_ENABLE=1 cargo test --workspace --all-targets

echo "==> 5/6 cargo check --workspace --target aarch64-apple-darwin"
cargo check --workspace --target aarch64-apple-darwin

echo "==> 6/6 cargo run -p daw-cli -- verify"
cargo run -p daw-cli -- verify

echo "All Phase 1.1 verification gates passed."
