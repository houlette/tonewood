#!/usr/bin/env bash
# P2.1 verification gates (Rust side): the C bridge the app will use (header, C
# program against the static library, lifecycle and safety on the simulated
# device), peak meters, and every earlier gate. The Swift app has its own tests
# (swift test). Nothing here touches a real interface or MIDI device: off macOS
# the CoreAudio and CoreMIDI code is only type-checked and linted, and the Swift
# import test does not run.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> 1/10 cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> 2/10 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> 3/10 cargo test --workspace --all-targets"
cargo test --workspace --all-targets

echo "==> 4/10 RTSAN_ENABLE=1 cargo test --workspace --all-targets"
RTSAN_ENABLE=1 cargo test --workspace --all-targets

echo "==> 5/10 cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings"
cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings

echo "==> 6/10 cargo run --release -p daw-cli -- verify"
cargo run --release -p daw-cli -- verify

echo "==> 7/10 cargo run --release -p daw-cli -- graph-bench (128 tracks, serial vs parallel)"
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 0 --buffer-size 128
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 3 --buffer-size 128

echo "==> 8/10 cargo run --release -p daw-cli -- stream-bench (128 SSD streams, real-time paced)"
cargo run --release -p daw-cli -- stream-bench --streams 128 --buffer-size 128 --duration-secs 3.0
cargo run --release -p daw-cli -- click --output "${TMPDIR:-/tmp}/tonewood_click_97bpm.wav" --bpm 97 --sample-rate 44100 --duration-secs 10

echo "==> 9/10 cargo run --release -p daw-cli -- monitor (cue and mains to BWF)"
cargo run --release -p daw-cli -- monitor --mains "${TMPDIR:-/tmp}/tonewood_mains.wav" --cue "${TMPDIR:-/tmp}/tonewood_cue.wav"

echo "==> 10/10 threaded bridge tests, 30 times over"
for _ in $(seq 30); do
  cargo test -q -p tonewood-ffi --test bridge --test threads --test play
  cargo test -q -p tonewood-kernel --lib seqlock
done

echo "All Phase 2.1 (Rust side) verification gates passed."
