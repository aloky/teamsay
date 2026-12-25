# Memory and CPU of running programs, all their processes added up. See docs/BENCHMARK.md.
#
#   powershell -ExecutionPolicy Bypass -File measure.ps1
#   powershell -ExecutionPolicy Bypass -File measure.ps1 -Seconds 120 -Programs teamsay,Mumble
#
# Only reads what Windows reports. Leave the programs alone while it runs.
param(
    [string[]]$Programs = @('teamsay', 'ts3client_win64', 'Discord'),
    [ValidateRange(5, 3600)][int]$Seconds = 60
)

# TeamSpeak draws its news page in a process with another name.
$helpers = @{ ts3client_win64 = @('QtWebEngineProcess') }
# From a command line "a,b" arrives as one text.
$Programs = @($Programs | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })

function Get-Program([string]$Name) {
    $main = @(Get-Process -Name $Name -ErrorAction SilentlyContinue)
    $main
    if ($main -and $helpers[$Name]) {
        Get-CimInstance Win32_Process | Where-Object {
            $helpers[$Name] -contains [IO.Path]::GetFileNameWithoutExtension($_.Name) -and $main.Id -contains $_.ParentProcessId
        } | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }
    }
}

# Milliseconds of processor time by process id.
function Get-Cpu($Processes) {
    $all = @{}
    foreach ($p in $Processes) { $all[$p.Id] = $p.TotalProcessorTime.TotalMilliseconds }
    $all
}

$running = @($Programs | Where-Object { Get-Program $_ })
if (-not $running) { Write-Host "None of these is running: $($Programs -join ', ')"; exit 1 }
Write-Host "Measuring $($running -join ', ') for $Seconds seconds..."

$before = @{}; $clock = @{}; $memory = @{}
foreach ($n in $running) {
    $before[$n] = Get-Cpu (Get-Program $n)
    $clock[$n] = [Diagnostics.Stopwatch]::StartNew()
    $memory[$n] = @()
}
$end = (Get-Date).AddSeconds($Seconds)
do {
    Start-Sleep -Seconds ([math]::Min(5, $Seconds))
    $counters = @(Get-CimInstance Win32_PerfRawData_PerfProc_Process)
    foreach ($n in $running) {
        $ids = @(Get-Program $n | ForEach-Object { $_.Id })
        $sum = ($counters | Where-Object { $ids -contains $_.IDProcess } | Measure-Object WorkingSetPrivate -Sum).Sum
        if ($sum) { $memory[$n] += $sum / 1MB }
    }
} while ((Get-Date) -lt $end)

$running | ForEach-Object {
    $n = $_
    $now = @(Get-Program $n)
    $time = $clock[$n].Elapsed.TotalMilliseconds
    $after = Get-Cpu $now
    $used = 0
    foreach ($id in $after.Keys) { if ($before[$n].ContainsKey($id)) { $used += $after[$id] - $before[$n][$id] } }
    [pscustomobject]@{
        Program             = $n
        'Memory, MB'        = [math]::Round(($memory[$n] | Measure-Object -Average).Average, 1)
        'CPU, % of a core'  = [math]::Round(100 * $used / $time, 2)
        Processes           = $now.Count
        Threads             = ($now | ForEach-Object { $_.Threads.Count } | Measure-Object -Sum).Sum
    }
} | Format-Table -AutoSize
