#!/usr/bin/env bash
# P2.2 verification gates (headless half): the .songproj bundle, crash-proof
# saving and persistent undo, on top of every earlier gate. No UI, and power
# loss is not simulated.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> 1/8 cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> 2/8 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> 3/8 cargo clippy ... --target aarch64-apple-darwin"
cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings

echo "==> 4/8 cargo test --workspace --all-targets"
cargo test --workspace --all-targets

echo "==> 5/8 RTSAN_ENABLE=1 cargo test --workspace --all-targets"
RTSAN_ENABLE=1 cargo test --workspace --all-targets

echo "==> 6/8 cargo run --release -p daw-cli -- verify"
cargo run --release -p daw-cli -- verify

echo "==> 7/8 SIGKILL during edits, 200 times"
TONEWOOD_KILL_ITERATIONS=200 cargo test --release -p tonewood-project --test crash \
    sigkill -- --nocapture

echo "==> 8/8 time per saved edit and per checkpoint (measurement only)"
cargo test --release -p tonewood-project --test timing -- --ignored --nocapture

echo "All Phase 2.2 (headless) verification gates passed."
