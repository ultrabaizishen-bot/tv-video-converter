# Collect traceable source/build materials for the pinned FFmpeg binary package (ASCII-only source).
param(
    [string]$OutputDir = (Join-Path $PSScriptRoot '..\dist\corresponding-source'),
    [string]$BinaryZip = ''
)

$ErrorActionPreference = 'Stop'
$tag = 'autobuild-2026-12-27-12-42'
$buildCommit = 'a205323295fe2ab7b3b7c459c73cd5b025fdce48'
$ffmpegCommit = '4bb39122545d627f11db62ff3fb503c1d27218aa'
$zipSha = '456480c93c09a14de3c9a86667347eed992e5bb795bf40325f0b5555edf0e248'
$assetUrl = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/$tag/ffmpeg-N-130976-g4bb3912254-win64-gpl-shared.zip"

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$stage = Join-Path $OutputDir ("stage-" + $buildCommit.Substring(0, 12))
if (Test-Path -LiteralPath $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

try {
    # 1. Exact FFmpeg-Builds script snapshot (ffbuild scripts pin dependency versions and checksums).
    $btbnTar = Join-Path $stage 'ffbuild-scripts.tar.gz'
    & curl.exe -L --fail --retry 3 --connect-timeout 30 --max-time 900 -o $btbnTar "https://codeload.github.com/FFmpeg-Builds/FFmpeg-Builds/tar.gz/$buildCommit"
    if ($LASTEXITCODE -ne 0) { throw "Failed to download build-script snapshot (exit $LASTEXITCODE)" }

    # 2. Exact FFmpeg source snapshot.
    $ffTar = Join-Path $stage 'ffmpeg-source.tar.gz'
    & curl.exe -L --fail --retry 3 --connect-timeout 30 --max-time 900 -o $ffTar "https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/$ffmpegCommit"
    if ($LASTEXITCODE -ne 0) { throw "Failed to download FFmpeg source snapshot (exit $LASTEXITCODE)" }

    # 3. Reuse local verified binary archive or download the pinned one (for version/config cross-check).
    $binZip = Join-Path $stage 'ffmpeg-win64-gpl-shared.zip'
    if ($BinaryZip -and (Test-Path -LiteralPath $BinaryZip -PathType Leaf)) {
        Copy-Item -LiteralPath $BinaryZip -Destination $binZip -Force
    } else {
        & curl.exe -L --fail --retry 3 --connect-timeout 30 --max-time 1800 -o $binZip $assetUrl
        if ($LASTEXITCODE -ne 0) { throw "Failed to download binary archive (exit $LASTEXITCODE)" }
    }
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $binZip).Hash.ToLowerInvariant()
    if ($actual -ne $zipSha) { throw "Binary archive SHA-256 mismatch: $actual" }

    $manifest = [ordered]@{
        generatedAtUtc = (Get-Date).ToUniversalTime().ToString('o')
        releaseTag = $tag
        buildScriptCommit = $buildCommit
        ffmpegSourceCommit = $ffmpegCommit
        binaryZipSha256 = $zipSha
        license = 'GPL-3.0'
        note = 'The build script snapshot pins third-party versions and hashes via ffbuild. Before public release, provide all corresponding third-party source archives or a valid written offer per GPLv3 section 6, and obtain legal review.'
    }
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 (Join-Path $stage 'corresponding-source-manifest.json')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot '..\licenses\GPL-3.0.txt') -Destination (Join-Path $stage 'LICENSE-GPL-3.0.txt') -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot '..\THIRD_PARTY_NOTICES.md') -Destination (Join-Path $stage 'THIRD_PARTY_NOTICES.md') -Force

    $archive = Join-Path $OutputDir 'TVVideoPro-3.0.2-FFmpeg-Corresponding-Source-Materials.zip'
    if (Test-Path -LiteralPath $archive) { Remove-Item -LiteralPath $archive -Force }
    # Binary zip is used only for hash verification; exclude it from the source archive to save ~90 MB.
    Remove-Item -LiteralPath $binZip -Force
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $archive -CompressionLevel Optimal
    Write-Host "Source materials archive created: $archive"
}
finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue }
}
