#!/usr/bin/env bash
# P1.3 verification gates: SSD streaming, BWF capture, metronome and Tap
# Tempo, on top of every P1.1 and P1.2 gate.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> 1/8 cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> 2/8 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> 3/8 cargo test --workspace --all-targets"
cargo test --workspace --all-targets

echo "==> 4/8 RTSAN_ENABLE=1 cargo test --workspace --all-targets"
RTSAN_ENABLE=1 cargo test --workspace --all-targets

echo "==> 5/8 cargo check --workspace --all-targets --target aarch64-apple-darwin"
cargo check --workspace --all-targets --target aarch64-apple-darwin

echo "==> 6/8 cargo run --release -p daw-cli -- verify"
cargo run --release -p daw-cli -- verify

echo "==> 7/8 cargo run --release -p daw-cli -- graph-bench (128 tracks, serial vs parallel)"
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 0 --buffer-size 128
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 3 --buffer-size 128

echo "==> 8/8 cargo run --release -p daw-cli -- stream-bench (128 SSD streams, real-time paced)"
cargo run --release -p daw-cli -- stream-bench --streams 128 --buffer-size 128 --duration-secs 3.0
cargo run --release -p daw-cli -- click --output "${TMPDIR:-/tmp}/tonewood_click_97bpm.wav" --bpm 97 --sample-rate 44100 --duration-secs 10

echo "All Phase 1.3 verification gates passed."
