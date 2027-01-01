# 视频转码器（TVVideoPro）v3.0.3 · Rust 版

Windows 单文件桌面应用（Rust + wry / WebView2，**内嵌固定版本 FFmpeg**）：把 4K / HDR 等影片批量转成老款电视易播的 **H.264 8bit（yuv420p，BT.709）+ AAC-LC 立体声 48 kHz MP4**。

> 当前 `main` 与 `release/v3.0.3` 分支已推送至 GitHub，版本为 v3.0.3；GitHub Release 仍停留在 v3.0.0（尚未创建 v3.0.3 标签与 Release）。

## 核心功能

- **输出规格**：9 个分辨率预设（4K / 1440p / 1080p / 900p / 720p / 540p / 480p / 360p / 原分辨率）、11 个码率预设（自动质量 + 20/12/8/6/5/4/3/2/1 Mbps + 自定义 0.3–40 Mbps）、6 个帧率预设（原帧率 / 60 / 50 / 30 / 25 / 24 fps）。
- **逐文件修改输出文件名**：每一行都有文件名输入框（固定 `.mp4` 后缀）：
  - 手动改过的名称不会被后续切换挡位覆盖；可单行修改或一键“恢复默认名”。
  - 批次运行中，**仍在排队/探测的文件也允许改名**（后端原子更新输出预留路径）；已开始执行的任务名称自动锁定。
  - 实时预览最终落盘名；显式自定义名优先于自动名，两个自定义名完全相同时明确报错，绝不静默互相覆盖。
- **一位小数进度**：顶部总进度和每个文件的数字进度均显示到小数点后一位（如 `12.3%`），完成经校验并落盘后才显示 `100.0%`。
- **实时剩余时间（ETA）与校准后的测速（v3.0.3）**：
  - 转码开始约 1 秒后显示 `预计剩余 X 分 Y 秒 · 平均速度 Z× 实时 · 已用 …`，每个运行中文件显示 `剩 X 分 Y 秒`，排队任务也有各自剩余时间；结束/停止后显示 `本批总用时 …`。
  - 后端采用 ffmpeg 进度时间戳的 4 秒滑动窗口 + 累计均值混合速率、按当前速率外推实现连续倒计时，并按实际并发数对多文件做 LPT 调度估算；探测中、取消中或速率过期时显示“正在估算”而不伪造数字。
  - “测速推荐并发”改为根据 ffmpeg 进度斜率（丢弃前 1 秒启动/预热）计算持续吞吐并标注“总吞吐”，与长片段实测持续速度误差实测约 0.8%。
- **预计大小实时变化 + 目标容量控码率**：
  - 切换分辨率、码率、自定义码率、帧率、CPU/GPU 或输入参数后，底部总预估体积和**每行预估大小**立即重算。
  - 固定码率模式按视频码率 + 实际音轨状态（无音轨文件计 0 音频码率）+ 封装开销计算；固定码率下改帧率主要影响画质而非体积，界面会明确提示。
  - 自动质量（CRF/CQ）模式显示估算中值与参考区间，不伪装成精确固定码率。
  - 勾选“按单文件目标容量控码率”，输入目标 MB（十进制），软件按每文件时长实时反算视频码率；低于 300 kbps 下限或时长未知时明确标红。
- **HDR 色调映射与真实兼容回退**：
  - 明确识别 PQ（`smpte2084`）与 HLG（`arib-std-b67`）；`原分辨率（src）` 也执行 SDR 色调映射，不再输出“8bit 像素 + PQ 标签”的混合文件。
  - 首选 `libplacebo` BT.2390 并在滤镜内完成 `lanczos` 合并缩放；滤镜/Vulkan 初始化失败自动切换纯软件 `zscale + tonemap` 兼容链。色调映射回退与 GPU→CPU 编码回退分开标识，不再把非编码器故障误报成“GPU 失败”。
  - 无 GPU/Vulkan 也可用软件兼容链完成 BT.709 SDR 输出，所有输出显式写入 BT.709 色彩标签。
- **编码与规格硬校验**：按实际输出宽高、帧率和 VBV 码率查 H.264 Level 表（3.1–5.2），不再把 4K24 错标为 Level 4.0。输出写临时 `.part` 文件，`ffprobe` 断言编码、像素格式、BT.709 标签、实际尺寸、帧率、时长和音轨全部通过后原子改名为正式文件。
- **电视兼容提示与 FAT32 / 磁盘预检**：选择高于 1080p、1080p 高于 30fps 或超 20 Mbps 码率时界面提示部分老电视不支持；开始前检查输出目录可写性、剩余空间与 FAT32 单文件上限。可移动存储在本地空间足够时先本地暂存再分块写入 U 盘，减少 `faststart` 二次搬移开销。
- **自适应并发与测速**：同时转码支持 `自动`（GPU 模式默认 2 路以兼顾批处理吞吐与内存/延迟；CPU 模式按核数选择）或手动 1–4。CPU 模式按并发数分摊 x264 线程；GPU 失败后回退 CPU 时同样受线程预算约束。界面“测速推荐并发”可用首个文件短片段实测并发 1–3 吞吐（不写磁盘输出）。
- **提速档位与流程优化（v3.0.2）**：
  - **加速档位**：`均衡画质`（Lanczos 缩放 + x264 medium）与 `极速优先`（bicubic 缩放 + x264 `faster`）；极速档画质仅轻微下降（实测 SSIM 差约 0.0002–0.0003），CPU 路径提速更明显。
  - **先降帧再缩放**：目标帧率低于源帧率时（如 4K60 转 30fps），先把 `fps` 滤镜放到 `scale` 之前，避免对随后被丢弃的帧做缩放/编码；同时界面在源为高帧率片源时提示改选 30/25/24fps 或 720p 可显著提速。
  - **减少无效处理**：同尺寸且源已是 `yuv420p` / BT.709 时跳过冗余缩放滤镜；源音轨已是 AAC 立体声 48 kHz 时直接 `-c:a copy`（避免二次有损并让体积估算使用真实音频码率）。
  - **AMF 固定码率/目标容量**：CBR 路径关闭预分析 `-preencode false`（实测输出体积/码率不变，耗时略降），并继续保留 HRD/填充与目标容量 8% 码率安全余量。
- **清晰度与音轨细节**：识别旋转元数据后计算缩放尺寸（不再把旋转竖屏缩错方向）；隔行素材自动 `bwdif` 去隔行；排除封面图流并优先默认音轨；只缩不放（低分辨率源选 1080p 不会被强行放大，输出名按实际高度标注）。**字幕流默认不保留**。

### 本版本未包含的功能（请勿与仓库旧简介混淆）

- **一键拷 U 盘**（文件复制到 U 盘并检查空间的一键工具流程）尚未在 v3 恢复；本版已有目标容量反算码率、FAT32/剩余空间预检和可移动盘本地暂存，拷片本身仍需手动复制到 U 盘。
- **拖拽文件到窗口**尚未在 v3 恢复，请使用“添加文件 / 文件夹”按钮。
- **内嵌/外挂字幕烧录**尚未恢复，字幕默认丢弃。

## 安全、进程回收与日志

- IPC 使用固定 6 线程有界队列（队列满立即返回繁忙错误），不再为每次轮询或 `analyze` 无界创建 OS 线程。
- `start` 先同步原子占用批次状态再异步后台探测，`start` 立即返回，前端串行轮询；重复 `start` 会被明确拒绝。
- 所有外部 `ffprobe/ffmpeg` 调用有超时与取消检查，转码另有 600 秒无输出停滞看门狗；stderr 采用有界环形缓冲并做 UTF-8 有损转换，日志游标增量更新。取消或关闭窗口时显式杀进程并由 Windows Job Object（`KILL_ON_JOB_CLOSE`）兜底，未完成任务全部进入终态 `stopped`。
- 严格后端白名单校验分辨率、码率、帧率、并发与自定义码率数值；自定义文件名拒绝 Windows 非法字符、控制字符、设备保留名（CON/NUL/COM1 等）、首尾空格/尾点及超长路径，且不允许越出目标输出目录。
- 界面文件列表使用 DOM API + `textContent` 构建，并设置 CSP，不把文件名拼接进 HTML。

## 首次运行与 FFmpeg 来源

1. 双击 `TVVideoPro.exe`。
2. 首次启动将内嵌 FFmpeg 原子解压到 `%LOCALAPPDATA%\TVVideoPro\runtime\v3.0.3\`（含 `LICENSE.txt` 与 SHA-256 校验清单，解压约 200 MB），后续复用；多实例同时首次启动由互斥锁串行处理。运行时会通过校验清单发现文件损坏并重新安装。
3. **默认优先使用内嵌 FFmpeg**（出于安全考虑不再自动执行 exe 旁任何同名 `ffmpeg.exe`）。如需使用自己的构建，必须显式指定**同一目录下成对且含 `libx264`/`aac` 的** `ffmpeg.exe` 与 `ffprobe.exe`：
   - 设置环境变量 `TVVIDEOPRO_EXTERNAL_FFMPEG_DIR=<目录>`，或
   - 启动参数 `--external-ffmpeg-dir <目录>`。
4. 显式目录不可用时启动会报错并退出；内嵌运行时失败时才会回退到 PATH 中同一目录下成对可用的 FFmpeg。窗口显示后硬件编码器在后台试编探测（期间 GPU 按钮暂不可用，CPU 可立即使用）。

### 界面初始化与 WebView2 运行环境说明

- 页面通过 wry `NavigateToString` 加载（URL 为 `about:blank`），Chromium 默认禁止该来源访问 `localStorage`（抛 `SecurityError`）。前端所有偏好读写均使用安全包装（失败仅不记忆偏好），初始化流程整体受 `try/catch` 保护，不会再因存储受限导致预设按钮空白或硬件检测提示卡死。
- **请直接双击 `TVVideoPro.exe` 启动**，默认使用系统注册的 WebView2 Evergreen Runtime 即可。构建脚本不再附带强制指定运行时目录的辅助 `.cmd`。
- **不要把 `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` 指向 `C:\Windows\System32\Microsoft-Edge-WebView`**：该目录是 Edge 浏览器内部组件目录而非完整独立 WebView2 Runtime，本机实测指向它会触发 `WebView2 初始化失败：HRESULT(0x80070002) 系统找不到指定的文件`。
- 若在正常电脑上双击仍出现 WebView2 初始化报错弹窗（如 `0x80070002` 或其他 HRESULT），说明系统 WebView2 注册或安装本身损坏：请从微软官方下载安装/修复最新 **WebView2 Evergreen Runtime**（https://developer.microsoft.com/microsoft-edge/webview2/ ），或清理指向无效目录的 `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` 环境变量后重试。

## 构建

要求：

- Windows 10/11 x64，WebView2 Runtime（Windows 11 与新版 Windows 10 通常已内置；精简/离线 Win10 若缺失，启动会弹窗给出安装说明而非直接闪退）。
- Rust `rust-version = "1.100"`（本仓库在 `1.100.1` 上实测；`rust-toolchain.toml` 使用本机 `stable` 通道，`Cargo.lock` 锁定依赖，构建使用 `--locked`）。
- 构建脚本为**纯 ASCII 源码**，兼容 Windows PowerShell 5.1（不会因无 BOM UTF-8 中文脚本乱码导致解析失败）。

```powershell
# 默认不下载多余代理、不覆盖仓库根目录跟踪的 TVVideoPro.exe，产物写入 dist/
powershell -ExecutionPolicy Bypass -File build.ps1

# 如需指定代理，显式传入（会同时用于 curl 与 cargo）：
powershell -ExecutionPolicy Bypass -File build.ps1 -Proxy "http://127.0.0.1:7890"

# 仅准备并校验 FFmpeg 压缩包，不编译：
powershell -ExecutionPolicy Bypass -File build.ps1 -PrepareOnly
```

构建行为：

- 固定下载上游不可变标签 `autobuild-2026-12-27-12-42` 中的 `ffmpeg-N-130976-g4bb3912254-win64-gpl-shared.zip`，强制校验精确字节数与 **SHA-256 `456480c93c09a14de3c9a86667347eed992e5bb795bf40325f0b5555edf0e248`**；损坏缓存不会被盲目信任，下载先写临时文件、哈希通过后才原子替换。
- 运行 `cargo build --release --locked`，将 `TVVideoPro.exe`、`SHA256SUMS.txt`、`THIRD_PARTY_NOTICES.md` 与 `licenses/` 写入 `dist/`（`-CopyToRoot` 才会额外覆盖根目录 exe）。
- 普通构建未附源码材料包时给出警告；加 `-RequireSourceMaterials`（CI 发布流程使用）时缺少对应源码材料包会直接失败。

## 自检与短样基准

`--selftest` 不只检查文件存在，还会验证 FFmpeg/FFprobe 可运行、核心编码器存在，并真实编码一段带 AAC 音频的 320×180 H.264 MP4 后用 ffprobe 校验；任何一步失败都会写报告并返回**非零退出码**。支持 `--selftest-output <路径>` 指定报告位置。

PowerShell 5.1/7 中可靠等待 GUI 子系统程序结束并取退出码的写法：

```powershell
$report = Join-Path $env:TEMP 'tvp-selftest.json'
& .\dist\TVVideoPro.exe --selftest --selftest-output $report | Out-Null
$LASTEXITCODE   # 正常应为 0；失败为非零
```

`--bench <视频路径>` 默认只在独立临时目录转 **5 秒**样本（`--duration` 可调整），结束后默认清理临时输出，除非显式加 `--keep-output`；不再默认把整片输出写到源视频旁边。JSON 报告写入 `%TEMP%\tvvideopro_bench.json`，全部任务成功时退出码为 0：

```powershell
& .\dist\TVVideoPro.exe --bench "D:\video\sample.mkv" --accel cpu --res 1080 --duration 5 | Out-Null
$LASTEXITCODE
```

## 加速实测说明与边界

在本机 AMD Ryzen 7 6800H（16 逻辑线程）+ Radeon 680M 核显（AMD AMF）上，用真实 **HEVC 3840×2160@60 8-bit SDR、29.7 分钟、1.52 GB** 样本做 8 秒片段端到端基准（含引擎启动、探测、硬校验、落盘与 SSIM 复核）：

- **瓶颈分布**（8 秒 1080p60 输出）：软件解码约占 58%，CPU 缩放（swscale）约 32%，AMF 编码/封装/音频约 10%。常规链路已受 CPU 解码+缩放限制，单路 1080p60 约 2.5–2.9× 实时。
- **v3.0.2 实测提升**（相对 v3.0.1 基线，两次重复内取实测范围）：
  - 1080p60 极速 GPU：约 2.74×（均衡 2.56×，基线约 2.48–2.56×），SSIM 0.9964 vs 0.9966；
  - 1080p30 极速 GPU：约 **3.18×**（旧默认约 2.74×，**+16%**），且帧率转换更一致使 SSIM 从 0.9908 提升到 0.9963；
  - 720p30 GPU：约 **3.18–3.31×**（旧默认约 2.83×，**+12%–17%**）；
  - CPU 1080p30 极速档：约 **2.37×**（旧默认约 1.79×，**+32%**）；CPU 720p30 极速档约 2.93×（旧 2.33×）；
  - 1080p60 固定 8 Mbps GPU：约 2.5×（关闭 AMF 预分析后略快，实际输出码率保持 ~7.5 Mbps）；
  - 4K60 原分辨率 GPU：约 1.45×（受 4K AMF 编码吞吐限制，降帧/降分辨率才是有效提速手段）。
- **GPU 零拷贝 / 硬件缩放探针结论（不采用）**：`d3d11va` 硬解直送 AMF（`-extra_hw_frames 16` 修复帧池后）4K 直编仅 58 fps，慢于软件解码+AMF 的 89 fps；AMF 原生 `vpp_amf` 管线（软件解码→上传 AMF→VPP 缩放→AMF 编码）仅 134 fps（2.24×），慢于当前 174 fps（2.9×）；`scale_d3d11` 在本机 FFmpeg 构建/驱动下持续报纹理创建 `80070057`；`libplacebo` Vulkan 缩放仅 71 fps。以上均已被实测排除，不纳入默认路径。
- 其他已排除负收益项：`-filter_threads`/`scale threads` 调节（无变化）、`zscale`（持平略慢）、AMF `quality=speed`（无变化）、硬解回拷再 CPU 缩放（更慢）、单文件分段并发（实测并发聚合收益仅 ~10%–13%，复杂度不划算）。不同驱动和片源吞吐会不同，可使用界面“测速推荐并发”实测本机。

## 许可证与第三方源码说明

- TVVideoPro 自身的 Rust / JS / HTML / CSS 代码使用 **MIT License**（见根目录 `LICENSE`）。
- 内嵌 FFmpeg 是上游 `FFmpeg-Builds` 的 **`gpl-shared` 构建**，构建配置含 `--enable-gpl --enable-version3`（含 `libx264` 等 GPL 组件），其 `LICENSE.txt` 为 **GPL-3.0**，随发行目录与运行时目录提供，并可在软件界面右下角“许可与源码”弹窗中查看。
- 详细精确提交、资产 SHA-256 与源码材料脚本说明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)：
  - `scripts/collect_corresponding_source.ps1` 收集精确构建脚本快照和 FFmpeg 源码快照并生成可追溯材料包；
  - **公开对外发布前**，发布者仍必须核验是否已提供覆盖全部链接/随附第三方库的对应源码或符合 GPLv3 第 6 条的有效书面要约，并完成法律确认。发布工作流使用 GitHub `release` 环境（可在 GitHub 设置人工审批）作为发布前最后门禁。

## 测试与 CI

```powershell
cargo fmt --all -- --check
cargo test --locked --all-targets -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
node tests/estimator.test.mjs
python scripts/check_osv.py
```

覆盖内容：前后端共享估算向量、文件名校验、Level 宏块表、GPU 固定码率 `k` 单位后缀、测速参数清理、运行时并发原子安装与损坏恢复、恶意 zip 路径拒绝；降帧前置、加速档位（bicubic/faster 与非法档位拒绝）、同尺寸跳过冗余缩放、AAC 直拷条件与 `audio_kbps` 估算一致性；假 FFmpeg 进程测试同名并发、双 start 拒绝、运行/探测取消与 PID 退出、排队改名、回退分类与坏输出硬校验；真实内嵌 FFmpeg 端到端测试覆盖 HDR `src`、合并缩放、无 Vulkan 软件回退、旋转、4K Level 与源文件哈希不变。当前常规测试共 **38 项**（28 库单元 + 1 主程序界面内联 + 8 假进程集成 + 1 真实 FFmpeg），另有 3 项默认忽略的真实大样本测试（全场景矩阵、提速/SSIM 基准、ETA 精度验收）。

另提供默认跳过的真实大样本全场景验收矩阵（不写源目录、自动清理测试临时输出、核对源文件前后 SHA-256 不变）：

```powershell
$env:TVV_TEST_4K_FILE = 'C:\path\to\your-4k-sample.mp4'
cargo test --locked --test real_sample_matrix -- --ignored --nocapture --test-threads=1
[Environment]::SetEnvironmentVariable('TVV_TEST_4K_FILE', $null, 'Process')
```

该矩阵包含 GPU/CPU 并发测速、`estimate` 路径探测、GPU 固定 8 Mbps 码率实测、3 任务 2 并发下排队改名、长任务中途取消零残片，以及 **29.7 分钟整片目标容量（如 200 MB）转码**；其中全长用例在本机约需十余分钟，超时预算为 1500 秒。


另提供真实 4K 样本 ETA 预测精度验收（单文件 120s、3 文件 2 并发含排队、目标容量 CBR 各场景，输出自动清理）：

```powershell
$env:TVV_TEST_4K_FILE = 'C:/path/to/your-4k-sample.mp4'
cargo test --locked --test real_sample_eta -- --ignored --nocapture --test-threads=1
[Environment]::SetEnvironmentVariable('TVV_TEST_4K_FILE', $null, 'Process')
```

另提供真实 4K 样本提速与画质（SSIM）基准（每场景 8 秒片段，输出自动清理）：

```powershell
$env:TVV_TEST_4K_FILE = 'C:\path\to\your-4k-sample.mp4'
cargo test --locked --test real_sample_speed -- --ignored --nocapture --test-threads=1
[Environment]::SetEnvironmentVariable('TVV_TEST_4K_FILE', $null, 'Process')
```

`.github/workflows/` 已随仓库推送：`ci.yml` 在推送时执行测试与自检门禁，`release.yml` 在推送与 `Cargo.toml` 版本一致的标签后执行受控发布（Action 引用固定 commit SHA）。

## 目录结构

```text
Cargo.toml / Cargo.lock / rust-toolchain.toml
build.ps1                  # 纯 ASCII PowerShell 5.1 兼容构建脚本（固定 FFmpeg + SHA256 + dist 输出）
THIRD_PARTY_NOTICES.md     # 第三方许可与对应源码说明
licenses/                  # MIT / GPL-3.0 全文
scripts/                   # 对应源码材料收集与 OSV 检查
src/lib.rs                 # 核心库导出与单一版本来源
src/main.rs                # 窗口、WebView、有界 IPC 池、selftest、bench
src/engine.rs              # 批次状态机、原子输出预留（含排队改名）、并发、取消、预检
src/ffmpeg.rs              # 探测、MediaPlan、Level 表、命令构建、硬校验与回退策略
src/proc.rs                # 超时/停滞/取消进程执行器、有界日志、Windows Job Object
src/runtime.rs             # 互斥锁 + SHA256 清单 + 原子安装的内嵌 FFmpeg 管理
src/estimate.rs            # 后端估算纯函数
src/presets.rs             # 分辨率/码率/帧率预设单一来源
ui/                        # index.html / styles.css / shim.js / estimator.js / app.js
tests/                     # 假进程集成测试、真实 FFmpeg 测试、Node 纯函数与共享向量
legacy/                    # v1 / v2 历史归档（不作为当前产品维护）
```
