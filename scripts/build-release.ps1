#Requires -Version 5.1
<#
.SYNOPSIS
  Builds the Windows release artifacts for Zug Launcher into dist/.

.DESCRIPTION
  1. Builds zug.exe (zug-app) and zug-indexer.exe (zug-index) in release mode.
  2. Packages them with assets/zug.ico into target/release/zug-payload.zip.
  3. Builds zug-setup.exe with that payload embedded (via ZUG_SETUP_PAYLOAD).
  4. Writes the release artifacts to dist/:
       Zug-Setup-v<version>-win64.exe
       Zug-v<version>-win64-portable.zip
       zug.exe and SHA256SUMS.txt for all three downloads

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$workspace = cargo metadata --manifest-path (Join-Path $root 'Cargo.toml') --locked --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Unable to read the locked workspace' }
$version = ($workspace.packages | Where-Object name -eq 'zug-app').version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Missing or invalid zug-app version' }
$releaseDir = Join-Path $root 'target/release'
$distDir = Join-Path $root 'dist'
$payloadZip = Join-Path $releaseDir 'zug-payload.zip'
$zugExe = Join-Path $releaseDir 'zug.exe'
$indexerExe = Join-Path $releaseDir 'zug-indexer.exe'
$iconPath = Join-Path $root 'assets/zug.ico'
$readmePath = Join-Path $root 'README.md'

Set-Location $root

function Invoke-Cargo {
    param([Parameter(Mandatory = $true)][string[]]$CargoArgs)
    & cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo $($CargoArgs -join ' ') failed with exit code $LASTEXITCODE"
    }
}

New-Item -ItemType Directory -Force -Path $distDir | Out-Null

Write-Host 'Building zug.exe and zug-indexer.exe (release)...'
Invoke-Cargo @('build', '--locked', '--release', '-p', 'zug-app')
Invoke-Cargo @('build', '--locked', '--release', '-p', 'zug-index', '--bin', 'zug-indexer')

Write-Host 'Packaging target/release/zug-payload.zip...'
Remove-Item -Force $payloadZip -ErrorAction SilentlyContinue
Compress-Archive -Path @($zugExe, $indexerExe, $iconPath, "LICENSE", "assets/fonts/OFL-*.txt") -DestinationPath $payloadZip -Force

Write-Host 'Building zug-setup.exe with embedded payload...'
$env:ZUG_SETUP_PAYLOAD = (Resolve-Path $payloadZip).Path
Invoke-Cargo @('build', '--locked', '--release', '-p', 'zug-setup')

$setupExe = Join-Path $distDir "Zug-Setup-v$version-win64.exe"
$portableZip = Join-Path $distDir "Zug-v$version-win64-portable.zip"

Write-Host 'Writing dist artifacts...'
Copy-Item (Join-Path $releaseDir 'zug-setup.exe') $setupExe -Force
Remove-Item -Force $portableZip -ErrorAction SilentlyContinue
Compress-Archive -Path @($zugExe, $indexerExe, $iconPath, $readmePath, "LICENSE", "assets/fonts/OFL-*.txt") -DestinationPath $portableZip -Force

Copy-Item $zugExe (Join-Path $distDir 'zug.exe') -Force
$checksumLines = @($setupExe, $portableZip, $zugExe) | ForEach-Object {
    $hash = (Get-FileHash $_ -Algorithm SHA256).Hash.ToLowerInvariant()
    "{0}  {1}" -f $hash, (Split-Path $_ -Leaf)
}
$checksumLines | Set-Content (Join-Path $distDir 'SHA256SUMS.txt') -Encoding ascii

Write-Host "Done. Release artifacts are in $distDir"
