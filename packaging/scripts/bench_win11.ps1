# Reproducible Windows 11 memory benchmark for Vela Browser.
# Measures Private Working Set (PWS) and Private Commit Charge across vela.exe
# and all child msedgewebview2.exe processes.

param(
    [string]$ExePath = "target\release-dist\vela.exe",
    [int]$WaitSeconds = 8
)

if (-not (Test-Path $ExePath)) {
    Write-Error "Executable not found: $ExePath. Build it first with: cargo build -p app --profile release-dist"
    exit 1
}

$sw = [System.Diagnostics.Stopwatch]::StartNew()
$proc = Start-Process -FilePath $ExePath -PassThru
Start-Sleep -Seconds $WaitSeconds

function Get-ProcessTreeIds([int]$RootId) {
    $ids = [System.Collections.Generic.List[int]]::new()
    $queue = [System.Collections.Generic.Queue[int]]::new()
    $queue.Enqueue($RootId)
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
    while ($queue.Count -gt 0) {
        $curr = $queue.Dequeue()
        if (-not $ids.Contains($curr)) {
            $ids.Add($curr)
            foreach ($child in ($all | Where-Object { $_.ParentProcessId -eq $curr })) {
                $queue.Enqueue([int]$child.ProcessId)
            }
        }
    }
    return $ids
}

$treeIds = Get-ProcessTreeIds -RootId $proc.Id
$rows = @()
$totalPws = 0
$totalCommit = 0

foreach ($id in $treeIds) {
    $p = Get-Process -Id $id -ErrorAction SilentlyContinue
    if ($p) {
        $pws = $p.PrivateMemorySize64
        $ws = $p.WorkingSet64
        $totalPws += $ws
        $totalCommit += $pws
        $rows += [PSCustomObject]@{
            PID = $p.Id
            Name = $p.ProcessName
            WorkingSetMiB = [Math]::Round($ws / 1MB, 2)
            PrivateCommitMiB = [Math]::Round($pws / 1MB, 2)
            CPU_s = [Math]::Round($p.CPU, 2)
        }
    }
}

$rows | Format-Table -AutoSize
Write-Output ("Total processes:  {0}" -f $rows.Count)
Write-Output ("Total WS:         {0:N2} MiB" -f ($totalPws / 1MB))
Write-Output ("Total Commit:     {0:N2} MiB" -f ($totalCommit / 1MB))
Write-Output ("Note: Stopping PID {0}" -f $proc.Id)
Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
