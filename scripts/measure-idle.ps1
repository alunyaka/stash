# Sample an already running process. No window activation or library access.
[CmdletBinding()]
param(
    [ValidateRange(1,3600)] [int] $Seconds = 60,
    [int] $ProcessId = 0
)
$ErrorActionPreference = 'Stop'
if (!$ProcessId) {
    $apps = @(Get-Process | Where-Object { $_.ProcessName -match '^stash(-[0-9.]+-win-x64)?$' })
    if ($apps.Count -ne 1) { throw 'Specify -ProcessId from Task Manager.' }
    $ProcessId = $apps[0].Id
}

function Get-ThreadCounters {
    $counts = @{}
    try {
        $threads = Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Thread -Filter "IDProcess = $ProcessId"
        foreach ($t in $threads) {
            $counts[$t.IDThread] = [long] $t.ContextSwitchesPersec
        }
    } catch {
        Write-Warning 'Thread counters are unavailable. CPU and memory are still measured.'
    }
    return $counts
}

$p = Get-Process -Id $ProcessId
$before = Get-ThreadCounters
$p.Refresh()
$startCpu = $p.TotalProcessorTime
$startPrivate = $p.PrivateMemorySize64
$timer = [Diagnostics.Stopwatch]::StartNew()
Start-Sleep -Seconds $Seconds
$p.Refresh()
if ($p.HasExited) { throw 'Process exited during sampling.' }
$cpu = ($p.TotalProcessorTime - $startCpu).TotalSeconds
$timer.Stop()
$endPrivate = $p.PrivateMemorySize64
$working = $p.WorkingSet64
$after = Get-ThreadCounters
# Switching threads is not equivalent to waking the CPU. Report only
# threads present in both samples, excluding reset or wrapped counters.
$stable = @($before.Keys | Where-Object { $after.ContainsKey($_) -and $after[$_] -ge $before[$_] })
$switches = $null
if ($stable.Count) {
    $switches = 0
    foreach ($threadId in $stable) { $switches += $after[$threadId] - $before[$threadId] }
}
[pscustomobject]@{
    ProcessId = $ProcessId
    ElapsedSeconds = [Math]::Round($timer.Elapsed.TotalSeconds, 2)
    CpuSeconds = [Math]::Round($cpu, 3)
    OneCorePercent = [Math]::Round(100 * $cpu / $timer.Elapsed.TotalSeconds, 2)
    PrivateStartMiB = [Math]::Round($startPrivate / 1MB, 2)
    PrivateEndMiB = [Math]::Round($endPrivate / 1MB, 2)
    WorkingSetEndMiB = [Math]::Round($working / 1MB, 2)
    StableThreads = $stable.Count
    ContextSwitches = $switches
}
