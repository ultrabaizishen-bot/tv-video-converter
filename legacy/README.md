# 电视播放转码器（TVVideo）

把 4K / HDR 影片一键转成老款电视能播的 1080p MP4；也可以只压缩体积、保留 4K 片源。

为夏普 LCD-46LX640A 这类 2012 年前后的 1080p 电视写的：它们只认 H.264 8bit + AAC 立体声，不认 H.265、10bit、RMVB、多声道音轨。手工用 ffmpeg 转很容易踩到 HDR 发灰、多声道没声音、体积塞不进 U 盘这些坑，这个工具把这些都处理掉了。

## 功能

- 拖拽文件 / 文件夹，批量排队转换
- 三种输出规格：电视 1080p、省空间 720p、仅压体积保留 4K
- 自动识别 HDR10 / HLG，转 SDR 时做色调映射（libplacebo BT.2390），失败自动回退兼容模式
- 可选硬件加速：自动识别 NVIDIA NVENC / Intel QSV / AMD AMF
- 可选把内嵌字幕烧进画面
- 可填「体积上限 MB」，按片长反算码率，保证塞得进小 U 盘
- 转完自动校验输出（编码、分辨率、音轨），可选一键复制到 U 盘并检查剩余空间

## 依赖

- Windows 10/11 + Windows PowerShell 5.1（系统自带）
- `ffmpeg.exe` / `ffprobe.exe`：放在本目录，或加入系统 PATH

## 使用

1. 双击 `启动.bat`
2. 把视频文件或文件夹拖进窗口
3. 选输出规格 → 点「开始转换」

输出文件与源文件同目录（可在「输出目录」里改），命名为 `原名_1080p.mp4`、`原名_720p.mp4`、`原名_4k.mp4`。

## 三种规格

| 规格 | 分辨率 | 编码 | 典型体积（2 小时） | 适用 |
| --- | --- | --- | --- | --- |
| 夏普电视 1080p | 1920×1080 | H.264 High@4.0 8bit | 3–5 GB | 插电视直接播 |
| 省空间 720p | 1280×720 | H.264 High@4.0 8bit | 1.2–1.8 GB | 2 GB U 盘 / 小屏 |
| 仅压体积（保留 4K） | 原分辨率 | H.265 (HEVC) | 原体积的 40–60% | 只存档，不给老电视 |

## 命令行用法

```powershell
. .\TVVideo.Core.ps1

# 单文件
Invoke-TvConvert -Path 'D:\movie.mkv' -Mode tv1080

# 限体积 + 硬件加速 + 烧字幕
Invoke-TvConvert -Path 'D:\movie.mkv' -Mode tv720 -MaxSizeMB 1800 -Hardware -BurnSubtitles
```

## 为什么老电视要这样转

- 只认 **H.264 8bit（yuv420p）**，H.265/HEVC、10bit 直接提示不支持
- 音频只认 **AAC 双声道**，DTS/TrueHD/5.1 会没声音
- 播放器对 **HDR 无处理**，HDR10 片源直接压会发灰发暗，必须先映射到 BT.709
- U 盘建议 **FAT32**，FAT16 在部分机型上识别不到；单文件不要超过 4 GB

## 体积换算

体积 ≈ 码率 × 时长。例如要塞进 1.8 GB、片长 2 小时：

```
1800 MB × 8 × 1024 / 7200 s ≈ 2048 kbps（含音频 160k）
```

界面里填「体积上限 1800」，工具会自动算码率，不用自己算。

## 常见问题

| 现象 | 处理 |
| --- | --- |
| 电视识别不到 U 盘 | 把 U 盘格式化成 FAT32（本工具不负责格式化） |
| 有画面没声音 | 音轨不是 AAC 双声道，本工具默认已转 |
| 画面发灰、发暗 | HDR 未映射；本工具默认开启，若自动回退请在日志里确认 |
| 字幕不显示 | 勾选「把内嵌字幕烧进画面」，外挂字幕请先内封进容器 |
| 转完电视还是不支持 | 确认输出是 `.mp4`、H.264 High@4.0、AAC 双声道（日志里有校验信息） |

## 技术细节

- 视频：`libx264 -preset medium -crf 21 -profile:v high -level 4.0 -pix_fmt yuv420p`
- HDR→SDR：`libplacebo=tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv`
- 音频：`aac -b:a 160k -ac 2 -ar 48000`
- 容器：MP4 + `+faststart`
