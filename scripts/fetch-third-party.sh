#!/usr/bin/env bash
# Fetch pinned third-party C sources into third_party/ (not committed, see .gitignore).
#   - playfair + fairplay glue from UxPlay (GPL-3.0, see docs §11)
#   - fdk-aac (Fraunhofer FDK AAC license)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TP="$ROOT/third_party"
UXPLAY_REF="${UXPLAY_REF:-v1.73.7}"
FDK_REF="${FDK_REF:-v2.0.3}"
mkdir -p "$TP"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

git clone --depth 1 --branch "$UXPLAY_REF" https://github.com/FDH2/UxPlay.git "$tmp/uxplay"
rm -rf "$TP/playfair"
mkdir -p "$TP/playfair"
cp "$tmp/uxplay/lib/playfair/"*.c "$tmp/uxplay/lib/playfair/"*.h "$TP/playfair/"
cp "$tmp/uxplay/lib/fairplay_playfair.c" "$tmp/uxplay/lib/fairplay.h" "$TP/playfair/"
cp "$tmp/uxplay/LICENSE" "$TP/playfair/LICENSE"
echo "$UXPLAY_REF" > "$TP/playfair/VERSION"

git clone --depth 1 --branch "$FDK_REF" https://github.com/mstorsjo/fdk-aac.git "$tmp/fdk"
rm -rf "$TP/fdk-aac"
mv "$tmp/fdk" "$TP/fdk-aac"
rm -rf "$TP/fdk-aac/.git"
echo "$FDK_REF" > "$TP/fdk-aac/VERSION"

# License texts shipped in LICENSES\ of every build (design §15.4, ci-design C4).
rm -rf "$TP/LICENSES"
mkdir -p "$TP/LICENSES"
cp "$TP/playfair/LICENSE" "$TP/LICENSES/playfair-GPL-3.0.txt"
cp "$TP/fdk-aac/NOTICE" "$TP/LICENSES/fdk-aac-NOTICE.txt"
echo "third_party ready: $TP"
