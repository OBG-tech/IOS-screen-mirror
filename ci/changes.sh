#!/usr/bin/env bash
# Decide which CI jobs are needed (ci-design §4.2 `changes` job).
#
# Prints `build=true|false` (and appends it to $GITHUB_OUTPUT when set):
#   false when the tree has no Cargo workspace yet, or when every changed
#   file is documentation; true otherwise (and whenever the diff cannot be
#   computed, to stay on the safe side).
#
# Usage: ci/changes.sh <base-ref-or-sha>
#   pull_request:      base = github.event.pull_request.base.sha
#   push to main:      base = github.event.before
#   workflow_dispatch: base = origin/main
# Needs full history (actions/checkout with fetch-depth: 0).
source "$(dirname "$0")/lib.sh"

emit() {
    echo "build=$1"
    [[ -n "${GITHUB_OUTPUT:-}" ]] && echo "build=$1" >>"$GITHUB_OUTPUT"
    exit 0
}

cd "$ROOT"
if [[ ! -f Cargo.toml ]]; then
    warn "no Cargo.toml in this tree; skipping build jobs"
    emit false
fi

base="${1:-}"
if [[ -z "$base" || "$base" =~ ^0+$ ]]; then
    log "no usable base ref; building"
    emit true
fi
if ! mb="$(git merge-base "$base" HEAD 2>/dev/null)"; then
    log "cannot find merge base with $base; building"
    emit true
fi

files="$(git diff --name-only "$mb" HEAD)"
if [[ -z "$files" ]]; then
    log "no changed files relative to $base; building anyway"
    emit true
fi
log "changed files:"
printf '  %s\n' $files >&2

# Documentation only: anything under docs/, any Markdown file, LICENSE files.
if grep -qvE '^(docs/|LICENSES?(/|\.|$))|\.md$' <<<"$files"; then
    emit true
fi
log "documentation-only change"
emit false
