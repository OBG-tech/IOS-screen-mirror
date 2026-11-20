#!/usr/bin/env bash
# Pre-flight checks of release.yml (ci-design §8.2 `verify` job).
#
#   - the workspace version is SemVer;
#   - Cargo.lock matches Cargo.toml (`cargo metadata --locked`);
#   - when building a tag: tag = "v" + workspace version, the tag's commit is
#     on main, and CHANGELOG.md has a "## [<version>] - YYYY-MM-DD" section
#     and a "[<version>]: https://…" comparison link (AGENTS.md §6.6);
#   - a real release (PUBLISH=true) must come from a tag.
#
# Environment: REF_TYPE, REF_NAME (github.ref_type / github.ref_name),
#              PUBLISH (true|false).
# Prints and appends to $GITHUB_OUTPUT: version=…, tag=… (empty for a dry
# run on a branch), publish=true|false.
source "$(dirname "$0")/lib.sh"
cd "$ROOT" || exit 1

out() {
    echo "$1"
    if [[ -n "${GITHUB_OUTPUT:-}" ]]; then echo "$1" >>"$GITHUB_OUTPUT"; fi
}

version="$(awk '
    /^\[/ { section = $0 }
    section == "[workspace.package]" && /^version[ \t]*=/ { gsub(/.*=[ \t]*"|".*/, ""); print; exit }
' Cargo.toml)"
[[ -n "$version" ]] || die "no version in [workspace.package] of Cargo.toml"
semver='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$'
[[ "$version" =~ $semver ]] || die "workspace version '$version' is not SemVer (without build metadata)"
log "workspace version $version"

need cargo
cargo metadata --locked --format-version 1 >/dev/null || die "Cargo.lock is out of date (cargo metadata --locked failed)"

tag=""
if [[ "${REF_TYPE:-}" == "tag" ]]; then
    tag="$REF_NAME"
    [[ "$tag" == "v$version" ]] || die "tag $tag does not match the workspace version (expected v$version)"
    git fetch --no-tags origin main
    git merge-base --is-ancestor HEAD origin/main || die "tag $tag does not point to a commit on main"
    v_re="${version//./\\.}"
    grep -qE "^## \[$v_re\] - [0-9]{4}-[0-9]{2}-[0-9]{2}\$" CHANGELOG.md \
        || die "CHANGELOG.md has no '## [$version] - YYYY-MM-DD' section (release steps in AGENTS.md §6.6)"
    grep -qE "^\[$v_re\]: https://" CHANGELOG.md \
        || die "CHANGELOG.md has no comparison link '[$version]: https://…' at the bottom (AGENTS.md §6.6)"
    log "tag $tag points to a commit on main"
elif [[ "${PUBLISH:-false}" == "true" ]]; then
    die "a release can only be published from a tag (this run is on ${REF_TYPE:-?} '${REF_NAME:-?}'); use dry_run on branches"
else
    warn "dry run on ${REF_TYPE:-?} '${REF_NAME:-?}': tag checks skipped, nothing will be published"
fi

out "version=$version"
out "tag=$tag"
out "publish=${PUBLISH:-false}"
