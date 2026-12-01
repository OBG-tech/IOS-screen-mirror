<#
.SYNOPSIS
  Static checks of the release exe (ci-design §5.1).

.DESCRIPTION
  P1  x64 PE32+, GUI subsystem
  P2  no import of the VC++ / UCRT runtime DLLs (static CRT, §15.4)
  P3  VERSIONINFO: ProductName and versions match the workspace version
  P4  embedded manifest: asInvoker, PerMonitorV2, Windows 10/11 supportedOS
  P5  exe size reported in the job summary

  The PE file is parsed directly, so no Visual Studio developer shell or
  dumpbin is needed.

.EXAMPLE
  pwsh ci/pe-check.ps1 -Exe target/release/IOS-screen-mirror.exe
#>
param(
    [Parameter(Mandatory)] [string] $Exe,
    # Defaults to the version of the `app` package in the workspace.
    [string] $Version
)
. "$PSScriptRoot/common.ps1"

$Exe = (Resolve-Path $Exe).Path
if (-not $Version) { $Version = Get-WorkspaceVersion }
$bytes = [IO.File]::ReadAllBytes($Exe)
$results = [Collections.Generic.List[object]]::new()
$failed = $false

function Check([string]$Id, [string]$Name, [bool]$Ok, [string]$Detail) {
    $results.Add([pscustomobject]@{ Id = $Id; Name = $Name; Ok = $Ok; Detail = $Detail })
    $mark = if ($Ok) { 'ok  ' } else { 'FAIL' }
    Write-Host "[$mark] $Id $Name - $Detail"
    if (-not $Ok) { $script:failed = $true; if ($script:InCI) { Write-Host "::error::$Id $Name - $Detail" } }
}

function U16([int]$o) { [BitConverter]::ToUInt16($bytes, $o) }
function U32([int]$o) { [BitConverter]::ToUInt32($bytes, $o) }

# ---- PE headers ---------------------------------------------------------
if ((U16 0) -ne 0x5A4D) { Fail "$Exe is not an MZ executable" }
$pe = [int](U32 0x3C)
if ((U32 $pe) -ne 0x00004550) { Fail "$Exe has no PE signature" }
$coff = $pe + 4
$machine = U16 $coff
$numSections = U16 ($coff + 2)
$optSize = U16 ($coff + 16)
$opt = $coff + 20
$magic = U16 $opt
$subsystem = U16 ($opt + 68)

Check 'P1' 'x64 GUI executable' (($machine -eq 0x8664) -and ($magic -eq 0x20B) -and ($subsystem -eq 2)) `
    ('machine=0x{0:X4} magic=0x{1:X3} subsystem={2} (want 0x8664 / 0x20B / 2=GUI)' -f $machine, $magic, $subsystem)

# Section table, for RVA -> file offset.
$sections = for ($i = 0; $i -lt $numSections; $i++) {
    $s = $opt + $optSize + 40 * $i
    [pscustomobject]@{
        Va      = [int64](U32 ($s + 12))
        Size    = [int64][Math]::Max((U32 ($s + 8)), (U32 ($s + 16)))
        RawPtr  = [int64](U32 ($s + 20))
    }
}
function RvaToOffset([int64]$rva) {
    foreach ($s in $sections) {
        if ($rva -ge $s.Va -and $rva -lt $s.Va + $s.Size) { return [int]($rva - $s.Va + $s.RawPtr) }
    }
    Fail ('RVA 0x{0:X} is outside every section' -f $rva)
}
function CString([int]$o) {
    $end = $o
    while ($bytes[$end] -ne 0) { $end++ }
    [Text.Encoding]::ASCII.GetString($bytes, $o, $end - $o)
}

# Data directories start at optional header + 112 for PE32+.
$dirs = $opt + 112
$imports = [Collections.Generic.List[string]]::new()
$importRva = U32 ($dirs + 8 * 1)
if ($importRva -ne 0) {
    $d = RvaToOffset $importRva
    while ($true) {
        $nameRva = U32 ($d + 12)
        if ($nameRva -eq 0 -and (U32 ($d + 16)) -eq 0) { break }
        $imports.Add((CString (RvaToOffset $nameRva)))
        $d += 20
    }
}
$delayRva = U32 ($dirs + 8 * 13)
if ($delayRva -ne 0) {
    $d = RvaToOffset $delayRva
    while ($true) {
        $nameRva = U32 ($d + 4)
        if ($nameRva -eq 0) { break }
        $imports.Add((CString (RvaToOffset $nameRva)))
        $d += 32
    }
}
$crt = @($imports | Where-Object { $_ -match '^(vcruntime\d*|msvcp\d*(_\w+)?|ucrtbased?|api-ms-win-crt-[\w-]+)\.dll$' })
Check 'P2' 'static CRT (no VC++ runtime imports)' ($crt.Count -eq 0) `
    $(if ($crt.Count) { "imports $($crt -join ', ')" } else { "$($imports.Count) DLLs imported: $(($imports | Sort-Object -Unique) -join ', ')" })

# ---- VERSIONINFO --------------------------------------------------------
$vi = [Diagnostics.FileVersionInfo]::GetVersionInfo($Exe)
$viOk = ($vi.ProductName -eq 'ios-screen-mirror') -and ($vi.ProductVersion -eq $Version) -and ($vi.FileVersion -eq $Version) `
    -and ($vi.OriginalFilename -eq 'IOS-screen-mirror.exe')
Check 'P3' 'VERSIONINFO' $viOk `
    "ProductName='$($vi.ProductName)' ProductVersion='$($vi.ProductVersion)' FileVersion='$($vi.FileVersion)' OriginalFilename='$($vi.OriginalFilename)' (want version $Version)"

# ---- manifest -----------------------------------------------------------
# RT_MANIFEST is stored as plain UTF-8 XML inside .rsrc.
$text = [Text.Encoding]::ASCII.GetString($bytes)
$want = [ordered]@{
    'asInvoker'    = 'level="asInvoker"'
    'PerMonitorV2' = '>PerMonitorV2<'
    'Windows 10'   = '{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}'
}
$missing = @($want.Keys | Where-Object { -not $text.Contains($want[$_]) })
Check 'P4' 'application manifest' ($missing.Count -eq 0) `
    $(if ($missing.Count) { "missing: $($missing -join ', ')" } else { 'asInvoker, PerMonitorV2, supportedOS Windows 10/11' })

# ---- size ---------------------------------------------------------------
$sizeMb = [Math]::Round($bytes.Length / 1MB, 2)
Write-Host "[info] P5 exe size $sizeMb MB"

# ---- summary ------------------------------------------------------------
$md = @('### PE check', '', "``$(Split-Path $Exe -Leaf)`` - $sizeMb MB", '', '| | Check | Result |', '| --- | --- | --- |')
foreach ($r in $results) { $md += "| $($r.Id) | $($r.Name) | $(if ($r.Ok) { 'ok' } else { '**FAIL**' }): $($r.Detail -replace '\|', '/') |" }
Add-Summary ($md -join "`n")

if ($failed) { Fail 'PE check failed' }
Write-Host 'PE check passed'
