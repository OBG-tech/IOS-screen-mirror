<#
.SYNOPSIS
  Build the release files from an already built and tested exe (ci-design §6).

.DESCRIPTION
  Produces in -OutDir (names from design §15.1):
    IOS-screen-mirror-<ver>-windows-x64-setup.exe     NSIS installer
    IOS-screen-mirror-<ver>-windows-x64-portable.zip  IOS-screen-mirror-<ver>\{exe, LICENSES\, README.txt}
    SHA256SUMS.txt                                    `sha256sum -c` format, also
                                                      listing the -Source archive

  -Source <IOS-screen-mirror-<ver>-source.zip> optionally adds an existing
  source archive to SHA256SUMS.txt. Source archives and checksum files are
  local packaging outputs, not GitHub Release attachments.

  The exe is never rebuilt: what was tested is what ships.

  Two kinds of package (design §15.1, ci-design §6.1):
    development (default)  version <workspace version>-<PreRelease>, e.g.
                           -PreRelease ci.42 -> 0.0.1-ci.42 (default "local");
                           the installer writes %TEMP%\ios-screen-mirror-setup.log
                           and says "development build" (makensis -DDEV_BUILD).
    -Release               version = the workspace version, exactly (it may be
                           a pre-release such as 0.1.0-rc.1); no installer log.
                           Only release.yml builds these, and only a v* tag
                           publishes them. -Tag vX.Y.Z checks the tag is
                           "v" + the version; without -Tag (dry run on a
                           branch) nothing can be published from the files.
  Workspace version = exe VERSIONINFO must hold (on Windows), or the script
  fails.

  -VersionOverride builds only a setup.exe of the chosen kind with an
  arbitrary version and skips the VERSIONINFO check; ci/install-test.ps1 uses
  it for the "next version" package of the upgrade / downgrade tests
  (ci-design §7).

  In GitHub Actions the paths are written to $GITHUB_OUTPUT as `version`,
  `kind` (dev | release), `setup`, `zip`, `sums` and `dir`.

.EXAMPLE
  pwsh ci/package.ps1 -Exe target/release/IOS-screen-mirror.exe -PreRelease ci.42
  pwsh ci/package.ps1 -Exe target/release/IOS-screen-mirror.exe -Release -Tag v0.0.1 -Source dist/IOS-screen-mirror-0.0.1-source.zip
#>
param(
    [Parameter(Mandatory)] [string] $Exe,
    [switch] $Release,
    [string] $PreRelease,
    [string] $Tag,
    [string] $VersionOverride,
    [string] $Source,
    [string] $OutDir = (Join-Path (Resolve-Path "$PSScriptRoot/..").Path 'dist'),
    # Folder with the license texts; default: LICENSES next to the exe (CI
    # artifact layout), else third_party/LICENSES.
    [string] $Licenses
)
. "$PSScriptRoot/common.ps1"
. "$PSScriptRoot/nsis.ps1"

$AppName = 'ios-screen-mirror'
$PackageName = 'IOS-screen-mirror'
$AppExe = 'IOS-screen-mirror.exe'
$LicenseFiles = 'playfair-GPL-3.0.txt', 'fdk-aac-NOTICE.txt', 'rust-dependencies.txt'
$SemVer = '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$'

# [workspace.package] version from Cargo.toml, without needing cargo.
function Get-ManifestVersion {
    $section = ''
    foreach ($line in Get-Content (Join-Path $script:Root 'Cargo.toml')) {
        if ($line -match '^\s*\[([^\]]+)\]') { $section = $Matches[1].Trim(); continue }
        if ($section -eq 'workspace.package' -and $line -match '^\s*version\s*=\s*"([^"]+)"') { return $Matches[1] }
    }
    Fail 'no version in [workspace.package] of Cargo.toml'
}

function Get-IpcProtocolVersion {
    $src = Get-Content -Raw (Join-Path $script:Root 'crates/common/src/ipc.rs')
    if ($src -notmatch 'pub const PROTOCOL_VERSION: u32 = (\d+);') { Fail 'PROTOCOL_VERSION not found in crates/common/src/ipc.rs' }
    return $Matches[1]
}

$Exe = (Resolve-Path $Exe).Path
$ws = Get-ManifestVersion

$Kind = if ($Release) { 'release' } else { 'dev' }
if ($Release -and $PreRelease) { Fail '-Release and -PreRelease cannot be combined: a release package has exactly the workspace version' }
if ($Tag -and -not $Release) { Fail '-Tag needs -Release: development packages are never published from a tag' }
if ($Source -and -not $Release) { Fail '-Source needs -Release: only release packages carry a source archive' }

if ($VersionOverride) {
    $Version = $VersionOverride
}
elseif ($Release) {
    $Version = $ws
}
else {
    if (-not $PreRelease) { $PreRelease = 'local' }
    $Version = "$ws-$PreRelease"
}
if ($Version -notmatch $SemVer) { Fail "package version '$Version' is not SemVer" }
if ($Source) {
    if (-not (Test-Path -PathType Leaf $Source)) { Fail "source archive $Source not found" }
    $Source = (Resolve-Path $Source).Path
    if ((Split-Path -Leaf $Source) -ne "$PackageName-$Version-source.zip") { Fail "source archive must be named $PackageName-$Version-source.zip (design §15.1), got $(Split-Path -Leaf $Source)" }
}
# Numeric x.y.z for the version resource (a pre-release has no place there).
$core = ($Version -split '[-+]', 2)[0]

Write-Step "packaging $AppName $Version ($Kind package)"
if (-not $VersionOverride) {
    if ($Tag -and $Tag -ne "v$Version") { Fail "tag $Tag does not match the package version (expected v$Version)" }
    if ($IsWindows) {
        $vi = [Diagnostics.FileVersionInfo]::GetVersionInfo($Exe)
        if ($vi.ProductVersion -ne $ws) { Fail "exe ProductVersion is '$($vi.ProductVersion)', workspace version is $ws" }
        if ($vi.ProductName -ne $AppName) { Fail "exe ProductName is '$($vi.ProductName)'" }
        Write-Host "versions agree: workspace $ws = exe VERSIONINFO $($vi.ProductVersion) = package $Version$(if ($Tag) { " = tag $Tag" })"
    }
    else {
        Write-Warn 'not on Windows: exe VERSIONINFO not checked'
    }
}

if (-not $Licenses) {
    $nextToExe = Join-Path (Split-Path $Exe) 'LICENSES'
    $Licenses = if (Test-Path $nextToExe) { $nextToExe } else { Join-Path $script:Root 'third_party/LICENSES' }
}
foreach ($f in $LicenseFiles) {
    $p = Join-Path $Licenses $f
    if (-not (Test-Path $p) -or (Get-Item $p).Length -eq 0) { Fail "license text $p missing; regenerate it with ci/third-party.sh or ci/rust-licenses.sh (design §15.4)" }
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$stage = Join-Path $OutDir ".stage-$Version"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }

# Program folder, as installed (design §15.4): exe + LICENSES\.
$payload = Join-Path $stage 'payload'
New-Item -ItemType Directory -Force (Join-Path $payload 'LICENSES') | Out-Null
Copy-Item $Exe (Join-Path $payload $AppExe)
foreach ($f in $LicenseFiles) { Copy-Item (Join-Path $Licenses $f) (Join-Path $payload "LICENSES/$f") }

$base = "$PackageName-$Version-windows-x64"
$setup = Join-Path $OutDir "$base-setup.exe"
$zip = Join-Path $OutDir "$base-portable.zip"
$sums = Join-Path $OutDir 'SHA256SUMS.txt'

try {
    # ---- installer ---------------------------------------------------------
    Write-Step 'NSIS installer'
    $tools = Get-NsisTools
    $icon = Join-Path $script:Root 'assets/icon.ico'
    $nsi = Join-Path $script:Root 'installer/ios-screen-mirror.nsi'
    $nsisArgs = @(
        '-WX', '-INPUTCHARSET', 'UTF8', '-V2',
        "-DVERSION=$Version",
        "-DVERSION_NUM=$core.0",
        "-DPAYLOAD_DIR=$payload",
        "-DOUTFILE=$setup",
        "-DUAC_DIR=$($tools.UacDir)",
        "-DICON=$icon",
        "-DIPC_PROTOCOL_VERSION=$(Get-IpcProtocolVersion)",
        "-DINSTALLER_DIR=$(Join-Path $script:Root 'installer')"
    )
    # Development packages only: installer log + "development build" label.
    if (-not $Release) { $nsisArgs += '-DDEV_BUILD' }
    $nsisArgs += $nsi
    if (Test-Path $setup) { Remove-Item -Force $setup }
    # The macOS build of makensis rejects UTF-8 scripts under the C locale.
    $env:LC_ALL = 'en_US.UTF-8'
    & $tools.Makensis @nsisArgs
    if ($LASTEXITCODE -ne 0) { Fail "makensis failed ($LASTEXITCODE)" }
    if (-not (Test-Path $setup)) { Fail "makensis did not write $setup" }
    Write-Host "built $setup"

    if (-not $VersionOverride) {
        # ---- portable zip --------------------------------------------------
        Write-Step 'portable zip'
        $top = Join-Path $stage 'zip' "$PackageName-$Version"
        New-Item -ItemType Directory -Force $top | Out-Null
        Copy-Item -Recurse (Join-Path $payload '*') $top
        $readme = (Get-Content -Raw (Join-Path $script:Root 'installer/portable-README.txt')).Replace('@VERSION@', $Version)
        $readme = $readme -replace "`r?`n", "`r`n"
        [IO.File]::WriteAllText((Join-Path $top 'README.txt'), $readme, [Text.UTF8Encoding]::new($true))
        if (Test-Path $zip) { Remove-Item -Force $zip }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::CreateFromDirectory($top, $zip, [IO.Compression.CompressionLevel]::Optimal, $true)
        Write-Host "built $zip"

        # ---- checksums -----------------------------------------------------
        $lines = foreach ($f in @($setup, $zip) + @($Source | Where-Object { $_ })) {
            '{0}  {1}' -f (Get-FileHash -Algorithm SHA256 $f).Hash.ToLowerInvariant(), (Split-Path -Leaf $f)
        }
        [IO.File]::WriteAllText($sums, (($lines -join "`n") + "`n"), [Text.UTF8Encoding]::new($false))
        Write-Host (Get-Content -Raw $sums)
    }
}
finally {
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
}

$md = @("### Package $Version ($Kind)", '', '| File | Size |', '| --- | --- |')
foreach ($f in @($setup, $zip) + @($Source | Where-Object { $_ }) + $sums) {
    if (Test-Path $f) { $md += ('| `{0}` | {1:N0} KB |' -f (Split-Path -Leaf $f), ((Get-Item $f).Length / 1KB)) }
}
Add-Summary ($md -join "`n")
if ($env:GITHUB_OUTPUT) {
    $out = @("version=$Version", "kind=$Kind", "setup=$setup", "dir=$OutDir")
    if (-not $VersionOverride) { $out += "zip=$zip", "sums=$sums" }
    Add-Content -Path $env:GITHUB_OUTPUT -Value $out -Encoding utf8
}
