# Builds the release binaries and stages a portable ZIP in dist/ from product files only.
param([switch]$NoBuild)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $NoBuild) { cargo build --workspace --release --locked; if ($LASTEXITCODE) { exit $LASTEXITCODE } }
$name = "OpenChroma-$version-win64"
$stage = Join-Path $root "dist\$name"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory $stage | Out-Null
Copy-Item target\release\OpenChroma.exe, target\release\openchroma-engine.exe, target\release\openchroma-agent.exe, README.md, CHANGELOG.md, LICENSE $stage
# The engine embeds the PawnIO SMBus module (LGPL-2.1): ship its licence and source note.
$lic = New-Item -ItemType Directory (Join-Path $stage 'licenses\pawnio-modules')
Copy-Item vendor\pawnio-modules\COPYING, vendor\pawnio-modules\README.txt $lic
$zip = Join-Path $root "dist\$name.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path "$stage\*" -DestinationPath $zip
Remove-Item $stage -Recurse -Force
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash
"{0} {1:N0} bytes sha256={2}" -f $zip, (Get-Item $zip).Length, $hash
