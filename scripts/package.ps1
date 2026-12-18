# Builds the release binaries and stages, from product files only:
#   dist\OpenChroma-Setup-<version>.exe   installer (one file; installs to Program Files)
#   dist\OpenChroma-<version>-win64.zip   portable copy
# Older versions' files in dist\ are removed.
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

# Portable ZIP.
$zip = Join-Path $root "dist\$name.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path "$stage\*" -DestinationPath $zip

# Installer payload (format: setup/src/payload.rs), then the setup with it embedded.
$payload = Join-Path $root "target\setup-payload.bin"
$files = Get-ChildItem $stage -Recurse -File | Sort-Object FullName
$out = [IO.File]::Create($payload)
$w = [IO.BinaryWriter]::new($out)
$w.Write([byte[]](0x4F, 0x43, 0x50, 0x4B, 0x47, 0x31, 0, 0))  # OCPKG1\0\0
$w.Write([uint32]$files.Count)
foreach ($f in $files) {
    $rel = [IO.Path]::GetRelativePath($stage, $f.FullName).Replace('\', '/')
    $nameBytes = [Text.Encoding]::UTF8.GetBytes($rel)
    $raw = [IO.File]::ReadAllBytes($f.FullName)
    $ms = [IO.MemoryStream]::new()
    $ds = [IO.Compression.DeflateStream]::new($ms, [IO.Compression.CompressionLevel]::SmallestSize, $true)
    $ds.Write($raw, 0, $raw.Length)
    $ds.Dispose()
    $packed = $ms.ToArray()
    $w.Write([uint16]$nameBytes.Length); $w.Write($nameBytes)
    $w.Write([uint32]$raw.Length); $w.Write([uint32]$packed.Length); $w.Write($packed)
}
$w.Dispose()
$env:OPENCHROMA_PAYLOAD = $payload
try { cargo build -p chroma-setup --release --locked; if ($LASTEXITCODE) { exit $LASTEXITCODE } }
finally { Remove-Item Env:OPENCHROMA_PAYLOAD }
$setup = Join-Path $root "dist\OpenChroma-Setup-$version.exe"
Copy-Item target\release\openchroma-setup.exe $setup -Force
Remove-Item $stage -Recurse -Force

# Only the current version stays in dist\.
Get-ChildItem dist -File | Where-Object {
    ($_.Name -like 'OpenChroma-*-win64.zip' -or $_.Name -like 'OpenChroma-Setup-*.exe') -and
    $_.Name -notin @("$name.zip", "OpenChroma-Setup-$version.exe")
} | Remove-Item -Force

foreach ($file in $setup, $zip) {
    "{0} {1:N0} bytes sha256={2}" -f $file, (Get-Item $file).Length, (Get-FileHash $file -Algorithm SHA256).Hash
}
