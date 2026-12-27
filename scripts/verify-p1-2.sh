#!/usr/bin/env bash
# P1.2 verification gates: dynamic DAG, automatic PDC, 64f summing and the
# parallel scheduler, on top of every P1.1 gate.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> 1/7 cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> 2/7 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> 3/7 cargo test --workspace --all-targets"
cargo test --workspace --all-targets

echo "==> 4/7 RTSAN_ENABLE=1 cargo test --workspace --all-targets"
RTSAN_ENABLE=1 cargo test --workspace --all-targets

echo "==> 5/7 cargo check --workspace --all-targets --target aarch64-apple-darwin"
cargo check --workspace --all-targets --target aarch64-apple-darwin

echo "==> 6/7 cargo run --release -p daw-cli -- verify"
cargo run --release -p daw-cli -- verify

echo "==> 7/7 cargo run --release -p daw-cli -- graph-bench (128 tracks, serial vs parallel)"
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 0 --buffer-size 128
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 3 --buffer-size 128

echo "All Phase 1.2 verification gates passed."
