# Pinned NSIS + UAC plug-in for building the installer (ci-design §6.2).
# Dot-source after common.ps1:  . "$PSScriptRoot/nsis.ps1"
#
# Get-NsisTools downloads every entry of installer/plugins.lock into
# .ci-tools/<name>-<version>/ (cached by the workflow), refuses a zip whose
# SHA-256 differs from the lock file, and returns
#   @{ Makensis = <path to makensis>; UacDir = <folder with UAC.nsh> }
#
# Not on Windows (local builds on macOS / Linux): the Windows makensis.exe
# cannot run, so `makensis` from PATH is used instead and must be the pinned
# version (Homebrew's `makensis` package ships the same stubs and plug-ins).

function Read-PluginsLock {
    $lock = Join-Path $script:Root 'installer/plugins.lock'
    $entries = @{}
    foreach ($line in Get-Content $lock) {
        $line = $line.Trim()
        if (-not $line -or $line.StartsWith('#')) { continue }
        $f = $line -split '\s+'
        if ($f.Count -ne 4) { Fail "malformed line in installer/plugins.lock: $line" }
        $entries[$f[0]] = [pscustomobject]@{ Name = $f[0]; Version = $f[1]; Url = $f[2]; Sha256 = $f[3].ToLowerInvariant() }
    }
    foreach ($n in 'nsis', 'uac') { if (-not $entries[$n]) { Fail "installer/plugins.lock has no '$n' entry" } }
    return $entries
}

# Unpacked folder of one lock entry, downloading and verifying it if needed.
function Get-PinnedZip($Entry) {
    $dir = Join-Path $script:Root ".ci-tools/$($Entry.Name)-$($Entry.Version)"
    $stamp = Join-Path $dir '.sha256'
    if ((Test-Path $stamp) -and ((Get-Content $stamp -Raw).Trim() -eq $Entry.Sha256)) { return $dir }

    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
    New-Item -ItemType Directory -Force $dir | Out-Null
    $zip = Join-Path $dir 'download.zip'
    Write-Host "downloading $($Entry.Name) $($Entry.Version) from $($Entry.Url)"
    # curl rather than Invoke-WebRequest: SourceForge answers browser-like
    # user agents with an HTML page instead of a redirect to the file.
    & curl -fsSL --retry 5 --retry-delay 5 --retry-all-errors -o $zip $Entry.Url
    if ($LASTEXITCODE -ne 0) { Fail "download of $($Entry.Name) failed (curl exit $LASTEXITCODE)" }
    $got = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    if ($got -ne $Entry.Sha256) { Fail "$($Entry.Name) $($Entry.Version): SHA-256 $got does not match installer/plugins.lock ($($Entry.Sha256))" }
    Expand-Archive -Path $zip -DestinationPath $dir -Force
    Remove-Item $zip
    Set-Content -Path $stamp -Value $Entry.Sha256 -NoNewline
    return $dir
}

function Get-NsisTools {
    $lock = Read-PluginsLock
    $uac = Get-PinnedZip $lock['uac']
    if (-not (Test-Path (Join-Path $uac 'UAC.nsh'))) { Fail "UAC.nsh not found in $uac" }

    $want = $lock['nsis'].Version
    if ($IsWindows) {
        $nsis = Get-PinnedZip $lock['nsis']
        $makensis = Join-Path $nsis "nsis-$want/makensis.exe"
        if (-not (Test-Path $makensis)) { Fail "makensis.exe not found at $makensis" }
    }
    else {
        $cmd = Get-Command makensis -ErrorAction SilentlyContinue
        if (-not $cmd) { Fail "makensis $want not on PATH (macOS: brew install makensis)" }
        $makensis = $cmd.Source
    }
    $ver = (& $makensis -VERSION | Out-String).Trim()
    if ($ver -ne "v$want") { Fail "makensis is $ver, installer/plugins.lock pins v$want" }
    return @{ Makensis = $makensis; UacDir = $uac }
}
