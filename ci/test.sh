#!/usr/bin/env bash
# Workspace unit tests with the native C components required.
#
# Builds the test binaries first with JSON output so we can prove FairPlay and
# fdk-aac were really compiled (ci/lib.sh assert_native), then runs them.
#
# Usage: ci/test.sh [extra cargo args]
source "$(dirname "$0")/lib.sh"

cd "$ROOT"
out="$(mktemp)"
trap 'rm -f "$out"' EXIT

log "cargo test --no-run $*"
cargo test --workspace --locked --no-run --message-format=json-render-diagnostics "$@" >"$out"
assert_native "$out"

log "cargo test $*"
cargo test --workspace --locked "$@"
