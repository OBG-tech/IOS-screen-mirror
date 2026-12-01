<#
.SYNOPSIS
  Install / upgrade / downgrade / uninstall tests of the release files (ci-design §7).

.DESCRIPTION
  Runs on a throw-away Windows machine as an administrator without UAC
  prompts (GitHub's Windows runners). It REALLY installs into Program Files,
  writes HKLM, changes firewall rules and deletes the current user's
  %APPDATA% / %LOCALAPPDATA% \ios-screen-mirror data. Outside GitHub Actions it
  refuses to run unless -ThisMachineIsDisposable is given.

  Every case compares the system against design §15.11 (registry, uninstall
  entry, autostart, firewall group, shortcuts and their AppUserModelID,
  install directory, user data):

    I1  setup /S, fresh install           exit 0; §15.6 state; no autostart, no desktop shortcut, not started;
                                          development package: installer log written; release package
                                          (-Release): no installer log (design §15.1)
    I2  smoke test on the installed exe   ci/smoke.ps1 passes, install kind "installed"
    I4  setup /S again -> repair          exit 0; deleted files, registry value and shortcut are back
    I5  newer setup /S while running      program closed over IPC (exit 0); same dir; Version updated;
                                          no .backup\; user data files unchanged
    I6  older setup /S -> downgrade       exit 3; nothing changed
    I7  older setup /S /ALLOWDOWNGRADE    exit 0; version back
    I8  uninstall.exe /S                  exit 0; everything but user data gone
    I3  /S /AUTOSTART=1 /DESKTOPSHORTCUT=1 /D=C:\测试 目录\ism
                                          installed there; autostart and desktop shortcut point there;
                                          uninstall removes them
    I9  install, uninstall.exe /S /PURGE  user data gone too
    I10 portable zip: --firewall add, --cleanup --purge
                                          rules added, then rules, autostart and user data removed
    I11 portable adds rules over an installation, then uninstall
                                          the uninstaller removes the whole rule group (§15.8)

  The "next version" installer for I5-I7 is built here from the portable
  zip's payload with ci/package.ps1 -VersionOverride; its version is the
  package version with the patch number raised by one and pre-release
  `ci.next` (0.0.1-ci.42 -> 0.0.2-ci.next, 0.0.1 -> 0.0.2-ci.next), which is
  newer than the tested version in both CI and release builds. It is the same
  kind of package (development or -Release) as the one under test.

  Uninstalls run like NSIS does internally, from a copy of uninstall.exe with
  `_?=<install dir>`, so that the real exit code can be checked.

.EXAMPLE
  pwsh ci/install-test.ps1 -Setup dist/IOS-screen-mirror-0.0.1-ci.42-windows-x64-setup.exe `
       -Zip dist/IOS-screen-mirror-0.0.1-ci.42-windows-x64-portable.zip -Version 0.0.1-ci.42
#>
param(
    [Parameter(Mandatory)] [string] $Setup,
    [Parameter(Mandatory)] [string] $Zip,
    [Parameter(Mandatory)] [string] $Version,
    # The files are a release package (ci/package.ps1 -Release): no installer log.
    [switch] $Release,
    [string] $WorkDir = (Join-Path ([IO.Path]::GetTempPath()) "ism-install-$PID"),
    [switch] $ThisMachineIsDisposable
)
. "$PSScriptRoot/common.ps1"

if (-not $IsWindows) { Fail 'install tests need Windows' }
if (-not $script:InCI -and -not $ThisMachineIsDisposable) {
    Fail 'this test installs and uninstalls for real and deletes your ios-screen-mirror settings; run it only on a disposable VM with -ThisMachineIsDisposable'
}
$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { Fail 'install tests must run elevated' }

$App = 'ios-screen-mirror'
$PackageName = 'IOS-screen-mirror'
$AppExe = "$PackageName.exe"
$Aumid = 'IosScreenMirror.App'
$Publisher = 'OBG-tech'
$AppKey = "HKLM:\Software\$App"
$UninstKey = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$App"
$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$DefaultDir = Join-Path $env:ProgramFiles $App
$CustomDir = 'C:\测试 目录\ism'
$StartLnk = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\$App.lnk"
$DesktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) "$App.lnk"
$DataRoaming = Join-Path $env:APPDATA $App
$DataLocal = Join-Path $env:LOCALAPPDATA $App
# Installer log, written by development packages only (installer DEV_BUILD).
$SetupLog = Join-Path $env:TEMP "$App-setup.log"
$PipeName = "$App-" + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
# Sorted like Get-Files, so the two lists compare element by element.
$ExpectedFiles = @($AppExe, 'uninstall.exe', 'LICENSES\fdk-aac-NOTICE.txt', 'LICENSES\playfair-GPL-3.0.txt', 'LICENSES\rust-dependencies.txt' | Sort-Object)

$Setup = (Resolve-Path $Setup).Path
$Zip = (Resolve-Path $Zip).Path
if (Test-Path $WorkDir) { Remove-Item -Recurse -Force $WorkDir }
New-Item -ItemType Directory -Force $WorkDir | Out-Null

$results = [Collections.Generic.List[object]]::new()
function Record([string]$Id, [string]$Name, [string]$State, [string]$Detail) {
    $results.Add([pscustomobject]@{ Id = $Id; Name = $Name; State = $State; Detail = $Detail })
    Write-Host ("[{0,-4}] {1} {2} - {3}" -f $State, $Id, $Name, $Detail)
}
function Pass([string]$Id, [string]$Name, [string]$Detail = '') { Record $Id $Name 'ok' $Detail }
function Check([string]$Id, [bool]$Ok, [string]$What) {
    if (-not $Ok) { Record $Id $What 'FAIL' ''; Fail "$Id $What" }
}

# ---- running things ------------------------------------------------------
function Invoke-Exe([string]$Path, [string]$Arguments, [int]$TimeoutS = 300) {
    $psi = [Diagnostics.ProcessStartInfo]::new($Path, $Arguments)
    $psi.UseShellExecute = $false
    Write-Host "> `"$Path`" $Arguments"
    $started = Get-Date
    Remove-Item -Force $SetupLog -ErrorAction SilentlyContinue
    $p = [Diagnostics.Process]::Start($psi)
    if (-not $p.WaitForExit($TimeoutS * 1000)) { $p.Kill($true); Fail "$Path $Arguments did not finish within $TimeoutS s" }
    Write-Host "  exit code $($p.ExitCode)"
    if ($p.ExitCode -lt 0) { Write-CrashInfo $p.ExitCode $started }
    elseif ($p.ExitCode -ne 0) { Write-SetupLog }
    return $p.ExitCode
}
# A negative exit code is an NTSTATUS such as 0xC0000005: print what Windows
# recorded about the crash (faulting module and offset) and the system state.
function Write-CrashInfo([int]$Code, [datetime]$Since) {
    Write-Host ('  crashed: 0x{0:X8}' -f $Code)
    $events = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000, 1001; StartTime = $Since.AddSeconds(-5) } -ErrorAction SilentlyContinue)
    foreach ($e in $events) { Write-Host "  --- event $($e.Id) ($($e.ProviderName)) ---`n$($e.Message)" }
    if (-not $events.Count) { Write-Host '  no Application Error event recorded' }
    Write-SetupLog
    Write-Host "  state after the crash: $(Format-Snapshot (Get-Snapshot $DefaultDir))"
}
function Write-SetupLog {
    if (Test-Path $SetupLog) {
        Write-Host '  --- installer log ---'
        Get-Content $SetupLog -TotalCount 60 | ForEach-Object { Write-Host "  $_" }
    }
}
function Invoke-Setup([string]$Path, [string]$Arguments) { Invoke-Exe $Path $Arguments }
# Run the uninstaller from a copy, as NSIS itself does, but waiting for it.
function Invoke-Uninstall([string]$Dir, [string]$Arguments = '/S') {
    $copy = Join-Path $WorkDir "un-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory $copy | Out-Null
    Copy-Item (Join-Path $Dir 'uninstall.exe') $copy
    try { return Invoke-Exe (Join-Path $copy 'uninstall.exe') "$Arguments _?=$Dir" }
    finally { Remove-Item -Recurse -Force $copy -ErrorAction SilentlyContinue }
}
function Test-Pipe { return [IO.Directory]::GetFiles('\\.\pipe\') -contains "\\.\pipe\$PipeName" }
# Functions below return arrays; PowerShell unrolls an empty array to
# nothing, so callers wrap them in @() before using .Count (StrictMode).
function Get-AppProcesses([string]$Exe) {
    @(Get-Process -ErrorAction SilentlyContinue | Where-Object { try { $_.Path -eq $Exe } catch { $false } })
}

# ---- system snapshot (design §15.11) --------------------------------------
function Get-Values([string]$Key) {
    if (-not (Test-Path $Key)) { return $null }
    $h = @{}
    $item = Get-Item $Key
    foreach ($n in $item.GetValueNames()) { $h[$n] = $item.GetValue($n) }
    return $h
}
function Get-LnkInfo([string]$Lnk) {
    if (-not (Test-Path $Lnk)) { return $null }
    # Not WScript.Shell's TargetPath: it is ANSI and turns e.g. Chinese
    # folder names into '?'. Shell.Application's ShellLinkObject is Unicode.
    $shell = New-Object -ComObject Shell.Application
    $item = $shell.Namespace((Split-Path $Lnk)).ParseName((Split-Path -Leaf $Lnk))
    $target = if ($item -and $item.IsLink) { $item.GetLink.Path } else { $null }
    $id = if ($item) { $item.ExtendedProperty('System.AppUserModel.ID') } else { $null }
    return [pscustomobject]@{ Target = $target; Aumid = $id }
}
function Get-FirewallRules {
    @(Get-NetFirewallRule -ErrorAction SilentlyContinue | Where-Object { $_.Group -eq $App } | ForEach-Object {
            $appFilter = $_ | Get-NetFirewallApplicationFilter
            $addrFilter = $_ | Get-NetFirewallAddressFilter
            [pscustomobject]@{
                Name    = $_.DisplayName
                Program = $appFilter.Program
                Remote  = (@($addrFilter.RemoteAddress) -join ',')
                Profile = [string]$_.Profile
            }
        })
}
function Get-Files([string]$Dir) {
    if (-not (Test-Path -LiteralPath $Dir)) { return $null }
    $root = (Resolve-Path -LiteralPath $Dir).Path.TrimEnd('\') + '\'
    @(Get-ChildItem -LiteralPath $Dir -Recurse -Force -File | ForEach-Object { $_.FullName.Substring($root.Length) } | Sort-Object)
}
function Get-Snapshot([string]$Dir) {
    $run = Get-Values $RunKey
    [pscustomobject]@{
        App      = Get-Values $AppKey
        Uninst   = Get-Values $UninstKey
        Run      = if ($run) { $run[$App] } else { $null }
        Start    = Get-LnkInfo $StartLnk
        Desktop  = Get-LnkInfo $DesktopLnk
        Firewall = @(Get-FirewallRules)
        Files    = Get-Files $Dir
        Roaming  = Test-Path $DataRoaming
        Local    = Test-Path $DataLocal
    }
}
function Format-Snapshot($S) { $S | ConvertTo-Json -Depth 5 -Compress }

# The full §15.6 state of an installation in $Dir with version $Ver.
function Assert-Installed([string]$Id, [string]$Dir, [string]$Ver) {
    $s = Get-Snapshot $Dir
    $exe = Join-Path $Dir $AppExe
    Write-Host "snapshot: $(Format-Snapshot $s)"
    Check $Id ($null -ne $s.App) "HKLM\Software\$App exists"
    Check $Id ($s.App['InstallDir'] -eq $Dir) "InstallDir = $Dir (is '$($s.App['InstallDir'])')"
    Check $Id ($s.App['Version'] -eq $Ver) "Version = $Ver (is '$($s.App['Version'])')"
    Check $Id ($s.App['InstallerLanguage'] -in 'en-US', 'zh-CN') "InstallerLanguage set (is '$($s.App['InstallerLanguage'])')"
    Check $Id ($null -ne $s.Uninst) 'uninstall entry exists'
    $want = @{
        DisplayName          = $App
        DisplayVersion       = $Ver
        Publisher            = $Publisher
        DisplayIcon          = "$exe,0"
        InstallLocation      = $Dir
        UninstallString      = "`"$Dir\uninstall.exe`""
        QuietUninstallString = "`"$Dir\uninstall.exe`" /S"
        NoModify             = 1
        NoRepair             = 1
    }
    foreach ($k in $want.Keys) { Check $Id ("$($s.Uninst[$k])" -eq "$($want[$k])") "uninstall $k = $($want[$k]) (is '$($s.Uninst[$k])')" }
    Check $Id ([int]$s.Uninst['EstimatedSize'] -gt 0) 'uninstall EstimatedSize > 0'
    Check $Id ($null -ne $s.Start -and $s.Start.Target -eq $exe) "start menu shortcut -> $exe"
    Check $Id ($s.Start.Aumid -eq $Aumid) "start menu shortcut AppUserModelID = $Aumid (is '$($s.Start.Aumid)')"
    Check $Id ($s.Firewall.Count -gt 0) "firewall group '$App' has rules"
    foreach ($r in $s.Firewall) {
        Check $Id ($r.Program -eq $exe) "firewall rule '$($r.Name)' program = $exe (is '$($r.Program)')"
        Check $Id ($r.Remote -eq 'LocalSubnet') "firewall rule '$($r.Name)' remote = LocalSubnet (is '$($r.Remote)')"
        Check $Id ($r.Profile -match 'Private') "firewall rule '$($r.Name)' covers the Private profile (is '$($r.Profile)')"
    }
    Check $Id (($s.Files -join '|') -eq ($ExpectedFiles -join '|')) "install dir holds exactly: $($ExpectedFiles -join ', ') (has: $($s.Files -join ', '))"
    $vi = [Diagnostics.FileVersionInfo]::GetVersionInfo($exe)
    Check $Id ($vi.ProductName -eq $App) 'installed exe is ios-screen-mirror'
    return $s
}
function Assert-Uninstalled([string]$Id, [string]$Dir) {
    $s = Get-Snapshot $Dir
    Write-Host "snapshot: $(Format-Snapshot $s)"
    Check $Id ($null -eq $s.App) "HKLM\Software\$App removed"
    Check $Id ($null -eq $s.Uninst) 'uninstall entry removed'
    Check $Id ($null -eq $s.Start) 'start menu shortcut removed'
    Check $Id ($null -eq $s.Desktop) 'desktop shortcut removed'
    Check $Id ($null -eq $s.Run) 'autostart entry removed'
    Check $Id ($s.Firewall.Count -eq 0) "firewall group '$App' empty (has $($s.Firewall.Count))"
    Check $Id (-not (Test-Path -LiteralPath $Dir)) "install dir $Dir removed"
    return $s
}
function Get-DataHashes {
    $h = @{}
    foreach ($d in $DataRoaming, $DataLocal) {
        Get-ChildItem -Path $d -Filter '*.toml' -File -ErrorAction SilentlyContinue | ForEach-Object { $h[$_.FullName] = (Get-FileHash $_.FullName).Hash }
    }
    return $h
}

try {
    Write-Step "install tests: $Setup"

    # ---- clean start ------------------------------------------------------
    $s = Get-Snapshot $DefaultDir
    if ($s.App -or $s.Uninst -or $s.Files -or $s.Firewall.Count -or $s.Roaming -or $s.Local) {
        Fail "machine is not clean before the install tests: $(Format-Snapshot $s)"
    }

    # ---- "next version" setup, built from the portable payload ------------
    Write-Step 'building the next-version installer'
    $portable = Join-Path $WorkDir 'portable'
    Expand-Archive -Path $Zip -DestinationPath $portable
    $top = Join-Path $portable "$PackageName-$Version"
    $core = ($Version -split '[-+]', 2)[0] -split '\.'
    $Next = '{0}.{1}.{2}-ci.next' -f $core[0], $core[1], ([int]$core[2] + 1)
    & (Join-Path $PSScriptRoot 'package.ps1') -Exe (Join-Path $top $AppExe) -Licenses (Join-Path $top 'LICENSES') `
        -VersionOverride $Next -Release:$Release -OutDir (Join-Path $WorkDir 'next')
    $NextSetup = Join-Path $WorkDir "next/$PackageName-$Next-windows-x64-setup.exe"
    if (-not (Test-Path $NextSetup)) { Fail "next-version installer not built: $NextSetup" }

    # ---- I1 ----------------------------------------------------------------
    Write-Step 'I1 fresh silent install'
    Check 'I1' ((Invoke-Setup $Setup '/S') -eq 0) 'setup /S exits 0'
    $s = Assert-Installed 'I1' $DefaultDir $Version
    Check 'I1' ($null -eq $s.Run) 'no autostart entry by default'
    Check 'I1' ($null -eq $s.Desktop) 'no desktop shortcut by default'
    Check 'I1' (@(Get-AppProcesses (Join-Path $DefaultDir $AppExe)).Count -eq 0) 'program not started by a silent install'
    if ($Release) {
        Check 'I1' (-not (Test-Path $SetupLog)) "release package writes no installer log ($SetupLog)"
    }
    else {
        Check 'I1' ((Test-Path $SetupLog) -and (Select-String -Quiet -SimpleMatch -Path $SetupLog "installed $Version")) "development package logs to $SetupLog"
    }
    Pass 'I1' 'fresh silent install' "$DefaultDir, version $Version, $($s.Firewall.Count) firewall rule(s)"

    # ---- I2 ----------------------------------------------------------------
    Write-Step 'I2 smoke test of the installed exe'
    & (Join-Path $PSScriptRoot 'smoke.ps1') -Exe (Join-Path $DefaultDir $AppExe) -WorkDir (Join-Path $WorkDir 'smoke') -ExpectInstallKind installed
    Pass 'I2' 'smoke test on the installed exe' 'install kind: installed'

    # ---- I4 ----------------------------------------------------------------
    Write-Step 'I4 repair (same version)'
    Remove-Item -Recurse -Force (Join-Path $DefaultDir 'LICENSES')
    Remove-ItemProperty -Path $UninstKey -Name DisplayIcon
    Remove-Item -Force $StartLnk
    Check 'I4' ((Invoke-Setup $Setup '/S') -eq 0) 'setup /S over the same version exits 0'
    $null = Assert-Installed 'I4' $DefaultDir $Version
    Pass 'I4' 'repair' 'LICENSES\, DisplayIcon and the start menu shortcut were rebuilt'

    # ---- I5 ----------------------------------------------------------------
    Write-Step 'I5 upgrade while the program runs'
    $installedExe = Join-Path $DefaultDir $AppExe
    $running = [Diagnostics.Process]::Start($installedExe, '--tray')
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Pipe) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 250 }
    Check 'I5' (Test-Pipe) 'installed program is running (IPC pipe up)'
    $data = Get-DataHashes
    Check 'I5' ($data.Count -gt 0) 'user data exists before the upgrade'
    Check 'I5' ((Invoke-Setup $NextSetup '/S') -eq 0) "next-version setup ($Next) /S exits 0"
    Check 'I5' ($running.WaitForExit(10000)) 'running program has exited'
    Check 'I5' ($running.ExitCode -eq 0) "running program exited cleanly over IPC (exit code $($running.ExitCode); 1 = terminated)"
    $s = Assert-Installed 'I5' $DefaultDir $Next
    Check 'I5' (-not (Test-Path (Join-Path $DefaultDir '.backup'))) 'no .backup\ left behind'
    $after = Get-DataHashes
    foreach ($k in $data.Keys) { Check 'I5' ($after[$k] -eq $data[$k]) "user data file unchanged: $k" }
    Pass 'I5' 'upgrade while running' "$Version -> $Next; program closed over IPC; $($data.Count) data file(s) unchanged"

    # ---- I6 ----------------------------------------------------------------
    Write-Step 'I6 silent downgrade is refused'
    $before = Format-Snapshot (Get-Snapshot $DefaultDir)
    Check 'I6' ((Invoke-Setup $Setup '/S') -eq 3) 'older setup /S exits 3'
    Check 'I6' ((Format-Snapshot (Get-Snapshot $DefaultDir)) -eq $before) 'system unchanged'
    Pass 'I6' 'silent downgrade refused' 'exit code 3, nothing changed'

    # ---- I7 ----------------------------------------------------------------
    Write-Step 'I7 downgrade with /ALLOWDOWNGRADE'
    Check 'I7' ((Invoke-Setup $Setup '/S /ALLOWDOWNGRADE') -eq 0) 'older setup /S /ALLOWDOWNGRADE exits 0'
    $null = Assert-Installed 'I7' $DefaultDir $Version
    Pass 'I7' 'downgrade with /ALLOWDOWNGRADE' "$Next -> $Version"

    # ---- I8 ----------------------------------------------------------------
    Write-Step 'I8 silent uninstall keeps user data'
    Check 'I8' ((Invoke-Uninstall $DefaultDir '/S') -eq 0) 'uninstall.exe /S exits 0'
    $s = Assert-Uninstalled 'I8' $DefaultDir
    Check 'I8' ($s.Roaming -or $s.Local) 'user data kept'
    Pass 'I8' 'silent uninstall' 'all §15.11 changes gone except user data'

    # ---- I3 ----------------------------------------------------------------
    Write-Step 'I3 options and a custom directory with spaces and Chinese characters'
    Check 'I3' ((Invoke-Setup $Setup "/S /AUTOSTART=1 /DESKTOPSHORTCUT=1 /D=$CustomDir") -eq 0) 'setup /S /AUTOSTART=1 /DESKTOPSHORTCUT=1 /D=... exits 0'
    $s = Assert-Installed 'I3' $CustomDir $Version
    $customExe = Join-Path $CustomDir $AppExe
    Check 'I3' ($s.Run -eq "`"$customExe`" --tray") "autostart = `"$customExe`" --tray (is '$($s.Run)')"
    Check 'I3' ($null -ne $s.Desktop -and $s.Desktop.Target -eq $customExe) "desktop shortcut -> $customExe"
    Check 'I3' ((Invoke-Uninstall $CustomDir '/S') -eq 0) 'uninstall.exe /S exits 0'
    $null = Assert-Uninstalled 'I3' $CustomDir
    Pass 'I3' 'options and custom directory' "$CustomDir; autostart and desktop shortcut created and removed"

    # ---- I9 ----------------------------------------------------------------
    Write-Step 'I9 uninstall with /PURGE'
    Check 'I9' ((Invoke-Setup $Setup '/S') -eq 0) 'setup /S exits 0'
    Check 'I9' ((Test-Path $DataRoaming) -or (Test-Path $DataLocal)) 'user data present before the purge'
    Check 'I9' ((Invoke-Uninstall $DefaultDir '/S /PURGE') -eq 0) 'uninstall.exe /S /PURGE exits 0'
    $s = Assert-Uninstalled 'I9' $DefaultDir
    Check 'I9' (-not $s.Roaming -and -not $s.Local) 'user data removed'
    Pass 'I9' 'uninstall with /PURGE' 'user data removed too'

    # ---- I10 ---------------------------------------------------------------
    Write-Step 'I10 portable: firewall add, cleanup --purge'
    $have = @(Get-Files $top)
    $want = @($AppExe, 'LICENSES\fdk-aac-NOTICE.txt', 'LICENSES\playfair-GPL-3.0.txt', 'LICENSES\rust-dependencies.txt', 'README.txt' | Sort-Object)
    Check 'I10' (($have -join '|') -eq ($want -join '|')) "zip holds $PackageName-$Version\{$($want -join ', ')} (has: $($have -join ', '))"
    $portableExe = Join-Path $top $AppExe
    Check 'I10' ((Invoke-Exe $portableExe '--firewall add') -eq 0) '--firewall add exits 0'
    $rules = @(Get-FirewallRules)
    Check 'I10' ($rules.Count -gt 0 -and @($rules | Where-Object { $_.Program -ne $portableExe }).Count -eq 0) 'firewall rules point to the portable exe'
    Set-ItemProperty -Path $RunKey -Name $App -Value "`"$portableExe`" --tray"
    New-Item -ItemType Directory -Force $DataRoaming | Out-Null
    Check 'I10' ((Invoke-Exe $portableExe '--cleanup --purge') -eq 0) '--cleanup --purge exits 0'
    $s = Get-Snapshot $DefaultDir
    Check 'I10' ($s.Firewall.Count -eq 0) 'firewall rules removed'
    Check 'I10' ($null -eq $s.Run) 'autostart entry removed'
    Check 'I10' (-not $s.Roaming -and -not $s.Local) 'user data removed'
    Pass 'I10' 'portable cleanup' 'rules added, then rules, autostart and user data removed'

    # ---- I11 ---------------------------------------------------------------
    Write-Step 'I11 uninstall removes rules a portable copy added'
    Check 'I11' ((Invoke-Setup $Setup '/S') -eq 0) 'setup /S exits 0'
    Check 'I11' ((Invoke-Exe $portableExe '--firewall add') -eq 0) 'portable --firewall add exits 0'
    Check 'I11' (@(Get-FirewallRules | Where-Object { $_.Program -eq $portableExe }).Count -gt 0) 'portable rules present'
    Check 'I11' ((Invoke-Uninstall $DefaultDir '/S /PURGE') -eq 0) 'uninstall.exe /S /PURGE exits 0'
    $null = Assert-Uninstalled 'I11' $DefaultDir
    Pass 'I11' 'uninstall removes portable rules' "firewall group '$App' empty"

    Write-Host ''
    Write-Host 'install tests passed'
}
finally {
    foreach ($d in $DefaultDir, $CustomDir) { Get-AppProcesses (Join-Path $d $AppExe) | ForEach-Object { try { $_.Kill($true) } catch { } } }
    $md = @('### Install tests', '', '| | Case | Result | Detail |', '| --- | --- | --- | --- |')
    foreach ($r in $results) {
        $state = if ($r.State -eq 'ok') { 'ok' } else { '**FAIL**' }
        $md += "| $($r.Id) | $($r.Name -replace '\|', '/') | $state | $($r.Detail -replace '\|', '/') |"
    }
    Add-Summary ($md -join "`n")
}
