param([int]$KeepPid, [ValidateRange(1,86400)][int]$Seconds=60, [string]$OutDir, [switch]$SelfTest)
$ErrorActionPreference = 'Stop'

function Engines($rows, $target) {
    foreach ($row in $rows) {
        if ($row.Name -match "^pid_${target}_luid_(0x[\da-f]+_0x[\da-f]+)_phys_(\d+)_eng_(\d+)_engtype_(.+)$") {
            [pscustomobject]@{
                Adapter=$Matches[1]; Physical=$Matches[2]; Index=$Matches[3]
                Engine=$Matches[4]; Usage=$row.UtilizationPercentage
            }
        }
    }
}

function Sample($proc, $role, $rows, $reason, $time, $elapsed) {
    $id = $proc.Id
    $current = Get-Process -Id $id -ErrorAction SilentlyContinue
    $cpu = $null
    $values = @()
    if (!$current) { $reason = 'exited' }
    elseif ($current.StartTime -ne $proc.StartTime) { $reason = 'reused' }
    else {
        $total = $current.TotalProcessorTime.TotalSeconds
        if ($null -ne $total -and $null -ne $previous[$id]) {
            $cpu = 100 * ($total - $previous[$id]) / ($elapsed - $script:last) / [Environment]::ProcessorCount
        }
        $previous[$id] = $total
        $values = @(Engines $rows $id)
    }
    if (!$values.Count) { $values = @($null) }
    foreach ($value in $values) {
        [pscustomobject]@{
            UTC=$time; Seconds=$elapsed; PID=$id; Role=$role
            Adapter=$value.Adapter; Physical=$value.Physical; Index=$value.Index
            Engine=$value.Engine; Usage=$value.Usage; CPU=$cpu
            Availability=if ($null -ne $value.Usage) {'ok'} else {$reason}
        }
    }
}

if ($SelfTest) {
    $rows = foreach ($item in '12,1,0,42','123,1,0,90','12,2,0,7','12,1,1,8') {
        $p,$a,$i,$v = $item.Split(',')
        [pscustomobject]@{Name="pid_${p}_luid_0x0_0x${a}_phys_0_eng_${i}_engtype_3D"; UtilizationPercentage=[int]$v}
    }
    $data = @(Engines $rows 12)
    $keep3D = ($data | Where-Object { $_.Adapter -eq '0x0_0x1' -and $_.Index -eq 0 }).Usage
    $missing = Engines @() 12
    if ($keep3D -ne 42 -or $null -ne $missing) { throw 'atribuição' }
    if ($data.Count -ne 3 -or $data[1].Usage -ne 7 -or $data[2].Usage -ne 8) { throw 'indices' }
    'OK'
    return
}

if ($KeepPid -le 0 -or !$OutDir) { throw 'Use -KeepPid <int> -Seconds 60 -OutDir <dir>' }
$target = Get-Process -Id $KeepPid
if ($null -eq $target.StartTime) { throw 'Cannot verify target identity' }
$dwm = Get-Process dwm -ErrorAction SilentlyContinue |
    Where-Object SessionId -eq $target.SessionId | Select-Object -First 1
$file = Join-Path $OutDir 'gpu.csv'
New-Item -ItemType Directory -Force $OutDir | Out-Null
if (Test-Path $file) { throw "Already exists: $file" }
$previous = @{}
foreach ($proc in @($target,$dwm)) {
    if ($proc) {
        $null = $proc.StartTime
        $previous[$proc.Id] = $proc.TotalProcessorTime.TotalSeconds
    }
}
$last = 0
$clock = [Diagnostics.Stopwatch]::StartNew()
for ($i=1; $i -le $Seconds; $i++) {
    $wait = 1000*$i - $clock.ElapsedMilliseconds
    if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
    $reason = 'missing'
    try {
        $rows = Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -OperationTimeoutSec 3
    } catch { $rows = @(); $reason = 'unavailable' }
    $time = [datetime]::UtcNow.ToString('o')
    $elapsed = $clock.Elapsed.TotalSeconds
    $sample = @(Sample $target target $rows $reason $time $elapsed)
    if ($dwm) { $sample += @(Sample $dwm dwm $rows $reason $time $elapsed) }
    $sample | Export-Csv $file -Append -NoTypeInformation -Encoding UTF8
    if ($sample[0].Availability -in 'exited','reused') { throw $sample[0].Availability }
    $last = $elapsed
}
