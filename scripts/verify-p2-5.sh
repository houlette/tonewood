#!/usr/bin/env bash
# P2.5 verification gates (headless half): the flexible tempo map, the click
# that follows it and section cues, on top of every earlier gate. No UI, no
# live audio session, and not run on macOS.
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

echo "==> 7/7 time per map query and per block (measurement only)"
cargo test --release -p tonewood-dsp --test tempo_timing -- --ignored --nocapture

echo "All Phase 2.5 (headless) verification gates passed."
