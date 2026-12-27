# 构建脚本：生成图标 → PyInstaller 打包单文件 exe
# 用法：powershell -ExecutionPolicy Bypass -File build.ps1

param([string]$Python = "python")

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$src = Join-Path $root 'src'
$venv = Join-Path $root '.venv'
$py = Join-Path $venv 'Scripts\python.exe'

if (-not (Test-Path $py)) {
    Write-Host "创建虚拟环境 $venv"
    & $Python -m venv $venv
}

Write-Host '安装依赖（清华镜像）…'
& $py -m pip install --disable-pip-version-check -q `
    -i https://pypi.tuna.tsinghua.edu.cn/simple `
    "pywebview==5.4" pyinstaller pillow

Write-Host '生成图标…'
& $py (Join-Path $src 'tools\make_icon.py')

Write-Host '打包…'
Push-Location $src
try {
    & (Join-Path $venv 'Scripts\pyinstaller.exe') --noconfirm --clean --onefile --windowed `
        --name TVVideoPro --icon "assets\icon.ico" --add-data "ui;ui" app.py
}
finally {
    Pop-Location
}

Copy-Item (Join-Path $src 'dist\TVVideoPro.exe') (Join-Path $root 'TVVideoPro.exe') -Force
Write-Host "完成：$root\TVVideoPro.exe"
