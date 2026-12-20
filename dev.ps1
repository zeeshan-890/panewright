# Builds the quick test version of Karkhana and starts it. Takes seconds, not minutes.
# Usage: .\dev.ps1 [folder to open]
param([string]$Folder)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    npm --prefix ui run build
    if ($LASTEXITCODE) { throw 'The window did not build.' }
    cargo build -p kk-app --features custom-protocol
    if ($LASTEXITCODE) { throw 'The app did not build. If it is still running, quit it from the tray first.' }
    $exe = Join-Path $PSScriptRoot 'target\debug\karkhana.exe'
    if ($Folder) { Start-Process $exe -ArgumentList "`"$((Resolve-Path $Folder).Path)`"" }
    else { Start-Process $exe }
} finally { Pop-Location }
