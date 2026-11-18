#!/usr/bin/env bash
# Check that the workspace builds with the declared minimum Rust version
# (`rust-version` in Cargo.toml), so the declaration stays true (ci-design §4.2).
#
# Only `cargo check`; the native C build is skipped to keep it fast, since the
# C code does not depend on the Rust version.
source "$(dirname "$0")/lib.sh"

cd "$ROOT"
msrv="$(sed -n 's/^rust-version *= *"\(.*\)"/\1/p' Cargo.toml | head -n1)"
[[ -n "$msrv" ]] || die "no rust-version in Cargo.toml"

log "installing Rust $msrv"
rustup toolchain install "$msrv" --profile minimal --no-self-update

log "cargo +$msrv check"
ISM_SKIP_NATIVE=1 CARGO_TARGET_DIR="$ROOT/target/msrv" cargo "+$msrv" check --workspace --locked
