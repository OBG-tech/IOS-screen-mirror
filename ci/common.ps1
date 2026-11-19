# Shared helpers for the ci/*.ps1 scripts. Dot-source it: . "$PSScriptRoot/common.ps1"
# Requires PowerShell 7 (pwsh), which GitHub's Windows runners provide.

Set-StrictMode -Version 3
$ErrorActionPreference = 'Stop'

$script:Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$script:InCI = [bool]$env:GITHUB_ACTIONS

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message"
}

function Write-Warn([string]$Message) {
    if ($script:InCI) { Write-Host "::warning::$Message" } else { Write-Warning $Message }
}

# Throws, so callers can use try/finally for cleanup.
function Fail([string]$Message) {
    if ($script:InCI) { Write-Host "::error::$Message" }
    throw $Message
}

function Add-Summary([string]$Markdown) {
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -Path $env:GITHUB_STEP_SUMMARY -Value $Markdown -Encoding utf8 }
}

function Get-WorkspaceVersion {
    $meta = & cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $script:Root 'Cargo.toml') | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { Fail 'cargo metadata failed' }
    $app = $meta.packages | Where-Object { $_.name -eq 'app' }
    if (-not $app) { Fail "package 'app' not found in the workspace" }
    return [string]$app.version
}

# Same check as assert_native in ci/lib.sh: the build scripts of `airplay` and
# `aac-eld` must not have fallen back to cfg(ism_no_fairplay) / cfg(ism_no_fdk).
function Assert-Native([string[]]$CargoJsonLines) {
    # Only parse the few build-script messages, not every compiler-artifact line.
    $scripts = @($CargoJsonLines | Where-Object { $_.StartsWith('{') -and $_.Contains('"build-script-executed"') })
    foreach ($pkg in 'airplay', 'aac-eld') {
        $hits = @(
            foreach ($line in $scripts) {
                $m = $line | ConvertFrom-Json
                if ($m.reason -eq 'build-script-executed' -and $m.package_id.Contains("/crates/$pkg#")) { $m }
            }
        )
        if ($hits.Count -eq 0) { Fail "no build-script result for '$pkg' in cargo output; cannot verify the native build" }
        foreach ($h in $hits) {
            $bad = @($h.cfgs | Where-Object { $_ -like 'ism_no_*' })
            if ($bad.Count -gt 0) {
                Fail "'$pkg' was built WITHOUT its native C library ($($bad -join ', ')). Run scripts/fetch-third-party and check the MSVC toolchain."
            }
        }
    }
    Write-Host 'native C components present (FairPlay, fdk-aac)'
}
