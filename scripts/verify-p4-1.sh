#!/usr/bin/env bash
# P4.1 verification gates (first headless part): playing a saved song through
# its Band Part mix and studio room, on top of every earlier gate. No UI, no live audio
# session.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> 1/7 cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> 2/7 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> 3/7 cargo clippy ... --target aarch64-apple-darwin"
cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings

echo "==> 4/7 cargo test --workspace --all-targets"
cargo test --workspace --all-targets

echo "==> 5/7 RTSAN_ENABLE=1 cargo test --workspace --all-targets"
RTSAN_ENABLE=1 cargo test --workspace --all-targets

echo "==> 6/7 cargo run --release -p daw-cli -- verify"
cargo run --release -p daw-cli -- verify

echo "==> 7/7 time per block (measurement only)"
cargo test --release -p tonewood-playback --test timing -- --ignored --nocapture

echo "All Phase 4.1 (headless playback) verification gates passed."
