# 视频转码器（TVVideoPro） v3.0.0 · Rust 版

单文件 Windows 桌面应用：把 4K / HDR 影片批量转成老电视能播的 1080p MP4。Rust + wry（WebView2）实现，界面沿用 Material Design 3 风格，**内嵌 ffmpeg**，开箱即用。

## 与 v2.x（Python 版）的区别

| 项 | v2.1（Python/PyInstaller） | v3.0（Rust/wry） |
| --- | --- | --- |
| 运行时 | 依赖 Python 运行时（打包进 exe） | 纯原生 Rust，无 Python |
| ffmpeg | 需自行安装或放同目录 | **内嵌**，首次运行自动释放 |
| 启动 | 约 3 s（含编码器探测） | 约 1 s + 首次释放 2–3 s |
| GPU 编码 | 可能静默回退 CPU，界面无提示 | **解析 ffmpeg 日志确认真实编码器**，回退时红色横幅 + 行内「CPU 回退」 |
| 挡位 | 4 / 5 / 4 | **9 分辨率 / 11 码率 / 6 帧率** |
| exe 体积 | 13 MB（不含 ffmpeg） | 约 90 MB（含 ffmpeg） |

## 功能

- **分辨率 9 档**：4K / 1440p / 1080p / 900p / 720p / 540p / 480p / 360p / 原分辨率
- **码率 11 档**：自动（CRF）/ 20 / 12 / 8 / 6 / 5 / 4 / 3 / 2 / 1 Mbps / 自定义
- **帧率 6 档**：保持原样 / 60 / 50 / 30 / 25 / 24 fps
- **编码加速**：CPU（体积最准）与 GPU（NVENC → QSV → AMF 自动探测，实编验证）
- **同时转码 1–4**：多文件并行，逐文件显示进度与实际编码器
- HDR10 / HLG 自动色调映射（libplacebo BT.2390），失败自动回退兼容模式
- 音频统一 AAC-LC 立体声 48 kHz（老电视不解 DTS / TrueHD / 多声道）
- 输出目录可选，留空与源文件同目录；底部实时估算体积
- 转完自动校验输出参数（分辨率 / 编码 / 帧率 / 体积）

## GPU 编码怎么验证真的生效

界面每行文件右侧会显示实际编码器徽标：

| 徽标 | 含义 |
| --- | --- |
| `AMF` / `NVENC` / `QSV` | 硬件编码器确实在用（ffmpeg 日志 `-> h264 (h264_amf)` 实证） |
| `CPU` | 当前任务用 libx264 |
| `CPU 回退`（红字） | 首选 GPU 失败，已自动回退，顶部同时弹出红色横幅 |

> 注意：4K HEVC 10bit 的解码本身很吃 CPU（本机实测 25.6 s/分钟素材），任务管理器里 CPU 占用高属正常现象，不代表没用 GPU 编码。判断标准以上面的徽标为准。

## 挡位与体积

体积 ≈ `码率(kbps) × 时长(s) ÷ 8 ÷ 1024`（另加 160 kbps 音频）。

| 场景 | 建议 |
| --- | --- |
| 1080p 电视直接播 | 1080p + 5 Mbps（2 小时约 4.5 GB） |
| 1.87 GB U 盘 | 720p + 2 Mbps（2 小时约 2 GB）或 1080p + 2 Mbps |
| 只减体积保留 4K | 4K / 原分辨率 + 自动（CRF） |

## 首次运行

1. 双击 `TVVideoPro.exe`
2. 首次启动会把内嵌的 ffmpeg 解压到 `%LOCALAPPDATA%\TVVideoPro\runtime\v3.0.0\`（约 190 MB，2–3 秒），之后直接复用
3. 若 exe 同目录放了 `ffmpeg.exe` / `ffprobe.exe`，会优先使用外置版本（方便替换自定义构建）

## 构建

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1
```

脚本会：下载 ffmpeg shared 构建到 `assets/ffmpeg.zip`（已存在则跳过）→ `cargo build --release` → 输出 `TVVideoPro.exe`。

- 依赖：Rust 1.80+（本机 1.100.1）、WebView2 运行时（Win10/11 自带）
- 国内网络：脚本会自动给 cargo 与下载设置 `127.0.0.1:17890` 代理（可用 `-Proxy ""` 关闭）

## 自检

```powershell
TVVideoPro.exe --selftest
```

结果写入 `%TEMP%\tvvideopro_selftest.json`，包含 ffmpeg 来源（`embedded` / `external` / `path`）、探测到的硬件编码器、内联界面资源大小。

## 常见问题

| 现象 | 处理 |
| --- | --- |
| 首次启动卡顿几秒 | 正在解压内嵌 ffmpeg，仅第一次 |
| GPU 徽标显示「CPU 回退」 | 硬件编码器初始化失败，日志里有 ffmpeg 原始错误；可改用 CPU 挡位 |
| GPU 编码体积比预估大 | 硬件编码器码率控制精度有限（实测偏差可达 ±30%），需要精确体积请用 CPU |
| 画面发灰发暗 | HDR 未正确映射，看日志是否走 libplacebo；若回退请在日志确认 |
| 电视识别不到 U 盘 | U 盘格式化为 FAT32，单文件别超 4 GB |

## 目录结构

```
Cargo.toml            # 依赖与 release 配置（LTO / strip）
build.ps1             # 一键构建
assets/ffmpeg.zip     # 内嵌的 ffmpeg shared 构建（构建期下载）
assets/icon.ico       # 应用图标
src/main.rs           # 窗口、事件循环、IPC、selftest
src/engine.rs         # 并发调度、进度聚合、取消
src/ffmpeg.rs         # 探测、参数构建、进度与编码器解析
src/presets.rs        # 挡位单一数据源
src/runtime.rs        # 内嵌 ffmpeg 解压与定位
ui/index.html|styles.css|app.js|shim.js
```
