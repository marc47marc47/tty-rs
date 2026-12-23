$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$archivePath = Join-Path $projectRoot 'tmp/putty-0.85.tar.gz'
$expectedHash = '13fd4db2936d03b73812a7bcc2a658e4dd29cc776a56c3670a7fc6f1a0ee8af8'
New-Item -ItemType Directory -Force (Join-Path $projectRoot 'tmp') | Out-Null
if (-not (Test-Path -LiteralPath $archivePath)) {
    Invoke-WebRequest -Uri 'https://the.earth.li/~sgtatham/putty/0.85/putty-0.85.tar.gz' -OutFile $archivePath
}
$actualHash = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualHash -ne $expectedHash) { throw 'PuTTY 0.85 source archive checksum mismatch.' }
$referenceRoot = Join-Path $projectRoot 'tmp/putty-0.85'
if (-not (Test-Path -LiteralPath $referenceRoot)) {
    & tar -xzf $archivePath -C (Join-Path $projectRoot 'tmp')
    if ($LASTEXITCODE -ne 0) { throw 'Source extraction failed.' }
}
$sources = @(Get-ChildItem -LiteralPath $referenceRoot -Recurse -File | Where-Object { $_.Extension -in '.c', '.h' })
$sourceLines = ($sources | ForEach-Object { [IO.File]::ReadAllLines($_.FullName).Length } | Measure-Object -Sum).Sum
$selectedFiles = @('terminal/terminal.c', 'ldisc.c', 'settings.c', 'windows/window.c', 'windows/serial.c', 'unix/serial.c', 'pscp.c', 'psftp.c')
$inventory = [ordered]@{
    version = '0.85'
    source_url = 'https://the.earth.li/~sgtatham/putty/0.85/putty-0.85.tar.gz'
    sha256 = $actualHash
    source_file_count = $sources.Count
    source_line_count = $sourceLines
    selected_files = @($selectedFiles | ForEach-Object {
        [ordered]@{ file = $_; lines = [IO.File]::ReadAllLines((Join-Path $referenceRoot $_)).Length }
    })
}
$outputPath = Join-Path $projectRoot 'tmp/putty-0.85-inventory.json'
$inventory | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $outputPath -Encoding utf8
Write-Host "Verified PuTTY 0.85: $($sources.Count) C/header files, $sourceLines lines. Inventory: $outputPath"
