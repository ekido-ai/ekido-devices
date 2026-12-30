#!/usr/bin/env bash
# Gets our typeface, Satoshi by the Indian Type Foundry, from its official site and puts it where the app's build expects it.
# Its licence (ITF Free Font License 2.0) allows using it in our own app, but not handing the file out in a repository. So it isn't in this one.
set -euo pipefail
cd "$(dirname "$0")"
OUT=app/src/main/res/font/satoshi.ttf
SUM=02ad131926aa46d282b6af73ad2bcaecb0ec6ef3b830a2f08dcabef44f1140ff
right() { echo "$SUM  $OUT" | shasum -a 256 -c --status 2>/dev/null; } # a Mac's sha256sum has no --status
if right; then exit 0; fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 3 -o "$work/satoshi.zip" https://api.fontshare.com/v2/fonts/download/satoshi
mkdir -p "$(dirname "$OUT")"
unzip -p "$work/satoshi.zip" Satoshi_Complete/Fonts/TTF/Satoshi-Variable.ttf > "$OUT"
if ! right; then rm -f "$OUT"; echo "the font file is not the one we checked" >&2; exit 1; fi
