# OpenChroma verification gate: formatting, lints, tests, release build.
# Usage: pwsh -File scripts/verify.ps1 [-Quick]   (-Quick skips the release build)
param([switch]$Quick)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$failed = @()
function Step($name, [scriptblock]$cmd) {
    $start = Get-Date
    $out = & $cmd 2>&1
    $ok = $LASTEXITCODE -eq 0
    $secs = [int]((Get-Date) - $start).TotalSeconds
    if ($ok) { Write-Host "PASS $name (${secs}s)" }
    else {
        Write-Host "FAIL $name (${secs}s)"
        $out | Select-String -Pattern '^(error|warning)|FAILED|panicked|Diff in' | Select-Object -First 25 | ForEach-Object { Write-Host "  $_" }
        $script:failed += $name
    }
}
Step 'fmt' { cargo fmt --all -- --check }
Step 'clippy' { cargo clippy --workspace --all-targets --all-features --locked -- -D warnings }
Step 'test' { cargo test --workspace --locked }
# ADR-022 item 7: core, engine, agent, setup and tools contain no network code; only the studio's
# opt-in community client may connect.
function NoNetwork {
    $pattern = 'WinHttp|WinINet|Wininet|Win32_Networking|std::net|TcpStream|UdpSocket|TcpListener|WSAStartup|URLDownloadToFile|URLOpenStream|\breqwest\b|\bureq\b|\bhyper::|\bsocket2\b'
    $hits = Get-ChildItem core, engine, agent, setup, tools -Recurse -Include *.rs, Cargo.toml -File |
        Select-String -Pattern $pattern
    $hits | ForEach-Object { Write-Output "error: network API in $($_.Path | Resolve-Path -Relative):$($_.LineNumber): $($_.Line.Trim())" }
    $loaded = foreach ($name in 'openchroma-engine', 'openchroma-agent') {
        foreach ($proc in Get-Process $name -ErrorAction SilentlyContinue) {
            try { $mods = $proc.Modules.ModuleName } catch { continue }  # elevated: not readable
            $mods | Where-Object { $_ -match '^(winhttp|wininet)\.dll$' } | ForEach-Object { "error: $name loads $_" }
        }
    }
    $loaded | ForEach-Object { Write-Output $_ }
    $global:LASTEXITCODE = [int](($hits.Count + @($loaded).Count) -gt 0)
}
Step 'no-network' { NoNetwork }
if (-not $Quick) { Step 'release build' { cargo build --workspace --release --locked } }
if ($failed.Count) { Write-Host "VERDICT: FAIL ($($failed -join ', '))"; exit 1 }
Write-Host 'VERDICT: PASS'
