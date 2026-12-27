# 视频转码器（TVVideoPro） v2.0.0

单文件 Windows 桌面应用：把 4K / HDR 影片批量转成老电视能播的 1080p MP4。界面按 Google Material Design 3 规范实现（药丸状分段按钮、色调面料、状态层、减少动效适配）。

双击 `TVVideoPro.exe` 即可运行，无需安装 Python。

> v1 是 PowerShell + ffmpeg 的脚本工具，已归档到 [legacy/](legacy/) 目录，仅作历史留存。

## 功能

- 分辨率 / 码率 / 帧率 三组推荐挡位，覆盖「电视播放」到「塞进小 U 盘」的常见需求
- 自动识别 HDR10 / HLG，转 SDR 时做色调映射（libplacebo BT.2390），失败自动回退兼容模式
- 音频统一转 AAC 立体声 48 kHz（老电视不解 DTS / TrueHD / 多声道）
- 可选输出目录，留空则与源文件同目录
- 实时进度、运行日志、转完自动校验输出参数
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
python -m venv venv
venv\Scripts\pip install pywebview pyinstaller
venv\Scripts\pyinstaller --noconfirm --clean --onefile --windowed --name TVVideoPro --add-data "ui;ui" app.py
```

产物在 `dist\TVVideoPro.exe`（约 13 MB）。

自检（无界面）：`TVVideoPro.exe --selftest`，会在 `%TEMP%\tvvideopro_selftest.json` 写入 ffmpeg 检测结果与界面资源状态。

## 常见问题

| 现象 | 处理 |
| --- | --- |
| 顶部提示找不到 ffmpeg | 把 ffmpeg.exe / ffprobe.exe 放到 exe 同目录，或加入 PATH 后重启 |
| 电视识别不到 U 盘 | U 盘格式化为 FAT32；FAT16 在部分机型识别不到；单文件别超 4 GB |
| 画面发灰发暗 | HDR 片源未映射，日志里会显示是否走了色调映射；若自动回退请在日志确认 |
| 有画面没声音 | 源文件本身无音轨（文件列表会标「无音轨」），或音轨异常 |
| 转完提示失败 | 展开「运行日志」看最后一行 ffmpeg 错误，常见为磁盘空间不足或源文件损坏 |
