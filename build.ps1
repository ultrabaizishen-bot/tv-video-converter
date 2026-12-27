# 构建脚本：准备 ffmpeg 资源 → cargo build --release → 输出单文件 exe
# 用法：powershell -ExecutionPolicy Bypass -File build.ps1

param(
    [string]$Proxy = "http://127.0.0.1:17890",
    [switch]$SkipFfmpeg
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$assets = Join-Path $root 'assets\ffmpeg'

# 依赖下载走本地代理（国内直连 crates.io / github 不稳定时）
if ($Proxy -and (Test-NetConnection 127.0.0.1 -Port 17890 -InformationLevel Quiet -WarningAction SilentlyContinue)) {
    $env:CARGO_HTTP_PROXY = $Proxy
    $env:HTTPS_PROXY = $Proxy
    Write-Host "使用代理 $Proxy"
}

if (-not $SkipFfmpeg) {
    $zipAsset = Join-Path $root 'assets\ffmpeg.zip'
    if (-not (Test-Path $zipAsset)) {
        Write-Host '下载 ffmpeg shared 构建（内嵌进 exe）…'
        New-Item -ItemType Directory -Path (Join-Path $root 'assets') -Force | Out-Null
        $url = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl-shared.zip'
        $curlArgs = @('-L', '--retry', '3', '--retry-delay', '2', '-o', $zipAsset, $url)
        if ($Proxy) { $curlArgs = @('-L', '--proxy', $Proxy, '--retry', '3', '--retry-delay', '2', '-o', $zipAsset, $url) }
        & curl.exe @curlArgs
    }
}

$zipAsset = Join-Path $root 'assets\ffmpeg.zip'
if (Test-Path $zipAsset) {
    $mb = [math]::Round((Get-Item $zipAsset).Length / 1MB, 1)
    Write-Host "ffmpeg 压缩包：$mb MB（运行期解压到 %LOCALAPPDATA%\TVVideoPro\runtime）"
}

Write-Host 'cargo build --release …'
Push-Location $root
try {
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build 失败（exit $LASTEXITCODE）" }
}
finally {
    Pop-Location
}

$exe = Join-Path $root 'target\release\TVVideoPro.exe'
if (-not (Test-Path $exe)) { throw "未找到构建产物：$exe" }
Copy-Item $exe (Join-Path $root 'TVVideoPro.exe') -Force
$sizeMb = [math]::Round((Get-Item (Join-Path $root 'TVVideoPro.exe')).Length / 1MB, 1)
Write-Host "完成：$root\TVVideoPro.exe（$sizeMb MB）"
