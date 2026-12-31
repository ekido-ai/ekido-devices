#!/usr/bin/env bash
# Builds target/Ekido.app: the engine, the app that knows the engine's hash, the typeface and the icon.
# It is signed for this Mac only: another Mac would refuse it (README.md, "Giving it to others").
set -euo pipefail
cd "$(dirname "$0")"
APP=target/Ekido.app

bash get-fonts.sh
cmake -S engine -B engine/build -DCMAKE_BUILD_TYPE=Release >/dev/null
cmake --build engine/build --target ekido-engine -j "$(sysctl -n hw.ncpu)" | tail -1

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp Info.plist "$APP/Contents/"
cp fonts/*.otf "$APP/Contents/Resources/"
sips -s format icns ../windows/icons/icon.ico --out "$APP/Contents/Resources/Ekido.icns" >/dev/null

# Signing changes the engine, so its hash is taken after that. The app starts no engine with another hash.
cp engine/build/ekido-engine "$APP/Contents/MacOS/"
codesign --force --options runtime --sign - "$APP/Contents/MacOS/ekido-engine"
EKIDO_ENGINE_SHA256=$(shasum -a 256 "$APP/Contents/MacOS/ekido-engine" | cut -d ' ' -f 1)
export EKIDO_ENGINE_SHA256
cargo build --release --locked
cp target/release/ekido-mac "$APP/Contents/MacOS/"
codesign --force --options runtime --sign - "$APP"
codesign --verify --strict "$APP"
echo "Built mac/$APP"
