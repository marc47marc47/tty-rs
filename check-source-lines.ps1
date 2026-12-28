$ErrorActionPreference = 'Stop'
$sources = @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'src') -Filter '*.rs' -File -Recurse)
$sources += @(Get-Item -LiteralPath (Join-Path $PSScriptRoot 'build.rs'), (Join-Path $PSScriptRoot 'build_icon.rs'))
$sources += @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'test') -File -Recurse | Where-Object { $_.Extension -in '.py', '.ps1', '.rs', '.sh' })
$sources += @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'assets') -Filter '*.html' -File)
$sources += @(Get-ChildItem -LiteralPath $PSScriptRoot -File | Where-Object { $_.Extension -in '.sh', '.ps1' -or $_.Name -eq 'setenv.app' })
foreach ($source in $sources) {
    $count = [System.IO.File]::ReadAllLines($source.FullName).Length
    if ($count -gt 1000) { throw "$($source.Name) has $count lines; the first-party source limit is 1000." }
}
Write-Host "Source line limit passed ($($sources.Count) first-party source files)."
