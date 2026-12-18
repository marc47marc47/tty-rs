$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
try {
    & (Join-Path $PSScriptRoot 'check-source-lines.ps1')
    & cargo fmt --check
    if ($LASTEXITCODE -ne 0) { throw 'Formatting check failed.' }
    & cargo test --locked --features webview
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
    & cargo clippy --locked --features webview --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Clippy failed.' }
} finally {
    Pop-Location
}
