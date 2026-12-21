<#
.SYNOPSIS
  Start-up smoke test of IOS-screen-mirror.exe (ci-design §5.2).

.DESCRIPTION
  Answers one question: does the exe start on a clean Windows machine without
  a GPU, sound card or iPhone, serve its IPC and AirPlay control endpoints,
  and exit cleanly? It does not test mirroring.

  Phase A (default ports)
    S2   unknown argument            -> exit code 2
    S3   tray mode starts            -> named pipe appears within 15 s
    S4   IPC hello                   -> hello_ok
    S5   get_config                  -> config
    S6   list_gpus                   -> gpus (WARP / Basic Render only on runners)
    S7   list_audio_devices          -> audio_devices (empty on runners: "no device" path, §6.3)
    S8   get_status                  -> control port in 7000-7199 (session ports are 0 while idle)
    S9   GET /info over 127.0.0.1 and ::1 -> 200 + binary plist with the identity's pi
    S15  refresh_discovery           -> ok, same name and port, withdrawal logged
    S12  idle sample (warning only, ci-design §11 Q2): CPU time, working set
    S11  second launch               -> exits within 10 s, first instance keeps running
    S13  IPC shutdown                -> process exits 0 within 5 s
  Phase B (port 7000 occupied by this script)
    S10  control port moves up, /info answers there, identity (pi) unchanged
    S13  shutdown again
  Finally
    S14  crash\ empty; no ERROR or panic lines in the logs. Exception, as a
         warning: the settings window failing with "requires opengl 2.0+"
         (no GPU driver on the runner; same on VMs / RDP without one)

  With -ExpectInstallKind, S8 also checks the reported installation kind
  (used by ci/install-test.ps1 on the installed exe, ci-design §7 I2).

  S1 (--version) is not implemented yet in the program (ci-design §3 C2);
  the version is checked from VERSIONINFO by ci/pe-check.ps1 instead.

  Data directories are isolated: APPDATA / LOCALAPPDATA point to a fresh
  folder under -WorkDir for the started processes.

.EXAMPLE
  pwsh ci/smoke.ps1 -Exe target/release/IOS-screen-mirror.exe
#>
param(
    [Parameter(Mandatory)] [string] $Exe,
    [string] $WorkDir = (Join-Path ([IO.Path]::GetTempPath()) "ism-smoke-$PID"),
    # Idle budget (§2); exceeding it is a warning for now.
    [double] $IdleCpuMs = 100,
    [double] $IdleWorkingSetMb = 15,
    # S8 also checks the installation kind when given (ci-design §7 I2).
    [ValidateSet('', 'installed', 'portable')] [string] $ExpectInstallKind = ''
)
. "$PSScriptRoot/common.ps1"

$Exe = (Resolve-Path $Exe).Path
$PipeName = 'ios-screen-mirror-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$IpcTimeoutMs = 10000

if (Test-Path $WorkDir) { Remove-Item -Recurse -Force $WorkDir }
$Roaming = New-Item -ItemType Directory -Force (Join-Path $WorkDir 'appdata')
$Local = New-Item -ItemType Directory -Force (Join-Path $WorkDir 'localappdata')
$DataLocal = Join-Path $Local 'ios-screen-mirror'

$results = [Collections.Generic.List[object]]::new()
function Record([string]$Id, [string]$Name, [string]$State, [string]$Detail) {
    $results.Add([pscustomobject]@{ Id = $Id; Name = $Name; State = $State; Detail = $Detail })
    Write-Host ("[{0,-4}] {1} {2} - {3}" -f $State, $Id, $Name, $Detail)
    if ($State -eq 'warn') { Write-Warn "$Id $Name - $Detail" }
}
function Pass([string]$Id, [string]$Name, [string]$Detail = '') { Record $Id $Name 'ok' $Detail }
function FailStep([string]$Id, [string]$Name, [string]$Detail) { Record $Id $Name 'FAIL' $Detail; Fail "$Id $Name - $Detail" }

# ---- process helpers ----------------------------------------------------
function Start-App([string[]]$Arguments = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe)
    foreach ($a in $Arguments) { $psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false
    $psi.WorkingDirectory = $WorkDir
    $psi.Environment['APPDATA'] = $Roaming.FullName
    $psi.Environment['LOCALAPPDATA'] = $Local.FullName
    $psi.Environment['ISM_LOG'] = 'info'
    return [Diagnostics.Process]::Start($psi)
}

function Stop-All {
    # Main process, a second instance or a settings child started by S11.
    Get-Process | Where-Object { try { $_.Path -eq $Exe } catch { $false } } | ForEach-Object {
        Write-Host "killing leftover process $($_.Id)"
        try { $_.Kill($true) } catch { }
    }
}

# ---- IPC (4-byte LE length + UTF-8 JSON, §8.5) --------------------------
function Wait-Task($Task, [string]$What) {
    if (-not $Task.Wait($IpcTimeoutMs)) { Fail "timed out waiting for $What" }
    # Task<T> has a Result; a plain Task (WriteAsync) may not.
    if ($Task.PSObject.Properties['Result']) { return $Task.Result }
}
function Read-Exact($Stream, [int]$Count) {
    $buf = [byte[]]::new($Count)
    $off = 0
    while ($off -lt $Count) {
        $n = Wait-Task $Stream.ReadAsync($buf, $off, $Count - $off) 'IPC reply'
        if ($n -le 0) { Fail 'IPC pipe closed by the server' }
        $off += $n
    }
    return , $buf
}
function Connect-Ipc([int]$TimeoutMs) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($TimeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        if ($script:App.HasExited) { Fail "process exited during start-up with code $($script:App.ExitCode)" }
        $p = [IO.Pipes.NamedPipeClientStream]::new('.', $PipeName, [IO.Pipes.PipeDirection]::InOut, [IO.Pipes.PipeOptions]::Asynchronous)
        try { $p.Connect(500); return $p } catch { $p.Dispose() }
    }
    Fail "named pipe \\.\pipe\$PipeName did not appear within $($TimeoutMs / 1000) s"
}
function Invoke-Ipc($Pipe, [hashtable]$Request) {
    $body = [Text.Encoding]::UTF8.GetBytes(($Request | ConvertTo-Json -Compress -Depth 20))
    $len = [BitConverter]::GetBytes([uint32]$body.Length)
    # Discard the output: a write task's runtime type may still expose a Result.
    $null = Wait-Task $Pipe.WriteAsync($len, 0, 4) 'IPC write'
    $null = Wait-Task $Pipe.WriteAsync($body, 0, $body.Length) 'IPC write'
    $Pipe.Flush()
    $n = [BitConverter]::ToUInt32((Read-Exact $Pipe 4), 0)
    if ($n -gt 1MB) { Fail "IPC reply too large ($n bytes)" }
    $json = [Text.Encoding]::UTF8.GetString((Read-Exact $Pipe ([int]$n)))
    return $json | ConvertFrom-Json -Depth 50
}
function Expect-Reply($Reply, [string]$Type, [string]$Id, [string]$Name) {
    if ($Reply.type -ne $Type) { FailStep $Id $Name "expected '$Type', got: $($Reply | ConvertTo-Json -Compress -Depth 10)" }
}

# ---- AirPlay control port: GET /info ------------------------------------
function Get-Info([string]$Address, [int]$Port) {
    $client = [Net.Sockets.TcpClient]::new([Net.IPAddress]::Parse($Address).AddressFamily)
    try {
        if (-not $client.ConnectAsync($Address, $Port).Wait(5000)) { Fail "connect to [$Address]:$Port timed out" }
        $s = $client.GetStream()
        $s.ReadTimeout = 5000
        $req = [Text.Encoding]::ASCII.GetBytes("GET /info RTSP/1.0`r`nCSeq: 1`r`n`r`n")
        $s.Write($req, 0, $req.Length)
        # Headers, byte by byte up to the blank line.
        $hdr = [Text.StringBuilder]::new()
        while (-not $hdr.ToString().EndsWith("`r`n`r`n")) {
            $b = $s.ReadByte()
            if ($b -lt 0) { Fail "connection closed while reading /info headers from [$Address]:$Port" }
            [void]$hdr.Append([char]$b)
            if ($hdr.Length -gt 16KB) { Fail '/info headers too long' }
        }
        $head = $hdr.ToString()
        $status = ($head -split "`r`n")[0]
        $len = 0
        if ($head -match '(?im)^content-length:\s*(\d+)') { $len = [int]$Matches[1] }
        $body = if ($len -gt 0) { Read-Exact $s $len } else { [byte[]]::new(0) }
        return [pscustomobject]@{ Status = $status; Body = $body }
    }
    finally { $client.Dispose() }
}
function Test-Info([string]$Id, [int]$Port, [string]$Pi) {
    foreach ($addr in '127.0.0.1', '::1') {
        $r = Get-Info $addr $Port
        if ($r.Status -notmatch '^RTSP/1\.0 200') { FailStep $Id "/info via $addr" "status line '$($r.Status)'" }
        $text = [Text.Encoding]::Latin1.GetString($r.Body)
        if (-not $text.StartsWith('bplist00')) { FailStep $Id "/info via $addr" 'body is not a binary plist' }
        $missing = @('deviceID', 'features', 'name', 'pi', 'pk', 'model' | Where-Object { -not $text.Contains($_) })
        if ($missing.Count) { FailStep $Id "/info via $addr" "keys missing: $($missing -join ', ')" }
        if ($Pi -and -not $text.Contains($Pi)) { FailStep $Id "/info via $addr" "pi from identity.toml ($Pi) not in the reply" }
        Pass $Id "/info via $addr" "port $Port, $($r.Body.Length) bytes"
    }
}
function Get-Pi {
    $f = Join-Path $DataLocal 'identity.toml'
    if (-not (Test-Path $f)) { return $null }
    $m = Select-String -Path $f -Pattern '^\s*pi\s*=\s*"([^"]+)"' | Select-Object -First 1
    if ($m) { return $m.Matches[0].Groups[1].Value }
    return $null
}

function Start-Main([string]$Phase) {
    $script:App = Start-App
    Write-Host "started $Exe (pid $($script:App.Id)) [$Phase]"
    $t = [Diagnostics.Stopwatch]::StartNew()
    $pipe = Connect-Ipc 15000
    Pass 'S3' "tray mode starts [$Phase]" ("pipe after {0:N1} s" -f $t.Elapsed.TotalSeconds)
    $r = Invoke-Ipc $pipe @{ type = 'hello'; protocol_version = 1; app_version = 'ci-smoke' }
    Expect-Reply $r 'hello_ok' 'S4' 'IPC hello'
    Pass 'S4' "IPC hello [$Phase]" "app_version $($r.app_version)"
    return $pipe
}
function Get-Status($Pipe, [string]$Phase) {
    $r = Invoke-Ipc $Pipe @{ type = 'get_status' }
    Expect-Reply $r 'status' 'S8' 'get_status'
    $p = $r.status.ports
    # Idle receiver: only the RTSP control port is bound. Event, timing, video
    # and audio ports are bound during SETUP and report 0 until then.
    if ($p.control -lt 7000 -or $p.control -gt 7199) { FailStep 'S8' 'get_status' "control port $($p.control) outside 7000-7199" }
    $session = @($p.video, $p.event, $p.timing, $p.audio_data, $p.audio_control)
    if (@($session | Where-Object { $_ -ne 0 -and ($_ -lt 7000 -or $_ -gt 7199) }).Count) { FailStep 'S8' 'get_status' "session ports outside 7000-7199: $($p | ConvertTo-Json -Compress)" }
    if ($null -ne $r.status.session) { FailStep 'S8' 'get_status' 'a session is active on an idle receiver' }
    if ($ExpectInstallKind -and $r.status.install_kind -ne $ExpectInstallKind) {
        FailStep 'S8' 'get_status' "install_kind is '$($r.status.install_kind)', expected '$ExpectInstallKind' (§15.10)"
    }
    Pass 'S8' "get_status [$Phase]" ("control {0}, {1}, problems: {2}" -f $p.control, $r.status.install_kind, (($r.status.problems | ForEach-Object { $_ }) -join ', '))
    return $r.status
}
function Stop-Main($Pipe, [string]$Phase) {
    # The main thread posts the `ok` reply to the IPC thread and quits at
    # once, so the process may be gone before the reply is written: a closed
    # pipe is an acceptable answer here, the exit code below is what counts.
    $reply = try { (Invoke-Ipc $Pipe @{ type = 'shutdown' }).type } catch { "(none: $($_.Exception.Message))" }
    $Pipe.Dispose()
    if (-not $script:App.WaitForExit(5000)) { FailStep 'S13' "IPC shutdown [$Phase]" "still running 5 s after shutdown (reply: $reply)" }
    if ($script:App.ExitCode -ne 0) { FailStep 'S13' "IPC shutdown [$Phase]" "exit code $($script:App.ExitCode)" }
    Pass 'S13' "IPC shutdown [$Phase]" "reply $reply, exit code 0"
}

$blocker = $null
try {
    Write-Step "smoke test: $Exe"
    Write-Host "data dirs under $WorkDir"

    # S2 ------------------------------------------------------------------
    $p = Start-App @('--bogus')
    if (-not $p.WaitForExit(10000)) { $p.Kill(); FailStep 'S2' 'unknown argument' 'did not exit within 10 s' }
    if ($p.ExitCode -ne 2) { FailStep 'S2' 'unknown argument' "exit code $($p.ExitCode), want 2" }
    Pass 'S2' 'unknown argument' 'exit code 2'

    # Phase A -------------------------------------------------------------
    $pipe = Start-Main 'A'

    $r = Invoke-Ipc $pipe @{ type = 'get_config' }
    Expect-Reply $r 'config' 'S5' 'get_config'
    Pass 'S5' 'get_config' "device name '$($r.config.device_name)'"

    $r = Invoke-Ipc $pipe @{ type = 'list_gpus' }
    Expect-Reply $r 'gpus' 'S6' 'list_gpus'
    Pass 'S6' 'list_gpus' (($r.list | ConvertTo-Json -Compress -Depth 10) -replace '(.{200}).+', '$1...')

    $r = Invoke-Ipc $pipe @{ type = 'list_audio_devices' }
    Expect-Reply $r 'audio_devices' 'S7' 'list_audio_devices'
    Pass 'S7' 'list_audio_devices' "$(@($r.devices).Count) device(s)"

    $status = Get-Status $pipe 'A'
    $pi = Get-Pi
    if (-not $pi) { FailStep 'S9' 'identity' "no pi in $DataLocal\identity.toml" }
    Test-Info 'S9' $status.ports.control $pi

    $oldSettings = @(Get-CimInstance Win32_Process -Filter "Name = 'IOS-screen-mirror.exe'" | Where-Object { $_.CommandLine -like '*--settings*' } | Select-Object -ExpandProperty ProcessId)
    $r = Invoke-Ipc $pipe @{ type = 'refresh_discovery' }
    Expect-Reply $r 'ok' 'S15' 'refresh discovery'
    $log = Join-Path $DataLocal 'logs/main.log'
    $deadline = [DateTime]::UtcNow.AddSeconds(8)
    do {
        $freshStatus = Invoke-Ipc $pipe @{ type = 'get_status' }
        if ($freshStatus.type -ne 'status') { FailStep 'S15' 'refresh discovery' 'status request failed' }
        if (-not $freshStatus.status.refreshing_discovery) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($freshStatus.status.refreshing_discovery) { FailStep 'S15' 'refresh discovery' 'still refreshing after 8 s' }
    $fresh = Get-Status $pipe 'A refresh'
    if ($fresh.advertised_name -ne $status.advertised_name -or $fresh.ports.control -ne $status.ports.control) {
        FailStep 'S15' 'refresh discovery' 'device name or port changed'
    }
    $withdrawn = @(Select-String -Path $log -Pattern 'mDNS service withdrawn' -ErrorAction SilentlyContinue).Count
    if ($withdrawn -lt 1) { FailStep 'S15' 'refresh discovery' 'no withdrawal completion in main.log' }
    Pass 'S15' 'refresh discovery' "same name and control port; $withdrawn withdrawal(s) logged"

    # S12 idle sample, before anything else wakes the process.
    $script:App.Refresh()
    $cpu0 = $script:App.TotalProcessorTime
    Start-Sleep -Seconds 10
    $script:App.Refresh()
    $cpuMs = ($script:App.TotalProcessorTime - $cpu0).TotalMilliseconds
    $wsMb = [Math]::Round($script:App.WorkingSet64 / 1MB, 1)
    $idle = "CPU {0:N0} ms over 10 s (budget {1}), working set {2} MB (budget {3})" -f $cpuMs, $IdleCpuMs, $wsMb, $IdleWorkingSetMb
    Record 'S12' 'idle sample' $(if ($cpuMs -le $IdleCpuMs -and $wsMb -le $IdleWorkingSetMb) { 'ok' } else { 'warn' }) $idle

    # S11 second launch.
    $second = Start-App
    if (-not $second.WaitForExit(10000)) { $second.Kill(); FailStep 'S11' 'second launch' 'second process still running after 10 s' }
    if ($script:App.HasExited) { FailStep 'S11' 'second launch' "first instance exited (code $($script:App.ExitCode))" }
    Pass 'S11' 'second launch' "second process exited with $($second.ExitCode); first instance alive"

    Stop-Main $pipe 'A'
    Start-Sleep -Milliseconds 300
    $orphans = @(Get-CimInstance Win32_Process -Filter "Name = 'IOS-screen-mirror.exe'" | Where-Object {
        ($_.ExecutablePath -eq $Exe -and $_.CommandLine -like '*--settings*') -or $oldSettings -contains $_.ProcessId
    })
    if ($orphans.Count) { FailStep 'S13' 'settings child exit' "leftover child process(es): $($orphans.ProcessId -join ', ')" }
    Pass 'S13' 'settings child exit' 'settings process exited with main'
    $lastGeneration = @(Select-String -Path $log -Pattern 'mDNS registration requested' | Select-Object -Last 1).Line
    if ($lastGeneration -notmatch 'manual=true') { FailStep 'S15' 'refresh discovery' 'last registration was not manual' }
    Stop-All

    # Phase B: control port 7000 taken --------------------------------------
    $blocker = [Net.Sockets.TcpListener]::new([Net.IPAddress]::IPv6Any, 7000)
    $blocker.Server.DualMode = $true
    $blocker.Start()
    $pipe = Start-Main 'B'
    $status = Get-Status $pipe 'B'
    if ($status.ports.control -eq 7000) { FailStep 'S10' 'port fallback' 'control port is 7000 although it is taken' }
    if ((Get-Pi) -ne $pi) { FailStep 'S10' 'port fallback' 'identity (pi) changed between runs' }
    Test-Info 'S10' $status.ports.control $pi
    Pass 'S10' 'port fallback' "control moved to $($status.ports.control); pi unchanged"
    Stop-Main $pipe 'B'
    $blocker.Stop(); $blocker = $null

    # S14 -------------------------------------------------------------------
    $crash = @(Get-ChildItem -Path (Join-Path $DataLocal 'crash') -File -ErrorAction SilentlyContinue)
    if ($crash.Count) { FailStep 'S14' 'no crash dumps' "found: $($crash.Name -join ', ')" }
    $logs = @(Get-ChildItem -Path (Join-Path $DataLocal 'logs') -Filter '*.log' -File -ErrorAction SilentlyContinue)
    if (-not $logs.Count) { FailStep 'S14' 'logs' "no log files in $DataLocal\logs" }
    $bad = @($logs | Select-String -Pattern '\sERROR\s', 'panicked at' -CaseSensitive)
    # Known limitation, reported as a warning: the settings window (opened by
    # S11) needs OpenGL 2.0+, but machines without a GPU driver (CI runners,
    # many VMs and RDP sessions) only have Windows' OpenGL 1.1. Only this exact
    # failure in the settings log is tolerated; anything else still fails.
    $known = @($bad | Where-Object {
            $_.Filename -like 'settings*.log' -and $_.Line -match 'requires opengl 2\.0\+' -and $_.Line -notmatch 'panicked at'
        })
    $real = @($bad | Where-Object { $known -notcontains $_ })
    if ($real.Count) { FailStep 'S14' 'clean logs' ("{0} bad line(s), first: {1}: {2}" -f $real.Count, $real[0].Filename, $real[0].Line) }
    if ($known.Count) {
        Record 'S14' 'settings window' 'warn' "could not open: OpenGL 2.0+ is not available ($($known.Count) line(s) in settings log)"
    }
    Pass 'S14' 'no crash dumps, clean logs' "$($logs.Count) log file(s): $(($logs.Name) -join ', ')"

    Write-Host ''
    Write-Host 'smoke test passed'
}
finally {
    if ($blocker) { $blocker.Stop() }
    Stop-All
    $md = @('### Smoke test', '', '| | Step | Result | Detail |', '| --- | --- | --- | --- |')
    foreach ($r in $results) {
        $state = switch ($r.State) { 'ok' { 'ok' } 'warn' { 'warning' } default { '**FAIL**' } }
        $md += "| $($r.Id) | $($r.Name) | $state | $($r.Detail -replace '\|', '/') |"
    }
    Add-Summary ($md -join "`n")
    # Keep the logs for the artifact upload on failure (identity.toml is left out).
    $keep = Join-Path $WorkDir 'artifact'
    New-Item -ItemType Directory -Force $keep | Out-Null
    foreach ($sub in 'logs', 'crash') {
        $src = Join-Path $DataLocal $sub
        if (Test-Path $src) { Copy-Item -Recurse -Force $src (Join-Path $keep $sub) }
    }
    if ($env:GITHUB_OUTPUT) { Add-Content -Path $env:GITHUB_OUTPUT -Value "artifact=$keep" -Encoding utf8 }
}
