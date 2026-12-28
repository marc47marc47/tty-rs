param([switch]$DebugBuild)
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
try {
    & (Join-Path $PSScriptRoot 'check-source-lines.ps1')
    $buildFlags = @()
    if (-not $DebugBuild) { $buildFlags += '--release' }
    & cargo build --locked --features webview @buildFlags
    if ($LASTEXITCODE -ne 0) { throw "Rust build failed: $LASTEXITCODE" }
    $buildProfile = if ($DebugBuild) { 'debug' } else { 'release' }
    New-Item -ItemType Directory -Force bin | Out-Null
    Copy-Item -LiteralPath "target/$buildProfile/serial-assistant-rust.exe" -Destination 'bin/serial-assistant-rust.exe'
    Copy-Item -LiteralPath "target/$buildProfile/rzsz.exe" -Destination 'bin/rzsz.exe'
    Copy-Item -LiteralPath "target/$buildProfile/tty-rs.exe" -Destination 'tty-rs.exe'
    Write-Host 'Built ./bin/serial-assistant-rust.exe, ./bin/rzsz.exe and ./tty-rs.exe'
} finally {
    Pop-Location
}
