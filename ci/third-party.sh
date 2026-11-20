#!/usr/bin/env bash
# Make third_party/ ready for a build and prove it matches ci/third-party.lock.
#
#   1. Every pinned tag must still resolve to the pinned commit upstream
#      (tags can be moved; release builds must be traceable).
#   2. If third_party/<name>/VERSION already equals the pinned tag (CI cache
#      hit or an earlier local fetch), keep it; otherwise run
#      scripts/fetch-third-party.sh with the pinned refs.
#   3. Re-check the VERSION files and the collected license texts.
#
# Usage: ci/third-party.sh [--offline]   (--offline skips step 1)
# Works with bash 3.2 (macOS) as well as Linux and Git Bash on Windows.
source "$(dirname "$0")/lib.sh"

offline=0
[[ "${1:-}" == "--offline" ]] && offline=1

lock="$CI_DIR/third-party.lock"
fetch="$ROOT/scripts/fetch-third-party.sh"
[[ -f "$fetch" ]] || die "scripts/fetch-third-party.sh not found (is this a checkout with the product code?)"

playfair_tag=""
fdk_tag=""
need_fetch=0
while read -r name url tag sha; do
    # Tolerate CRLF checkouts (see .gitattributes): drop a trailing CR.
    sha="${sha%$'\r'}"
    [[ -z "$name" || "$name" == \#* ]] && continue
    case "$name" in
        playfair) playfair_tag="$tag" ;;
        fdk-aac) fdk_tag="$tag" ;;
        *) die "unknown entry in third-party.lock: $name" ;;
    esac
    if (( ! offline )); then
        # Annotated tags list the tag object and the peeled commit ("^{}");
        # the peeled one is printed last and is the commit we pin.
        got="$(git ls-remote "$url" "refs/tags/$tag" "refs/tags/$tag^{}" | awk 'END { print $1 }')"
        [[ -n "$got" ]] || die "$name: tag $tag not found at $url"
        [[ "$got" == "$sha" ]] || die "$name: tag $tag now points to $got, expected $sha (upstream tag moved?)"
        log "$name: $tag -> $sha (verified upstream)"
    fi
    have="$(cat "$ROOT/third_party/$name/VERSION" 2>/dev/null || true)"
    [[ "$have" == "$tag" ]] || need_fetch=1
done <"$lock"

[[ -n "$playfair_tag" && -n "$fdk_tag" ]] || die "third-party.lock must pin playfair and fdk-aac"

# Older fetches did not collect the license texts (ci-design C4).
licenses=(playfair-GPL-3.0.txt fdk-aac-NOTICE.txt)
for f in "${licenses[@]}"; do
    [[ -s "$ROOT/third_party/LICENSES/$f" ]] || need_fetch=1
done

if (( need_fetch )); then
    log "fetching third-party sources"
    UXPLAY_REF="$playfair_tag" FDK_REF="$fdk_tag" bash "$fetch"
else
    log "third_party/ already at the pinned versions"
fi

check_version() {
    local have
    have="$(cat "$ROOT/third_party/$1/VERSION" 2>/dev/null || true)"
    [[ "$have" == "$2" ]] || die "$1: third_party has '$have', expected '$2'"
}
check_version playfair "$playfair_tag"
check_version fdk-aac "$fdk_tag"
for f in "${licenses[@]}"; do
    [[ -s "$ROOT/third_party/LICENSES/$f" ]] || die "third_party/LICENSES/$f is missing"
done
log "third_party/ ready"
