#!/usr/bin/env bash
# Body of the draft GitHub release (ci-design §8.2 `release` job).
#
# Usage: ci/release-notes.sh <tag> <version> <SHA256SUMS.txt>  > notes.md
#
# Sections: the CHANGELOG.md entry of <version>; feat / fix commits
# (Conventional Commits) since the previous v* tag; SHA-256 of the files;
# the unsigned-build note; the manual test checklist (design §14) that the
# maintainer ticks before pressing "Publish".
source "$(dirname "$0")/lib.sh"
cd "$ROOT" || exit 1

tag="${1:?tag}"
version="${2:?version}"
sums="${3:?SHA256SUMS.txt}"
[[ -f "$sums" ]] || die "$sums not found"

end="$tag"
git rev-parse -q --verify "refs/tags/$tag" >/dev/null || end=HEAD
prev="$(git describe --tags --abbrev=0 --match 'v*' "$end^" 2>/dev/null || true)"
range="${prev:+$prev..}$end"

# CHANGELOG section: from "## [<version>]" up to the next "## [".
changelog="$(awk -v v="$version" '
    index($0, "## [" v "]") == 1 { on = 1; next }
    on && /^## \[/ { exit }
    on { print }
' CHANGELOG.md)"

commits="$(git log --no-merges --format='%s (%h)' "$range" | grep -E '^(feat|fix)(\([^)]*\))?!?: ' || true)"

cat <<EOF
## ios-screen-mirror $version

EOF
if [[ -n "${changelog//[[:space:]]/}" ]]; then
    printf '%s\n\n' "$changelog"
else
    printf '_No CHANGELOG.md section for %s._\n\n' "$version"
fi

cat <<EOF
### Commits since ${prev:-the first commit}

EOF
if [[ -n "$commits" ]]; then
    sed 's/^/- /' <<<"$commits"
else
    echo "_No feat / fix commits._"
fi

cat <<EOF

### Files

| File | |
| --- | --- |
| \`ios-screen-mirror-$version-windows-x64-setup.exe\` | Installer (recommended). Silent: \`/S\` |
| \`ios-screen-mirror-$version-windows-x64-portable.zip\` | Portable, unzip and run |
| \`ios-screen-mirror-$version-source.zip\` | Complete source, including the pinned \`third_party/\` sources (playfair, fdk-aac) that GitHub's automatic *Source code* archives lack |
| \`SHA256SUMS.txt\` | Checksums, \`sha256sum -c SHA256SUMS.txt\` |

\`\`\`
$(cat "$sums")
\`\`\`

> **Not code-signed.** Windows SmartScreen shows "Windows protected your PC" / "Unknown publisher": choose *More info* → *Run anyway*. Verify the SHA-256 first.
> **未签名。** Windows SmartScreen 会提示「未知发布者」：点「更多信息」→「仍要运行」。运行前请先校验 SHA-256。

### Manual test checklist (design §14; tick before publishing)

Automated in CI on Windows Server 2022: silent install, repair, upgrade while running, downgrade refusal and \`/ALLOWDOWNGRADE\`, uninstall with and without \`/PURGE\`, custom directory with spaces and Chinese characters, portable firewall / cleanup (ci-design §7).

- [ ] Interactive install, zh-CN and en-US UI; every option combination
- [ ] Clean Windows 10 1809, Windows 10 22H2 and Windows 11 VM: installs and runs without the VC++ runtime
- [ ] UAC "No" exits cleanly; standard user elevating with another admin account: autostart, desktop shortcut and the started program belong to the original user, program not elevated
- [ ] Upgrade from the previous release while not running / running / mirroring
- [ ] Upgrade forced to fail midway: the old version still works
- [ ] Interactive downgrade warning (default button Cancel)
- [ ] Interactive uninstall keeping / deleting data; uninstall while running; file in use → exit code 3010
- [ ] Two Windows accounts: the uninstalling account is clean, the other one matches the finish-page note
- [ ] Portable: first firewall "Allow", shares settings with the installed version, "Remove system changes" leaves nothing
- [ ] ARM64 device shows the emulation warning; Windows older than 1809 is refused
- [ ] iPhone / iPad mirroring with sound on real hardware (design §14 compatibility matrix)
EOF
