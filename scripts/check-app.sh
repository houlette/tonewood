#!/usr/bin/env bash
# Checks that target/Tonewood.app starts, and that it opens a song from the
# Finder. It uses a copy of the app with an identity of its own, so the
# Tonewood on this Mac keeps its settings and last song, and can stay open.
set -euo pipefail
cd "$(dirname "$0")/.."

lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
id=com.houlette.tonewood.check
work=$(cd "$(mktemp -d)" && pwd -P)
app="$work/Tonewood.app"
running() { pgrep -f "^$app/Contents/MacOS/Tonewood" || true; }
finish() {
  local pids
  pids=$(running)
  if [[ -n "$pids" ]]; then
    kill $pids 2>/dev/null || true
    # It can still write its settings while it quits.
    for _ in $(seq 50); do
      [[ -n "$(running)" ]] || break
      sleep 0.1
    done
  fi
  "$lsregister" -u "$app" >/dev/null 2>&1 || true
  defaults delete "$id" >/dev/null 2>&1 || true
  rm -rf "$work" "$HOME/Library/Preferences/$id.plist"
}
trap finish EXIT

cp -R target/Tonewood.app "$app"
/usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier $id" "$app/Contents/Info.plist"
codesign --force --sign - "$app"

"$app/Contents/MacOS/Tonewood" --simulated & pid=$!
sleep 5
# Fails if it is not running any more.
kill "$pid"
wait "$pid" 2>/dev/null || true
echo "It starts."

song="$work/Coyote Creek.songproj"
cargo run --locked -q -p daw-cli -- project new "$song" --title "Coyote Creek"
open -n -a "$app" "$song" --args --simulated
# The app holds the song's lock while it is open.
for _ in $(seq 20); do
  sleep 1
  if ! python3 -c 'import fcntl, sys; fcntl.flock(open(sys.argv[1], "r+"), fcntl.LOCK_EX | fcntl.LOCK_NB)' "$song/.lock" 2>/dev/null; then
    echo "It opens a song from the Finder."
    exit 0
  fi
done
echo "It did not open the song." >&2
exit 1
