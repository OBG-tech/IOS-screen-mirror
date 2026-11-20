# Fetch pinned third-party C sources into third_party\ (not committed, see .gitignore).
#   - playfair + fairplay glue from UxPlay (GPL-3.0, see docs §11)
#   - fdk-aac (Fraunhofer FDK AAC license)
# Usage (PowerShell, git in PATH):  .\scripts\fetch-third-party.ps1
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$TP = Join-Path $Root 'third_party'
$UxPlayRef = if ($env:UXPLAY_REF) { $env:UXPLAY_REF } else { 'v1.73.7' }
$FdkRef = if ($env:FDK_REF) { $env:FDK_REF } else { 'v2.0.3' }
New-Item -ItemType Directory -Force -Path $TP | Out-Null
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("ism-tp-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    git clone --depth 1 --branch $UxPlayRef https://github.com/FDH2/UxPlay.git (Join-Path $tmp 'uxplay')
    if ($LASTEXITCODE -ne 0) { throw 'cloning UxPlay failed' }
    $pf = Join-Path $TP 'playfair'
    if (Test-Path $pf) { Remove-Item -Recurse -Force $pf }
    New-Item -ItemType Directory -Path $pf | Out-Null
    $lib = Join-Path $tmp 'uxplay\lib'
    Copy-Item (Join-Path $lib 'playfair\*.c'), (Join-Path $lib 'playfair\*.h') $pf
    Copy-Item (Join-Path $lib 'fairplay_playfair.c'), (Join-Path $lib 'fairplay.h') $pf
    $lic = Join-Path $tmp 'uxplay\LICENSE'
    Copy-Item $lic (Join-Path $pf 'LICENSE')
    Set-Content -Path (Join-Path $pf 'VERSION') -Value $UxPlayRef

    $fdkTmp = Join-Path $tmp 'fdk'
    git clone --depth 1 --branch $FdkRef https://github.com/mstorsjo/fdk-aac.git $fdkTmp
    if ($LASTEXITCODE -ne 0) { throw 'cloning fdk-aac failed' }
    $fdk = Join-Path $TP 'fdk-aac'
    if (Test-Path $fdk) { Remove-Item -Recurse -Force $fdk }
    Remove-Item -Recurse -Force (Join-Path $fdkTmp '.git')
    Move-Item $fdkTmp $fdk
    Set-Content -Path (Join-Path $fdk 'VERSION') -Value $FdkRef

    # License texts shipped in LICENSES\ of every build (design §15.4, ci-design C4).
    $licDir = Join-Path $TP 'LICENSES'
    if (Test-Path $licDir) { Remove-Item -Recurse -Force $licDir }
    New-Item -ItemType Directory -Path $licDir | Out-Null
    Copy-Item (Join-Path $pf 'LICENSE') (Join-Path $licDir 'playfair-GPL-3.0.txt')
    Copy-Item (Join-Path $fdk 'NOTICE') (Join-Path $licDir 'fdk-aac-NOTICE.txt')
    Write-Host "third_party ready: $TP"
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
