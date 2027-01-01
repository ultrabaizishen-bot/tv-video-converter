<div align="center">

# 📺 TVVideoPro · 视频转码器

**把 4K / HDR 视频转成老电视能播的 H.264 MP4 —— 单文件 Windows 桌面应用，内嵌固定版本 FFmpeg**

<img src="docs/images/title-badges.svg" alt="版本 v3.0.3 · Windows 10/11 x64 · Rust 1.100 · WebView2 · MIT + FFmpeg GPLv3" />

<br/>

<img src="docs/images/app-running.png" alt="TVVideoPro v3.0.3 界面截图：实时剩余时间、0.1% 进度、逐文件命名与加速档位" width="820" />

*实时 ETA · 0.1% 进度 · 逐文件改名 · 目标容量控码率 · 加速档位 · HDR 色调映射 · 硬校验原子落盘*

</div>

## ✨ 核心特性

- **实时剩余时间（v3.0.3）**：约 1 秒后显示 `预计剩余 X 分 Y 秒 · 平均速度 Z× 实时 · 已用 …`，每行也有各自剩余时间；25% 进度后实测误差约 **0.1%–5%**。
- **精确进度与体积预估**：进度精确到 `0.1%`；预计体积随分辨率/码率/帧率/编码器/目标容量实时变化，支持按单文件目标 MB 反算码率。
- **逐文件命名**：每行可单独修改输出文件名（固定 `.mp4`），**排队中也能改名**；自定义名优先于自动名，重名明确报错。
- **老电视兼容输出**：`H.264 8bit (yuv420p) + AAC-LC 立体声 48 kHz · BT.709`；HDR 自动色调映射（`libplacebo` → 软件 `zscale` 回退），只缩不放。
- **硬校验 + 原子落盘**：`.part` 临时文件经 `ffprobe` 断言编码/色彩/尺寸/帧率/时长/音轨全部通过后才改名；取消或失败**零残片**。
- **提速档位**：`均衡`（Lanczos / x264 medium）与 `极速`（bicubic / x264 faster）；先降帧再缩放、AAC 直拷、AMF 硬件编码（失败自动回退 CPU）。
- **稳定与安全**：有界 IPC 线程池、超时/停滞看门狗、取消即杀进程 + Job Object 兜底；内嵌 FFmpeg 固定 SHA-256 校验与原子安装。

## 🖥️ 完成态预览

<div align="center">
<img src="docs/images/app-done.png" alt="TVVideoPro 转码完成状态：本批总用时、平均速度与 100.0% 进度" width="560" />
</div>

*进度仅在输出通过硬校验并原子落盘后才显示 `100.0%`，结束后展示本批总用时与平均速度。*

## 🔄 工作流程

<p align="center"><img src="docs/images/workflow.svg" alt="工作流程：添加文件 → 探测与预检 → 并发转码 → 严格硬校验 → 原子落盘" width="100%" /></p>

## ⚡ 真实 4K 样本实测

<p align="center"><img src="docs/images/benchmark.svg" alt="真实 4K60 HEVC 样本端到端实时倍速对比" width="100%" /></p>

- 片源：真实 `HEVC 3840×2160@60 8-bit`、29.7 分钟 / 1.52 GB（Ryzen 7 6800H + Radeon 680M）。
- 1080p30 极速 GPU 约 **3.18×**、720p30 约 **3.31×**；固定 8 Mbps 实测约 7.3 Mbps；整片 29.7 分钟目标 200 MB 实际 **202.98 MB（+1.49%）**、时长精确匹配。
- 测速推荐并发给出 **2.13×**，与长片段实际持续 **2.11×** 仅差 0.8%；更多数据见 [v3.0.3 发布说明](docs/RELEASE-v3.0.3.md) 与 [GitHub 提速调研](docs/SPEEDUP-RESEARCH-v3.0.3.md)。

## 🚀 快速开始

1. 双击仓库根目录的 `TVVideoPro.exe`（Windows 10/11 x64；首次启动自动解压内嵌 FFmpeg 到 `%LOCALAPPDATA%\TVVideoPro\runtime\v3.0.3\`）。
2. 「添加文件 / 文件夹」→ 选分辨率、码率、帧率、编码器与加速档位 → 可逐行修改输出文件名 → 点击「开始转码」。
3. 进度区实时查看剩余时间、平均速度与每文件进度，完成后到输出目录取片。

> 若双击后无界面或报 WebView2 错误：请安装/修复微软官方 **WebView2 Runtime**；不要将 `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` 指向 `C:\Windows\System32\Microsoft-Edge-WebView`（会触发 `0x80070002`）。

## 🛠️ 构建与测试

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1 -CopyToRoot   # 校验固定 FFmpeg + Release 构建
cargo test --locked --all-targets -- --test-threads=1             # 38 项常规测试
cargo clippy --all-targets --locked -- -D warnings
node tests/estimator.test.mjs; python scripts/check_osv.py
```

- 构建脚本为纯 ASCII、兼容 Windows PowerShell 5.1，输出到 `dist/`（`-CopyToRoot` 同步根目录 exe）。
- 另有 3 项默认忽略的真实样本测试（需设置 `TVV_TEST_4K_FILE`）：`real_sample_matrix`（整片目标容量/并发改名/取消）、`real_sample_speed`（测速+SSIM）、`real_sample_eta`（ETA 精度）。
- 许可：自有代码 **MIT**（[LICENSE](LICENSE)）；内嵌 FFmpeg 为 **GPLv3** 构建，详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 与 `licenses/`。

## ⚠️ 已知边界

- 字幕烧录、拖拽入窗、一键拷 U 盘尚未恢复（字幕默认丢弃；可用目标容量与磁盘/FAT32 预检后手动复制）。
- 4K60 原分辨率受 AMF 编码吞吐限制（约 1.45×）；老电视建议 **1080p/720p + 30fps** 或「极速」档位。
- 片源前段复杂度变化大时，早期 ETA 可能有 ±20%–35% 偏差，随后快速收敛。
