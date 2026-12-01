#!/usr/bin/env bash
# Check the latest stable tags of playfair/UxPlay and fdk-aac, then refresh
# their vendored sources, pins, fetch-script defaults and CHANGELOG entry.
#
# Usage: ci/update-third-party.sh [--check]
#   --check reports available updates without modifying the worktree.
# GitHub output: changed, playfair_old/new, fdk_old/new and summary.
source "$(dirname "$0")/lib.sh"
set -euo pipefail
cd "$ROOT"

check_only=0
[[ "${1:-}" == "--check" ]] && check_only=1
need git
need python3

pf_url=""
pf_old=""
fdk_url=""
fdk_old=""
while read -r name url tag sha; do
    [[ -z "$name" || "$name" == \#* ]] && continue
    case "$name" in
        playfair) pf_url="$url"; pf_old="$tag" ;;
        fdk-aac) fdk_url="$url"; fdk_old="$tag" ;;
        *) die "unknown entry in third-party.lock: $name" ;;
    esac
done <"$CI_DIR/third-party.lock"
[[ -n "$pf_url" && -n "$pf_old" && -n "$fdk_url" && -n "$fdk_old" ]] || die "third-party.lock must pin playfair and fdk-aac"

latest_tag() {
    local url="$1" tag
    # Numeric dotted tags only: exclude prereleases, branches and other refs.
    tag="$(git ls-remote --tags --refs "$url" | awk -F/ '$3 ~ /^v?[0-9]+(\.[0-9]+)+$/ { print $3 }' | sort -V | tail -n 1)"
    [[ -n "$tag" ]] || die "no stable version tag found at $url"
    printf '%s\n' "$tag"
}

resolve_tag() {
    local url="$1" tag="$2" sha
    # Annotated tags print their peeled commit last; lightweight tags print once.
    sha="$(git ls-remote "$url" "refs/tags/$tag" "refs/tags/$tag^{}" | awk 'END { print $1 }')"
    [[ -n "$sha" ]] || die "tag $tag not found at $url"
    printf '%s\n' "$sha"
}

emit() {
    local changed="$1" summary="$2"
    if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
        {
            printf 'changed=%s\n' "$changed"
            printf 'playfair_old=%s\n' "$pf_old"
            printf 'playfair_new=%s\n' "$pf_new"
            printf 'fdk_old=%s\n' "$fdk_old"
            printf 'fdk_new=%s\n' "$fdk_new"
            printf 'summary=%s\n' "$summary"
        } >>"$GITHUB_OUTPUT"
    fi
}

pf_new="$(latest_tag "$pf_url")"
fdk_new="$(latest_tag "$fdk_url")"
parts=()
[[ "$pf_new" != "$pf_old" ]] && parts+=("playfair $pf_old -> $pf_new")
[[ "$fdk_new" != "$fdk_old" ]] && parts+=("fdk-aac $fdk_old -> $fdk_new")
if (( ${#parts[@]} == 0 )); then
    log "playfair $pf_old and fdk-aac $fdk_old are already the latest stable tags"
    emit false "third-party dependencies are up to date"
    exit 0
fi
summary="$(IFS='; '; echo "${parts[*]}")"
log "updates available: $summary"
emit true "$summary"
(( ! check_only )) || exit 0

pf_sha="$(resolve_tag "$pf_url" "$pf_new")"
fdk_sha="$(resolve_tag "$fdk_url" "$fdk_new")"
UXPLAY_REF="$pf_new" FDK_REF="$fdk_new" bash "$ROOT/scripts/fetch-third-party.sh"

python3 - "$pf_old" "$pf_new" "$pf_sha" "$fdk_old" "$fdk_new" "$fdk_sha" <<'PY'
from pathlib import Path
import sys

pf_old, pf_new, pf_sha, fdk_old, fdk_new, fdk_sha = sys.argv[1:]
root = Path.cwd()


def replace_required(path, old, new):
    text = path.read_text()
    if old not in text:
        raise SystemExit(f"{path}: expected text not found: {old}")
    path.write_text(text.replace(old, new, 1))


lock = root / "ci/third-party.lock"
lines = []
for line in lock.read_text().splitlines(keepends=True):
    if line.startswith("playfair "):
        name, url, _, _ = line.split()
        line = f"{name} {url} {pf_new} {pf_sha}\n"
    elif line.startswith("fdk-aac "):
        name, url, _, _ = line.split()
        line = f"{name} {url} {fdk_new} {fdk_sha}\n"
    lines.append(line)
lock.write_text("".join(lines))

replace_required(
    root / "scripts/fetch-third-party.sh",
    f'UXPLAY_REF="${{UXPLAY_REF:-{pf_old}}}"',
    f'UXPLAY_REF="${{UXPLAY_REF:-{pf_new}}}"',
)
replace_required(
    root / "scripts/fetch-third-party.sh",
    f'FDK_REF="${{FDK_REF:-{fdk_old}}}"',
    f'FDK_REF="${{FDK_REF:-{fdk_new}}}"',
)
replace_required(root / "scripts/fetch-third-party.ps1", f"else {{ '{pf_old}' }}", f"else {{ '{pf_new}' }}")
replace_required(root / "scripts/fetch-third-party.ps1", f"else {{ '{fdk_old}' }}", f"else {{ '{fdk_new}' }}")

changes = []
if pf_old != pf_new:
    changes.append(f"playfair from {pf_old} to {pf_new}")
if fdk_old != fdk_new:
    changes.append(f"fdk-aac from {fdk_old} to {fdk_new}")
entry = f"- Updated {' and '.join(changes)}.\n"
changelog = root / "CHANGELOG.md"
text = changelog.read_text()
unreleased_marker = "## [Unreleased]\n"
start = text.find(unreleased_marker)
if start < 0:
    raise SystemExit("CHANGELOG.md: no [Unreleased] section")
release_start = text.find("\n## [", start + len(unreleased_marker))
if release_start < 0:
    raise SystemExit("CHANGELOG.md: no released section after [Unreleased]")
head, tail = text[:release_start], text[release_start:]
marker = "### Changed\n\n"
if marker in head:
    head = head.replace(marker, marker + entry, 1)
else:
    head = head.replace(unreleased_marker, unreleased_marker + "\n### Changed\n\n" + entry, 1)
changelog.write_text(head + tail)
PY

log "updated vendored sources and pins: $summary"
