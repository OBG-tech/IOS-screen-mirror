# Shared helpers for the ci/*.sh scripts. Source it, do not run it.
# shellcheck shell=bash

set -euo pipefail

CI_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$CI_DIR/.." && pwd)"
export ROOT CI_DIR

log() { printf '\n==> %s\n' "$*" >&2; }

die() {
    if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
        printf '::error::%s\n' "$*" >&2
    else
        printf 'error: %s\n' "$*" >&2
    fi
    exit 1
}

warn() {
    if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
        printf '::warning::%s\n' "$*" >&2
    else
        printf 'warning: %s\n' "$*" >&2
    fi
}

need() { command -v "$1" >/dev/null 2>&1 || die "required tool not found: $1"; }

# Fail unless the native C components (FairPlay, fdk-aac) were really built.
#
# The build scripts of `airplay` and `aac-eld` silently fall back to
# `cfg(ism_no_fairplay)` / `cfg(ism_no_fdk)` when the C toolchain or
# third_party/ is missing. Cargo reports every build script's cfgs (also for
# fresh, cached units) as `build-script-executed` messages, so we check those.
#
#   assert_native <file with cargo --message-format=json output>
assert_native() {
    local json="$1"
    need jq
    local pkg cfgs
    for pkg in airplay aac-eld; do
        # package_id looks like "path+file:///…/crates/airplay#0.0.1".
        # The leading "/" is added inside jq: Git Bash on Windows rewrites
        # arguments that start with "/" into Windows paths for native
        # programs such as jq.exe, which would break the match.
        cfgs="$(jq -r --arg p "crates/$pkg#" '
            select(.reason == "build-script-executed")
            | select(.package_id | contains("/" + $p))
            | (.cfgs | join(" ")) + "|"' "$json" | sort -u)"
        [[ -n "$cfgs" ]] || die "no build-script result for '$pkg' in cargo output; cannot verify the native build"
        if grep -q 'ism_no_' <<<"$cfgs"; then
            die "'$pkg' was built WITHOUT its native C library (cfgs: ${cfgs%|}). Run scripts/fetch-third-party and make sure a C/C++ compiler for the target is available."
        fi
    done
    log "native C components present (FairPlay, fdk-aac)"
}

# Print the workspace version (from the `app` package).
workspace_version() {
    need jq
    cargo metadata --no-deps --format-version 1 --manifest-path "$ROOT/Cargo.toml" |
        jq -r '.packages[] | select(.name == "app") | .version'
}
