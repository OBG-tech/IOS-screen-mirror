#!/usr/bin/env bash
# Decide which CI jobs are needed (ci-design §4.2 `changes` job).
#
# Prints `build=true|false` and `package=true|false` (and appends them to
# $GITHUB_OUTPUT when set):
#   build    false when the tree has no Cargo workspace yet, or when every
#            changed file is documentation; true otherwise (and whenever the
#            diff cannot be computed, to stay on the safe side).
#   package  true when packaging inputs changed: installer/, vendored sources,
#            the packaging scripts, the exe resources and icons, the workspace
#            version (Cargo.toml) or the license collection (ci-design §4.2). Pushes
#            to main package regardless (decided in ci.yml).
#
# Usage: ci/changes.sh <base-ref-or-sha>
#   pull_request:      base = github.event.pull_request.base.sha
#   push to main:      base = github.event.before
#   workflow_dispatch: base = origin/main
# Needs full history (actions/checkout with fetch-depth: 0).
source "$(dirname "$0")/lib.sh"

emit() {
    local package="${2:-$1}"
    echo "build=$1"
    echo "package=$package"
    if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
        echo "build=$1" >>"$GITHUB_OUTPUT"
        echo "package=$package" >>"$GITHUB_OUTPUT"
    fi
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
    package=false
    if grep -qE '^(installer/|third_party/|ci/(package|install-test|nsis|smoke)\.ps1$|ci/third-party\.(sh|lock)$|scripts/fetch-third-party\.|crates/app/(res/|build\.rs$)|assets/|Cargo\.toml$|\.github/workflows/(_package|ci)\.yml$)' <<<"$files"; then
        package=true
    fi
    emit true "$package"
fi
log "documentation-only change"
emit false
