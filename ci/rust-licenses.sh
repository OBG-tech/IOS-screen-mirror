#!/usr/bin/env bash
# Generate or check the Rust dependency copyright and license notices shipped
# in LICENSES/. Keep cargo-about and the template in sync when bumping it.
#
# Usage:
#   ci/rust-licenses.sh           regenerate third_party/LICENSES/rust-dependencies.txt
#   ci/rust-licenses.sh --check   fail if the committed file is stale
#
# Requires cargo-about 0.9.3:
#   cargo install cargo-about --version =0.9.3 --locked --features cli
source "$(dirname "$0")/lib.sh"

mode="${1:-}"
[[ "$mode" == "" || "$mode" == "--check" ]] || die "usage: ci/rust-licenses.sh [--check]"
need cargo
need cargo-about
version="$(cargo-about --version | awk '{print $2}')"
[[ "$version" == "0.9.3" ]] || die "cargo-about 0.9.3 is required, found $version"

out="$ROOT/third_party/LICENSES/rust-dependencies.txt"
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
cd "$ROOT" || exit 1
cargo about generate --locked --target x86_64-pc-windows-msvc \
    "$CI_DIR/rust-licenses.hbs" >"$tmp"
[[ -s "$tmp" ]] || die "cargo-about generated an empty license file"

if [[ "$mode" == "--check" ]]; then
    if ! cmp -s "$out" "$tmp"; then
        diff -u "$out" "$tmp" || true
        die "Rust dependency licenses are stale; run bash ci/rust-licenses.sh"
    fi
    log "Rust dependency licenses are up to date"
else
    mv "$tmp" "$out"
    log "wrote third_party/LICENSES/rust-dependencies.txt"
fi
