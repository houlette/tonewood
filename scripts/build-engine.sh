#!/usr/bin/env bash
# Builds the Rust engine as the static library Package.swift links, in a folder
# of its own: beside the dynamic library the linker would pick that instead.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --locked --release -p tonewood-ffi
mkdir -p target/app-engine
cp "${CARGO_TARGET_DIR:-target}/release/libtonewood_ffi.a" target/app-engine/
