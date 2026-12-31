#!/usr/bin/env bash
# Builds target/Tonewood.app on a Mac with Xcode's command line tools. Signed
# for this Mac only.
set -euo pipefail
cd "$(dirname "$0")/.."

# From macOS 27 on, SwiftUI needs a compiler plugin that only Xcode has. With
# just the command line tools, build against their newest SDK before that.
tools=/Library/Developer/CommandLineTools
if [[ -z "${SDKROOT:-}" && "$(xcode-select -p)" == "$tools" &&
  ! -e "$tools/usr/lib/swift/host/plugins/libSwiftUIMacros.dylib" ]]; then
  sdk=$(find "$tools/SDKs" -maxdepth 1 \( -name 'MacOSX1[4-9].*.sdk' -o -name 'MacOSX2[0-6].*.sdk' \) | sort -V | tail -1)
  if [[ -z "$sdk" ]]; then
    echo "Tonewood needs Xcode here: the command line tools have no SDK older than macOS 27." >&2
    exit 1
  fi
  echo "Building against $(basename "$sdk"), as Xcode is not installed."
  export SDKROOT="$sdk"
fi

./scripts/build-engine.sh
swift build -c release --product TonewoodApp
app=target/Tonewood.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp app/Info.plist "$app/Contents/"
cp "$(swift build -c release --show-bin-path)/TonewoodApp" "$app/Contents/MacOS/Tonewood"
codesign --force --sign - "$app"
echo "Built $app. Start it with: open $app"
