# 在发布机（需联网）收集与内嵌 FFmpeg 对应的源码与构建材料。
# 注意：本脚本生成可追溯的源码获取包与构建脚本快照；正式对外发布前仍应由发布者核验
# 所有静态/动态依赖的实际源码归档或符合 GPLv3 第 6 条的书面要约，并取得法律确认。
param(
    [string]$OutputDir = (Join-Path $PSScriptRoot '..\dist\corresponding-source')
)

$ErrorActionPreference = 'Stop'
$tag = 'autobuild-2026-12-27-12-42'
$buildCommit = 'a205323295fe2ab7b3b7c459c73cd5b025fdce48'
$ffmpegCommit = '4bb39122545d627f11db62ff3fb503c1d27218aa'
$zipSha = '456480c93c09a14de3c9a86667347eed992e5bb795bf40325f0b5555edf0e248'
$assetUrl = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/$tag/ffmpeg-N-130976-g4bb3912254-win64-gpl-shared.zip"

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$stage = Join-Path $OutputDir ("stage-" + $buildCommit.Substring(0, 12))
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

# 1. 精确的 FFmpeg-Builds 构建脚本快照（Dockerfile / ffbuild 脚本固定了所有依赖版本与校验值）。
$btbnTar = Join-Path $stage 'ffbuild-scripts.tar.gz'
& curl.exe -L --fail --retry 3 -o $btbnTar "https://codeload.github.com/FFmpeg-Builds/FFmpeg-Builds/tar.gz/$buildCommit"
if ($LASTEXITCODE -ne 0) { throw "下载构建脚本快照失败（exit $LASTEXITCODE）" }

# 2. 精确的 FFmpeg 源码快照。
$ffTar = Join-Path $stage 'ffmpeg-source.tar.gz'
& curl.exe -L --fail --retry 3 -o $ffTar "https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/$ffmpegCommit"
if ($LASTEXITCODE -ne 0) { throw "下载 FFmpeg 源码快照失败（exit $LASTEXITCODE）" }

# 3. 完整二进制包快照（用于核对构建环境版本信息）。
$binZip = Join-Path $stage 'ffmpeg-win64-gpl-shared.zip'
& curl.exe -L --fail --retry 3 -o $binZip $assetUrl
if ($LASTEXITCODE -ne 0) { throw "下载二进制包失败（exit $LASTEXITCODE）" }
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $binZip).Hash.ToLowerInvariant()
if ($actual -ne $zipSha) { throw "二进制包 SHA-256 不符：$actual" }

$manifest = [ordered]@{
    generatedAtUtc = (Get-Date).ToUniversalTime().ToString('o')
    releaseTag = $tag
    buildScriptCommit = $buildCommit
    ffmpegSourceCommit = $ffmpegCommit
    binaryZipSha256 = $zipSha
    license = 'GPL-3.0 (详见 licenses/GPL-3.0.txt 与包内 LICENSE.txt)'
    note = 'FFmpeg-Builds 脚本通过 ffbuild 配置固定第三方库版本与 SHA-256。发布者需按 GPLv3 第 6 条提供全部对应依赖源码或有效书面要约。'
}
$manifest | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 (Join-Path $stage 'corresponding-source-manifest.json')
Copy-Item (Join-Path $PSScriptRoot '..\licenses\GPL-3.0.txt') (Join-Path $stage 'LICENSE-GPL-3.0.txt') -Force

$archive = Join-Path $OutputDir 'TVVideoPro-3.0.1-FFmpeg-Corresponding-Source-Materials.zip'
if (Test-Path $archive) { Remove-Item -Force $archive }
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $archive -CompressionLevel Optimal
Remove-Item -Recurse -Force $stage
Write-Host "已生成源码材料包：$archive"
