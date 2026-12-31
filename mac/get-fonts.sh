#!/usr/bin/env bash
# Gets our typeface, Satoshi by the Indian Type Foundry, from its official site, in the two weights the window uses.
# The single file the other apps use holds every weight, but the window library draws it on a Mac in the heaviest one only.
# Its licence (ITF Free Font License 2.0) allows using it in our own app, but not handing it out in a repository.
set -euo pipefail
cd "$(dirname "$0")"
right() { # in the folder $1
  (cd "$1" && shasum -a 256 -c --status 2>/dev/null) <<'SUMS'
711c6243cdc5431f9cc966e4de18bfb940365bad81acffd1e7948dbe3f254386  Satoshi-Regular.otf
93330866d109f6b2e298748958ec6fa4010cacef586783f281a0b268cab7fc6e  Satoshi-Medium.otf
SUMS
}
if [ -d fonts ] && right fonts; then exit 0; fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 3 -o "$work/satoshi.zip" https://api.fontshare.com/v2/fonts/download/satoshi
unzip -qoj "$work/satoshi.zip" '*/OTF/Satoshi-Regular.otf' '*/OTF/Satoshi-Medium.otf' -d "$work"
if ! right "$work"; then echo "the font files are not the ones we checked" >&2; exit 1; fi
mkdir -p fonts
mv "$work"/Satoshi-*.otf fonts/
