#!/usr/bin/env bash
# Collects the license notices that ship with the images and archives.
#   scripts/licenses.sh <dir>               # project, fonts and Rust crates
#   scripts/licenses.sh <dir> web/dist      # and the npm packages of the built UI
# Needs cargo-about; fails when a crate's license is not accepted in about.toml.
set -euo pipefail

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
  echo "usage: $0 <dir> [<web dist>]" >&2
  exit 2
fi
mkdir -p "$1"
OUT="$(cd "$1" && pwd)"
WEB=""
if [ $# -eq 2 ]; then
  WEB="$(cd "$2" && pwd)"
fi
cd "$(dirname "$0")/.."

cp LICENSE NOTICE "$OUT/"
mkdir -p "$OUT/fonts"
cp crates/daemon/assets/fonts/LICENSE "$OUT/fonts/LICENSE-DejaVuSansMono.txt"
cp crates/daemon/assets/fonts/OFL-*.txt "$OUT/fonts/"
cp web/vendor/iron-remote-desktop-rdp/THIRD_PARTY_LICENSES.txt \
  "$OUT/THIRD_PARTY_LICENSES-ironrdp-web.txt"
cargo about generate --workspace --fail --locked \
  -o "$OUT/THIRD_PARTY_LICENSES.txt" about.hbs
if [ -n "$WEB" ]; then
  cp "$WEB/licenses.md" "$OUT/THIRD_PARTY_LICENSES-web.md"
fi
ls -lR "$OUT"
