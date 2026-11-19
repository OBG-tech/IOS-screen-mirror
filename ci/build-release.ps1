<#
.SYNOPSIS
  Release build of ios-screen-mirror.exe with the native C components required.

.DESCRIPTION
  Runs `cargo build --release -p app` with JSON messages, fails if FairPlay or
  fdk-aac were skipped, and prints the exe path. In GitHub Actions the path is
  also written to $GITHUB_OUTPUT as `exe`.

  RUSTFLAGS must not be set: it would replace the `+crt-static` flag from
  .cargo/config.toml and the exe would depend on the VC++ runtime (§15.4).
  ci/pe-check.ps1 catches that too.
#>
. "$PSScriptRoot/common.ps1"

if ($env:RUSTFLAGS) { Fail "RUSTFLAGS is set ('$($env:RUSTFLAGS)'); it overrides +crt-static from .cargo/config.toml" }

Push-Location $script:Root
try {
    Write-Step 'cargo build --release -p app'
    $lines = & cargo build --release --locked -p app --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { Fail "cargo build failed ($LASTEXITCODE)" }
    Assert-Native $lines

    $exe = Join-Path $script:Root 'target/release/ios-screen-mirror.exe'
    if (-not (Test-Path $exe)) { Fail "expected $exe after the build" }
    Write-Host "built $exe"
    if ($env:GITHUB_OUTPUT) { Add-Content -Path $env:GITHUB_OUTPUT -Value "exe=$exe" -Encoding utf8 }
}
finally {
    Pop-Location
}
