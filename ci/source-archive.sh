#!/usr/bin/env bash
# Optional source archive for manual use; not uploaded by release.yml.
#
# Usage: ci/source-archive.sh <version> <out dir>
#
# Writes <out dir>/IOS-screen-mirror-<version>-source.zip with one top-level
# folder IOS-screen-mirror-<version>/ holding
#   - the committed tree of HEAD (`git archive`, so nothing untracked or
#     ignored), including the vendored third_party/, and
#   - third_party/ overlaid after ci/third-party.sh checks the pinned playfair,
#     fdk-aac and LICENSES/ inputs (playfair is GPL-3.0, AGENTS.md §10).
# Rust dependencies are not vendored: clean builds still fetch the versions
# locked in Cargo.lock. GitHub's automatic "Source code" archives also include
# tracked third_party/; this script additionally verifies its pins and
# normalizes archive timestamps.
#
# Every entry gets the commit time as its timestamp and entries are sorted,
# so the same commit always gives the same archive.
# Prints and appends to $GITHUB_OUTPUT: source=<path of the zip>.
source "$(dirname "$0")/lib.sh"
cd "$ROOT" || exit 1

version="${1:?version}"
out_dir="${2:?out dir}"
need git
need zip

bash "$CI_DIR/third-party.sh"
for f in playfair/VERSION fdk-aac/VERSION LICENSES/playfair-GPL-3.0.txt LICENSES/fdk-aac-NOTICE.txt LICENSES/rust-dependencies.txt; do
    [[ -s "third_party/$f" ]] || die "third_party/$f is missing"
done

name="IOS-screen-mirror-$version"
mkdir -p "$out_dir"
out="$(cd "$out_dir" && pwd)/$name-source.zip"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

log "source archive $out"
git archive --format=tar --prefix="$name/" HEAD | tar -x -C "$stage"
cp -R third_party "$stage/$name/third_party"
find "$stage/$name/third_party" -name .git -prune -exec rm -rf {} +

stamp="$(TZ=UTC git log -1 --format=%cd --date=format-local:%Y%m%d%H%M.%S)"
find "$stage/$name" -exec env TZ=UTC touch -h -t "$stamp" {} +
rm -f "$out"
(cd "$stage" && find "$name" -print | LC_ALL=C sort | TZ=UTC zip -q -X -D -@ "$out")
[[ -s "$out" ]] || die "zip did not write $out"
log "$(du -h "$out" | cut -f1) $(unzip -Z1 "$out" | wc -l) files"

echo "source=$out"
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then echo "source=$out" >>"$GITHUB_OUTPUT"; fi
