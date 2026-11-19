#!/usr/bin/env bash
# Formatting and clippy, warnings are errors (Agents.md §5.3).
#
# Usage: ci/lint.sh [--no-fmt] [-- <extra cargo args, e.g. --target x86_64-pc-windows-msvc>]
#
# On Linux/macOS this covers the portable code; on Windows (or with the MSVC
# target) it also covers every #[cfg(windows)] module.
source "$(dirname "$0")/lib.sh"

fmt=1
if [[ "${1:-}" == "--no-fmt" ]]; then fmt=0; shift; fi
[[ "${1:-}" == "--" ]] && shift

cd "$ROOT"
if (( fmt )); then
    log "cargo fmt --check"
    cargo fmt --all --check
fi

log "cargo clippy (-D warnings) $*"
cargo clippy --workspace --all-targets --locked "$@" -- -D warnings
