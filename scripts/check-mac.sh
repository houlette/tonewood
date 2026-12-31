#!/usr/bin/env bash
# The Mac checks for a commit, on this Mac: what CI does on GitHub's Macs at
# night. Needs Rust, and Xcode for the app's tests.
#
#   scripts/check-mac.sh                    the last commit here
#   scripts/check-mac.sh <commit or branch>
#   scripts/check-mac.sh --report [...]     and show the result on GitHub
#
# It runs the commit's own code as you, so only give it commits you trust, not
# a stranger's pull request. It checks a clean copy in target/mac-check, so you
# can go on working, but not recording: it keeps the Mac busy.
set -euo pipefail
cd "$(dirname "$0")/.."

report=
if [[ "${1:-}" == --report ]]; then report=1; shift; fi
if [[ $# -gt 1 || "${1:-}" == -* ]]; then
  echo "usage: scripts/check-mac.sh [--report] [<commit or branch>]" >&2
  exit 2
fi
commit=$(git rev-parse --verify "${1:-HEAD}^{commit}")
if [[ $# -eq 0 && -n "$(git status --porcelain)" ]]; then
  echo "Note: changes that are not committed are not checked."
fi
if [[ "$(xcode-select -p)" == /Library/Developer/CommandLineTools ]]; then
  echo "The app's tests need Xcode. Once it is installed:" >&2
  echo "  sudo xcode-select -s /Applications/Xcode.app" >&2
  exit 1
fi

here=$PWD/target/mac-check
tree=$here/tree
logs=$here/logs
mkdir -p "$here"
# One at a time; the lock goes when the script ends, however it ends.
exec 9>"$here/lock"
if ! /usr/bin/lockf -s -t 0 9; then
  echo "Another check is running." >&2
  exit 1
fi
rm -rf "$logs"
mkdir -p "$logs"

status() {
  [[ -n "$report" ]] || return 0
  gh api --silent "repos/{owner}/{repo}/statuses/$commit" \
    -f context="Mac checks" -f state="$1" -f description="$2"
}

# Every process started by the given one, and by those.
below() {
  local child
  for child in $(pgrep -P "$1"); do
    echo "$child"
    below "$child"
  done
}
passed=
stop() {
  trap - EXIT INT TERM
  if [[ -z "$passed" ]]; then
    status failure "Failed or stopped on a Mac outside GitHub" || true
    echo "The Mac checks did not pass. Logs: $logs" >&2
  fi
  # What is still running, if this was interrupted.
  kill $(below $$) 2>/dev/null || true
}
trap stop EXIT
trap 'exit 130' INT TERM

if [[ -e "$tree/.git" ]]; then
  git -C "$tree" checkout -q --force --detach "$commit"
  git -C "$tree" clean -qfd
else
  git worktree prune
  git worktree add -q --detach "$tree" "$commit"
fi
cd "$tree"
echo "Checking $(git log -1 --format='%h %s')"
status pending "Running on a Mac outside GitHub"
caffeinate -i -w $$ &

names=()
pids=()
# Starts a step, with its output in a log.
step() {
  local name=$1
  shift
  ( SECONDS=0
    if "$@" >"$logs/$name.log" 2>&1; then
      echo "  passed  $name (${SECONDS}s)"
    else
      echo "  FAILED  $name (${SECONDS}s)"
      exit 1
    fi ) &
  names+=("$name")
  pids+=($!)
}
# Waits for the steps started, and stops here if one failed.
together() {
  local failed= i
  for i in "${!pids[@]}"; do
    wait "${pids[$i]}" || failed="$failed ${names[$i]}"
  done
  names=()
  pids=()
  [[ -z "$failed" ]] && return
  for i in $failed; do
    echo "--- $i"
    grep -E '^error|error:|panicked at|FAILED|\[FAIL\]' "$logs/$i.log" | head -20 || tail -20 "$logs/$i.log"
  done
  exit 1
}

tests() { cargo test --locked --no-fail-fast --all-targets "$@"; }
# In a folder of its own, as RTSan changes how everything is built.
rtsan() { RTSAN_ENABLE=1 CARGO_TARGET_DIR=target/rtsan tests "$@"; }
lint() {
  cargo fmt --all -- --check &&
    CARGO_TARGET_DIR=target/clippy cargo clippy --locked --workspace --all-targets -- -D warnings
}
app() { ./scripts/build-app.sh && swift build --build-tests; }
benches() {
  local cli=target/release/daw-cli
  "$cli" graph-bench --tracks 128 --workers 0 --buffer-size 128 &&
    "$cli" graph-bench --tracks 128 --workers 2 --buffer-size 128 &&
    "$cli" stream-bench --streams 128 --buffer-size 128 --duration-secs 2.0
}

echo "Building"
step lint lint
step build-tests tests --workspace --no-run
step build-rtsan rtsan --workspace --no-run
step build-app app
together
cargo build --locked --release -q -p daw-cli

echo "Testing the engine under RTSan"
step rtsan-cli rtsan -p daw-cli
step rtsan-project rtsan -p tonewood-project
step rtsan-playback rtsan -p tonewood-playback -p tonewood-ffi
step rtsan-rest rtsan --workspace --exclude daw-cli --exclude tonewood-project \
  --exclude tonewood-playback --exclude tonewood-ffi
together
# Not beside those: together they take longer than one after the other.
echo "Testing the engine"
step tests-cli tests -p daw-cli
step tests-project tests -p tonewood-project
step tests-playback tests -p tonewood-playback -p tonewood-ffi
step tests-rest tests --workspace --exclude daw-cli --exclude tonewood-project \
  --exclude tonewood-playback --exclude tonewood-ffi
together

echo "Testing the app, and the sound"
step app-tests env TONEWOOD_PICTURES="$logs/pictures" swift test
step verify target/release/daw-cli verify
together
# These depend on time, so nothing runs beside them.
step app-opens ./scripts/check-app.sh
together
step benches benches
together

passed=1
status success "Passed on a Mac outside GitHub"
echo "All Mac checks passed for $(git log -1 --format=%h). Benchmarks: $logs/benches.log"
