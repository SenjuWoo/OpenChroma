# Measures engine, helper and tray agent CPU and RAM (docs/DECISIONS.md ADR-011, ADR-026).
# CPU = process CPU time / (wall time x logical processors), the Task Manager figure.
# Usage: pwsh -File scripts/measure.ps1 -Effect wave -Seconds 60
#        pwsh -File scripts/measure.ps1 -StateDir scripts\fixtures\stress -Effect '' -Seconds 60
# The studio must be closed (it makes the engine publish status at 10 Hz). The engine this
# starts is unprivileged (no memory lighting); afterwards the script stops it, so start
# the normal engine again (sign-in task or the studio).
param(
    [string]$Effect = 'wave',
    [int]$Seconds = 60,
    [Alias('Home')][string]$StateDir = '',
    [string]$Exe = "$PSScriptRoot\..\target\release\openchroma-engine.exe"
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
& $Exe --stop; Start-Sleep -Milliseconds 800
Get-Process openchroma-engine -ErrorAction SilentlyContinue | Stop-Process -Force
$engineArgs = @()
if ($StateDir) {
    # Run from a copy so the engine never writes into the fixture folder.
    $copy = Join-Path ([IO.Path]::GetTempPath()) "openchroma-measure-$PID"
    New-Item -ItemType Directory $copy -Force | Out-Null
    Copy-Item (Join-Path (Resolve-Path $StateDir).Path 'settings.json') $copy -Force
    $engineArgs += '--home', ('"{0}"' -f $copy)
}
if ($Effect) { $engineArgs += '--effect', $Effect }
$engine = if ($engineArgs) { Start-Process $Exe -ArgumentList $engineArgs -PassThru } else { Start-Process $Exe -PassThru }
Start-Sleep -Seconds 5   # warm-up: device open, init, helper start
$cores = [Environment]::ProcessorCount
function Snap {
    Get-Process openchroma-engine, openchroma-agent -ErrorAction SilentlyContinue | ForEach-Object {
        [pscustomobject]@{ Id = $_.Id; Name = $_.ProcessName; Cpu = $_.TotalProcessorTime.TotalSeconds; Ws = $_.WorkingSet64; Private = $_.PrivateMemorySize64 }
    }
}
$a = Snap; $t0 = Get-Date
$peak = @{}
for ($i = 0; $i -lt $Seconds; $i++) {
    Start-Sleep -Seconds 1
    foreach ($p in Snap) { $peak[$p.Id] = [math]::Max([double]$peak[$p.Id], $p.Ws) }
}
$b = Snap; $wall = ((Get-Date) - $t0).TotalSeconds
function Cpu($id) {
    $x = $a | Where-Object Id -eq $id; $y = $b | Where-Object Id -eq $id
    if ($x -and $y) { 100 * ($y.Cpu - $x.Cpu) / ($wall * $cores) } else { 0 }
}
function Sum($procs, [scriptblock]$f) { [double](($procs | ForEach-Object $f | Measure-Object -Sum).Sum) }
$e = $b | Where-Object Id -eq $engine.Id
$helpers = @($b | Where-Object { $_.Name -eq 'openchroma-engine' -and $_.Id -ne $engine.Id })
$agent = @($b | Where-Object Name -eq 'openchroma-agent')
$all = @($b)
$mb = { param($v) [math]::Round($v / 1MB, 1) }
$result = [ordered]@{
    effect = $Effect; state_dir = [bool]$StateDir; seconds = [math]::Round($wall, 1); cores = $cores
    engine_cpu_pct = [math]::Round((Cpu $engine.Id), 3)
    engine_cpu_pct_one_core = [math]::Round((Cpu $engine.Id) * $cores, 2)
    engine_ws_mb = & $mb $e.Ws; engine_peak_ws_mb = & $mb $peak[$engine.Id]; engine_private_mb = & $mb $e.Private
    helpers = $helpers.Count
    helper_cpu_pct = [math]::Round((Sum $helpers { Cpu $_.Id }), 3)
    helper_ws_mb = & $mb (Sum $helpers { $_.Ws })
    helper_peak_ws_mb = & $mb (Sum $helpers { $peak[$_.Id] })
    agent_cpu_pct = if ($agent) { [math]::Round((Sum $agent { Cpu $_.Id }), 3) } else { $null }
    agent_ws_mb = if ($agent) { & $mb (Sum $agent { $_.Ws }) } else { $null }
    agent_private_mb = if ($agent) { & $mb (Sum $agent { $_.Private }) } else { $null }
    total_cpu_pct = [math]::Round((Sum $all { Cpu $_.Id }), 3)
    total_ws_mb = & $mb (Sum $all { $_.Ws })
    total_private_mb = & $mb (Sum $all { $_.Private })
}
& $Exe --stop
$result | ConvertTo-Json -Compress
