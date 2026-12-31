# 视频转码器（TVVideoPro） v2.1.0

单文件 Windows 桌面应用：把 4K / HDR 影片批量转成老电视能播的 1080p MP4。界面按 Google Material Design 3 规范实现（药丸状分段按钮、色调面料、状态层、减少动效适配）。

双击 `TVVideoPro.exe` 即可运行，无需安装 Python。

> 本目录是已归档的 Python v2 历史代码，仅供查看，不再维护或随 v3 发布。v1 PowerShell 脚本位于上级 [legacy/](../) 目录。

## v2.1.0 更新

- **GPU 硬件编码**：新增「编码加速」挡位，自动探测 NVENC / QuickSync / AMF（按顺序实际试编验证可用性），GPU 模式相比 CPU 约快 1.9 倍
- **多文件并发**：「同时转码 1–4」挡位，默认 2；并发时自动按核心数给每个任务分配 x264 线程，逐文件显示进度
- **图标重绘**：界面 5 个 SVG 统一 24px 栅格与 1.8 线宽；新增 `icon.ico`（多尺寸），同时作为 exe 图标、窗口图标和页面 favicon
- **修复**：添加文件后仍显示「还没有选择文件」——根因是组件 `display` 覆盖了浏览器默认的 `[hidden]{display:none}`；同一问题还导致「自定义码率输入框」和「停止按钮」一直显示，已一并修复

## 功能

- 分辨率 / 码率 / 帧率 三组推荐挡位，覆盖「电视播放」到「塞进小 U 盘」的常见需求
- 自动识别 HDR10 / HLG，转 SDR 时做色调映射（libplacebo BT.2390），失败自动回退兼容模式
- 音频统一转 AAC 立体声 48 kHz（老电视不解 DTS / TrueHD / 多声道）
- 可选输出目录，留空则与源文件同目录
- 实时进度（并发时逐文件显示）、运行日志、转完自动校验输出参数
- 底部实时估算输出体积（按所选码率 × 总时长计算）

## 挡位说明

### 分辨率

| 挡位 | 输出 | 适用 |
| --- | --- | --- |
| 1080p（推荐） | 1920×1080 | 1080p 电视、显示器 |
| 720p | 1280×720 | 2 GB 小 U 盘、低码率省空间 |
| 480p | 854×480 | 极限压缩、只看剧情 |
| 原分辨率 | 仅限制到 1920 宽 | 保留原始清晰度，只压码率 |

### 码率

| 挡位 | 说明 | 2 小时片约 |
| --- | --- | --- |
| 自动（画质优先） | CRF 21（1080p）/ 23（720p 以下），画质优先、体积不可控 | 3–6 GB |
| 8 Mbps | 高码率，动作片、高帧率用 | 7.2 GB |
| 5 Mbps（推荐） | 1080p 通用平衡点 | 4.5 GB |
| 2.5 Mbps | 省空间，720p 更合适 | 2.3 GB |
| 自定义 | 自己填 Mbps（0.5–40） | 按值算 |

体积估算：`码率(kbps) × 时长(s) ÷ 8 ÷ 1024 = MB`（另加 160 kbps 音频）。

### 帧率

保持原样（推荐）/ 30 / 25 / 24 fps。高帧率转低帧率能显著减小体积，60→30 fps 大约省一半码率。

### 编码加速

| 挡位 | 编码器 | 特点 |
| --- | --- | --- |
| CPU（默认） | libx264 medium | 体积最准，ABR 误差 <2%；单任务已用满多核 |
| GPU | NVENC > QSV > AMF（自动选可用） | 速度快，码率控制不精确，**体积可能偏差 ±30%** |

- 程序启动时会对编码器做一次 0.2 秒试编，只有真正可用的才会被选中（例如没装 NVIDIA 驱动时不会误选 NVENC）。
- GPU 编码失败会自动回退到 CPU，并在日志注明。
- 实测本机（Ryzen 7 6800H + Radeon 680M）：4K60 HEVC 10bit → 1080p，CPU 约 69 秒/分钟素材，AMF 约 35 秒（约 2 倍）。

### 同时转码

1 / 2（默认）/ 3 / 4。并发主要受益于「GPU 编码」或「源片为 1080p」的批量任务；4K HEVC 10bit 源受软件解码瓶颈限制，实测 2 路并发约 1.16 倍吞吐。

## 输出

- 命名：`原文件名_分辨率_码率_帧率.mp4`，例如 `01-4K_1080p_5000k_30fps.mp4`
- 容器：MP4 + faststart，编码 H.264 High@4.0/4.2 + AAC-LC 立体声
- 转完自动校验并写入日志：分辨率、编码、帧率、体积

## 依赖

- Windows 10/11（使用系统自带的 WebView2 渲染界面）
- `ffmpeg.exe` / `ffprobe.exe`：放在 exe 同目录，或已加入系统 PATH

程序启动时会自动检测，找不到会在顶部显示红色提示条。

## 从源码运行 / 重新打包

```powershell
# 归档修复后，脚本直接从本目录的 app.py / tools / ui 读取文件（仅历史参考）：
powershell -ExecutionPolicy Bypass -File legacy\python-v2\build.ps1
```

等价的命令（在仓库根目录执行）：

```powershell
Set-Location legacy\python-v2
python -m venv .venv
.venv\Scripts\python.exe -m pip install pywebview==5.4 pyinstaller pillow
.venv\Scripts\python.exe tools\make_icon.py
.venv\Scripts\pyinstaller.exe --noconfirm --clean --onefile --windowed `
    --name TVVideoPro --icon assets\icon.ico --add-data "ui;ui" app.py
```

历史产物位于该归档目录的 `dist\TVVideoPro.exe`。当前主产品请使用根目录 README 的 Rust v3 构建方式。

自检（无界面）：`TVVideoPro.exe --selftest`，结果写入 `%TEMP%\tvvideopro_selftest.json`，包含 ffmpeg 检测、硬件编码器、界面资源状态。

## 常见问题

| 现象 | 处理 |
| --- | --- |
| 顶部提示找不到 ffmpeg | 把 ffmpeg.exe / ffprobe.exe 放到 exe 同目录，或加入 PATH 后重启 |
| GPU 挡位是灰的 | 本机没有可用的硬件 H.264 编码器（启动时会实际试编验证） |
| 开了 GPU 后体积比预估大 | 硬件编码器码率控制精度有限，实测偏差可达 ±30%；需要精确体积请用 CPU |
| 电视识别不到 U 盘 | U 盘格式化为 FAT32；FAT16 在部分机型识别不到；单文件别超 4 GB |
| 画面发灰发暗 | HDR 片源未映射，日志里会显示是否走了色调映射；若自动回退请在日志确认 |
| 有画面没声音 | 源文件本身无音轨（文件列表会标「无音轨」），或音轨异常 |
| 并发没有明显提速 | 4K HEVC 源瓶颈在解码，并发收益有限；1080p 源或 GPU 模式下提速更明显 |

## 版本历史

- **v2.1.0**：GPU 硬件编码、多文件并发（1–4）、图标重绘、修复空状态/自定义码率/停止按钮的 `[hidden]` 失效问题
- **v2.0.0**：改为单文件 exe + Material Design 3 界面（pywebview + ffmpeg）
- **v1.x**：PowerShell 脚本版（已归档到 `legacy/`）
