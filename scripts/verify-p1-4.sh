#!/usr/bin/env bash
# P1.4 verification gates: monitor safety latch, headphone cue and limiter, I/O
# aliases, MIDI and the hardware session, on top of every earlier gate. Nothing
# here touches a real interface or MIDI device (docs/HARDWARE_TEST_P1_4.md);
# off macOS the CoreAudio and CoreMIDI code is only type-checked and linted.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> 1/9 cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> 2/9 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> 3/9 cargo test --workspace --all-targets"
cargo test --workspace --all-targets

echo "==> 4/9 RTSAN_ENABLE=1 cargo test --workspace --all-targets"
RTSAN_ENABLE=1 cargo test --workspace --all-targets

echo "==> 5/9 cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings"
cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings

echo "==> 6/9 cargo run --release -p daw-cli -- verify"
cargo run --release -p daw-cli -- verify

echo "==> 7/9 cargo run --release -p daw-cli -- graph-bench (128 tracks, serial vs parallel)"
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 0 --buffer-size 128
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 3 --buffer-size 128

echo "==> 8/9 cargo run --release -p daw-cli -- stream-bench (128 SSD streams, real-time paced)"
cargo run --release -p daw-cli -- stream-bench --streams 128 --buffer-size 128 --duration-secs 3.0
cargo run --release -p daw-cli -- click --output "${TMPDIR:-/tmp}/tonewood_click_97bpm.wav" --bpm 97 --sample-rate 44100 --duration-secs 10

echo "==> 9/9 cargo run --release -p daw-cli -- monitor (cue and mains to BWF)"
cargo run --release -p daw-cli -- monitor --mains "${TMPDIR:-/tmp}/tonewood_mains.wav" --cue "${TMPDIR:-/tmp}/tonewood_cue.wav"

echo "All Phase 1.4 verification gates passed."
