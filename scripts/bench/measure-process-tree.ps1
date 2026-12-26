param(
    [Parameter(Mandatory = $true)]
    [int]$RootProcessId,
    [int]$SampleSeconds = 10,
    [string]$OutputPath = "build/optimization/process-tree.json"
)

$ErrorActionPreference = "Stop"

function Convert-CreationDate {
    param([object]$Value)
    if ($Value -is [datetime]) {
        return $Value
    }
    return [System.Management.ManagementDateTimeConverter]::ToDateTime([string]$Value)
}

function Get-ProcessTree {
    param(
        [object[]]$Processes,
        [int]$ProcessId
    )

    $root = $Processes | Where-Object { $_.ProcessId -eq $ProcessId } | Select-Object -First 1
    if (-not $root) {
        throw "Root process $ProcessId was not found."
    }

    $selected = @{}
    $pending = [System.Collections.Generic.Queue[object]]::new()
    $pending.Enqueue($root)
    while ($pending.Count -gt 0) {
        $parent = $pending.Dequeue()
        if ($selected.ContainsKey([int]$parent.ProcessId)) {
            continue
        }
        $selected[[int]$parent.ProcessId] = $parent
        $parentCreated = Convert-CreationDate $parent.CreationDate
        foreach ($child in $Processes | Where-Object {
            $_.ParentProcessId -eq $parent.ProcessId -and
            (Convert-CreationDate $_.CreationDate) -ge $parentCreated
        }) {
            $pending.Enqueue($child)
        }
    }
    return @($selected.Values)
}

function Get-Metrics {
    param([object[]]$Processes)

    $rows = foreach ($process in $Processes) {
        [pscustomobject]@{
            name = $process.Name
            process_id = [int]$process.ProcessId
            parent_process_id = [int]$process.ParentProcessId
            working_set_bytes = [uint64]$process.WorkingSetSize
            private_commit_bytes = [uint64]$process.PrivatePageCount
        }
    }
    $groups = foreach ($group in ($rows | Group-Object name | Sort-Object Name)) {
        [pscustomobject]@{
            name = $group.Name
            process_count = $group.Count
            working_set_bytes = [uint64](($group.Group | Measure-Object working_set_bytes -Sum).Sum)
            private_commit_bytes = [uint64](($group.Group | Measure-Object private_commit_bytes -Sum).Sum)
        }
    }
    [pscustomobject]@{
        process_count = @($rows).Count
        working_set_bytes = [uint64](($rows | Measure-Object working_set_bytes -Sum).Sum)
        private_commit_bytes = [uint64](($rows | Measure-Object private_commit_bytes -Sum).Sum)
        by_process = @($groups)
        processes = @($rows | Sort-Object process_id)
    }
}

function Get-CpuSnapshot {
    param([object[]]$Processes)

    $snapshot = @{}
    foreach ($process in $Processes) {
        $runtime = Get-Process -Id ([int]$process.ProcessId) -ErrorAction SilentlyContinue
        if ($runtime -and $null -ne $runtime.CPU) {
            $snapshot[[int]$process.ProcessId] = [pscustomobject]@{
                name = $process.Name
                creation_date = $process.CreationDate
                cpu_seconds = [double]$runtime.CPU
            }
        }
    }
    return $snapshot
}

function Get-CpuDelta {
    param(
        [hashtable]$Initial,
        [hashtable]$Final,
        [int]$DurationSeconds
    )

    $rows = foreach ($processId in $Final.Keys) {
        $before = $Initial[$processId]
        $after = $Final[$processId]
        if ($before -and (Convert-CreationDate $before.creation_date) -eq (Convert-CreationDate $after.creation_date)) {
            [pscustomobject]@{
                name = $after.name
                process_id = [int]$processId
                cpu_seconds = [math]::Max(0, $after.cpu_seconds - $before.cpu_seconds)
            }
        }
    }
    $groups = foreach ($group in ($rows | Group-Object name | Sort-Object Name)) {
        $cpuSeconds = [double](($group.Group | Measure-Object cpu_seconds -Sum).Sum)
        [pscustomobject]@{
            name = $group.Name
            process_count = $group.Count
            cpu_seconds = [math]::Round($cpuSeconds, 4)
            one_core_percent = [math]::Round(($cpuSeconds / $DurationSeconds) * 100, 2)
        }
    }
    [pscustomobject]@{
        available = $true
        duration_seconds = $DurationSeconds
        process_count = @($rows).Count
        cpu_seconds = [math]::Round([double](($rows | Measure-Object cpu_seconds -Sum).Sum), 4)
        one_core_percent = if ($DurationSeconds -gt 0) {
            [math]::Round((([double](($rows | Measure-Object cpu_seconds -Sum).Sum) / $DurationSeconds) * 100), 2)
        } else {
            $null
        }
        by_process = @($groups)
    }
}

if ($SampleSeconds -lt 0) {
    throw "SampleSeconds must be zero or greater."
}

$before = Get-CimInstance Win32_Process -Property Name,ProcessId,ParentProcessId,CreationDate,WorkingSetSize,PrivatePageCount
$tree = Get-ProcessTree -Processes $before -ProcessId $RootProcessId
$initial = Get-Metrics -Processes $tree
$initialCpu = Get-CpuSnapshot -Processes $tree
if ($SampleSeconds -gt 0) {
    Start-Sleep -Seconds $SampleSeconds
    $after = Get-CimInstance Win32_Process -Property Name,ProcessId,ParentProcessId,CreationDate,WorkingSetSize,PrivatePageCount
    $tree = Get-ProcessTree -Processes $after -ProcessId $RootProcessId
    $finalCpu = Get-CpuSnapshot -Processes $tree
    $cpu = Get-CpuDelta -Initial $initialCpu -Final $finalCpu -DurationSeconds $SampleSeconds
} else {
    $cpu = [pscustomobject]@{ available = $false; reason = "SampleSeconds is zero." }
}
$final = Get-Metrics -Processes $tree

$result = [pscustomobject]@{
    schema_version = 1
    measured_at = (Get-Date).ToUniversalTime().ToString("o")
    os = (Get-CimInstance Win32_OperatingSystem).Caption
    root_process_id = $RootProcessId
    sample_seconds = $SampleSeconds
    aggregation_note = "Working-set sums can double-count shared pages. Private commit is not private working set."
    initial = $initial
    final = $final
    cpu = $cpu
}

$destination = Join-Path (Get-Location) $OutputPath
$parentPath = Split-Path -Parent $destination
New-Item -ItemType Directory -Force -Path $parentPath | Out-Null
$result | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 $destination
Write-Output "RESULT WRITTEN: $destination"
Write-Output ("Processes {0} | WS {1:N2} MiB | private commit {2:N2} MiB" -f `
    $final.process_count, ($final.working_set_bytes / 1MB), ($final.private_commit_bytes / 1MB))
