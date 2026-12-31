# Build script (ASCII-only source for Windows PowerShell 5.1 encoding safety).
# Verifies pinned FFmpeg SHA-256 -> cargo build --release --locked -> writes to dist/.
param(
    [string]$Proxy = '',
    [switch]$SkipFfmpeg,
    [switch]$PrepareOnly,
    [switch]$CopyToRoot,
    [string]$OutputDir = (Join-Path $PSScriptRoot 'dist'),
    [string]$SourceArchive = '',
    [switch]$RequireSourceMaterials
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$zipAsset = Join-Path $root 'assets\ffmpeg.zip'
$ffmpegTag = 'autobuild-2026-12-27-12-42'
$ffmpegAssetName = 'ffmpeg-N-130976-g4bb3912254-win64-gpl-shared.zip'
$ffmpegUrl = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/$ffmpegTag/$ffmpegAssetName"
$ffmpegSha256 = '456480c93c09a14de3c9a86667347eed992e5bb795bf40325f0b5555edf0e248'

function Test-ExpectedZip([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $false }
    $len = (Get-Item -LiteralPath $Path).Length
    if ($len -ne 95042611) { return $false }
    return ((Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant() -eq $ffmpegSha256)
}

if ($Proxy) {
    $env:CARGO_HTTP_PROXY = $Proxy
    $env:HTTP_PROXY = $Proxy
    $env:HTTPS_PROXY = $Proxy
    Write-Host "Using explicit proxy: $Proxy"
}

if (-not $SkipFfmpeg -and -not (Test-ExpectedZip $zipAsset)) {
    Write-Host 'Downloading pinned FFmpeg shared build (SHA-256 verified)...'
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'assets') | Out-Null
    $tmpZip = Join-Path $root ("assets\ffmpeg.zip.download-" + $PID + '.tmp')
    if (Test-Path -LiteralPath $tmpZip) { Remove-Item -LiteralPath $tmpZip -Force }

    $curlArgs = @('-L', '--fail', '--retry', '3', '--retry-delay', '2', '--connect-timeout', '30', '--max-time', '1800', '-o', $tmpZip)
    if ($Proxy) { $curlArgs += @('--proxy', $Proxy) }
    $curlArgs += $ffmpegUrl

    try {
        & curl.exe @curlArgs
        if ($LASTEXITCODE -ne 0) { throw "curl download failed (exit $LASTEXITCODE)" }
        if (-not (Test-ExpectedZip $tmpZip)) {
            $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $tmpZip).Hash.ToLowerInvariant()
            throw "Downloaded SHA-256 mismatch. Expected $ffmpegSha256, got $got (existing cache was not overwritten)"
        }
        Move-Item -LiteralPath $tmpZip -Destination $zipAsset -Force
    }
    finally {
        if (Test-Path -LiteralPath $tmpZip) { Remove-Item -LiteralPath $tmpZip -Force -ErrorAction SilentlyContinue }
    }
}

if (-not (Test-ExpectedZip $zipAsset)) {
    throw 'A valid assets/ffmpeg.zip matching the pinned SHA-256 is required (even with -SkipFfmpeg).'
}
$zipMb = [math]::Round((Get-Item -LiteralPath $zipAsset).Length / 1MB, 2)
Write-Host "FFmpeg archive verified: $zipMb MB"

if ($PrepareOnly) { return }

if ($SourceArchive -and -not (Test-Path -LiteralPath $SourceArchive -PathType Leaf)) { throw "Source archive not found: $SourceArchive" }
if ($RequireSourceMaterials -and -not $SourceArchive) {
    $preDir = $OutputDir
    $preSrc = @(Get-ChildItem -LiteralPath $preDir -Filter '*Corresponding-Source*.zip' -File -ErrorAction SilentlyContinue)
    if ($preSrc.Count -eq 0) { throw 'Release mode requires -SourceArchive or a Corresponding-Source zip in OutputDir before compiling.' }
}

Write-Host 'cargo build --release --locked ...'
Push-Location $root
try {
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }
}
finally {
    Pop-Location
}

$builtExe = Join-Path $root 'target\release\TVVideoPro.exe'
if (-not (Test-Path -LiteralPath $builtExe -PathType Leaf)) { throw "Built binary not found: $builtExe" }

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$outFull = (Resolve-Path -LiteralPath $OutputDir).Path
$destExe = Join-Path $outFull 'TVVideoPro.exe'
Copy-Item -LiteralPath $builtExe -Destination $destExe -Force
if ($CopyToRoot) { Copy-Item -LiteralPath $builtExe -Destination (Join-Path $root 'TVVideoPro.exe') -Force }

$licDir = Join-Path $outFull 'licenses'
New-Item -ItemType Directory -Force -Path $licDir | Out-Null
Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $licDir 'LICENSE-MIT.txt') -Force
Copy-Item -LiteralPath (Join-Path $root 'licenses\GPL-3.0.txt') -Destination (Join-Path $licDir 'GPL-3.0.txt') -Force
Copy-Item -LiteralPath (Join-Path $root 'licenses\GPL-3.0.txt') -Destination (Join-Path $licDir 'FFmpeg-LICENSE.txt') -Force
Copy-Item -LiteralPath (Join-Path $root 'THIRD_PARTY_NOTICES.md') -Destination (Join-Path $outFull 'THIRD_PARTY_NOTICES.md') -Force

if ($SourceArchive) {
    if (-not (Test-Path -LiteralPath $SourceArchive -PathType Leaf)) { throw "Source archive not found: $SourceArchive" }
    Copy-Item -LiteralPath $SourceArchive -Destination $outFull -Force
}

$sourceFiles = Get-ChildItem -LiteralPath $outFull -Filter '*Corresponding-Source*.zip' -File -ErrorAction SilentlyContinue
if ($RequireSourceMaterials -and -not $sourceFiles) {
    throw 'Release mode requires a Corresponding-Source archive. Run scripts/collect_corresponding_source.ps1 first or pass -SourceArchive.'
}
if (-not $sourceFiles) {
    Write-Warning 'Corresponding-Source archive is not bundled. Verify GPLv3 source obligations and legal review before public distribution.'
}

# Optional helper for machines whose WebView2 registration points to a broken runtime folder.
$helperLines = @(
    '@echo off',
    'setlocal',
    'if "%WEBVIEW2_DIR%"=="" set "WEBVIEW2_DIR=C:\Windows\System32\Microsoft-Edge-WebView"',
    'set "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER=%WEBVIEW2_DIR%"',
    'start "" "%~dp0TVVideoPro.exe"'
)
$helperLines | Set-Content -Encoding ASCII (Join-Path $outFull 'start_with_system_webview2.cmd')

$hashLines = @()
Get-ChildItem -LiteralPath $outFull -File | Where-Object { $_.Name -ne 'SHA256SUMS.txt' } | Sort-Object Name | ForEach-Object {
    $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant()
    $hashLines += "$h  $($_.Name)"
}
$hashPath = Join-Path $outFull 'SHA256SUMS.txt'
$hashText = (($hashLines -join "`n") + "`n")
[System.IO.File]::WriteAllText($hashPath, $hashText, (New-Object System.Text.ASCIIEncoding($false)))

$sizeMb = [math]::Round((Get-Item -LiteralPath $destExe).Length / 1MB, 2)
Write-Host "Build complete: $destExe ($sizeMb MB)"
Write-Host "Hashes and license notices written to: $outFull"
