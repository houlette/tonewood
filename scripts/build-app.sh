#!/usr/bin/env bash
# Builds target/Tonewood.app on a Mac with Xcode's command line tools. Signed
# for this Mac only.
set -euo pipefail
cd "$(dirname "$0")/.."

./scripts/build-engine.sh
swift build -c release --product TonewoodApp
app=target/Tonewood.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp app/Info.plist "$app/Contents/"
cp "$(swift build -c release --show-bin-path)/TonewoodApp" "$app/Contents/MacOS/Tonewood"
codesign --force --sign - "$app"
echo "Built $app. Start it with: open $app"
