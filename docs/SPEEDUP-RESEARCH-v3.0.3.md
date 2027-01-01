# 外部提速项目与代码调研报告（2027-01-01，用于 v3.0.3 规划）

调研目标：针对 TVVideoPro 当前“软件 HEVC 4K60 解码 + swscale 缩放 + AMD AMF H.264 编码 + AAC”管线，查找 GitHub / 上游 FFmpeg 是否有可直接用于进一步提速的项目、补丁或参数改进；所有候选均在本机（Ryzen 7 6800H + Radeon 680M，FFmpeg `N-130976-g4bb3912254`）以真实 4K60 样本或官方发布信息核实。

## 1. 结论摘要

- **没有可直接替换且立即可用的开源项目**能安全、显著地替代现有 FFmpeg 管线；主要瓶颈仍是 4K60 HEVC 软件解码与 CPU 缩放（约占 90%）。
- 从 FFmpeg/AMF 上游问题追踪中核实了一条参数层面的改进点：`amfenc.c` 对硬件输入在预分析/旧路径存在逐帧附加帧引用与拷贝，遂在 v3.0.3 将 `-preencode false` 显式用于 AMF CQP 与 CBR 两条路径。但本机 A/B 交替实测 CQP 差异不显著（见第 2 节），因此**不将其宣称为提速项**；CBR 路径保留该项（此前 10 秒实测同码率同体积、略快约 3%–7%，受环境噪声影响）。
- `rigaya/VCEEnc`（MIT 核心许可）是唯一值得后续单独验证的 AMD 专用替代编码前端，但会引入约 81 MB 外部二进制与额外许可/维护负担，本版本**不集成**。
- `scale_d3d11`、Vulkan↔D3D11 互操作、`vpp_amf`、FFmpeg `amfenc` 零拷贝直编在当前构建/驱动下均不可用或更慢，**不纳入默认路径**。

## 2. FFmpeg / AMF 上游代码与问题（已核实）

### 2.1 FFmpeg `libavcodec/amfenc.c` 与 AMF D3D11 输入开销

- 当前 FFmpeg master 的 `amf_submit_frame` 对每个 `hw_surface` 仍调用 `amf_store_attached_frame_ref()`（`av_frame_clone` + `AMF_ASSIGN_PROPERTY_INT64(surface, "av_frame_refN", ptr)`），输出取回时再释放；这是为 AMF 异步/预分析期间保持输入帧存活。
- 当 `pa_enabled`（预分析）开启时，若 D3D11 输入纹理不满足条件（无 `D3D11_BIND_SHADER_RESOURCE`、`ArraySize>1`、固定帧池），会改走 `amf_copy_d3d11_texture()` 做整帧 `CopySubresourceRegion`。BtbN 于 2026-12-23 的提交 `b498a45`（“avcodec/amfenc: copy hardware input frames for pre-analysis”）即对应此类修复。
- 相关来源：
  - `https://github.com/FFmpeg/FFmpeg/blob/master/libavcodec/amfenc.c`
  - FFmpeg Trac #10119：`h264_amf` 接收 D3D11 硬解帧时每帧约 12ms 额外开销（`av_frame_ref` 附加/释放）
  - `https://github.com/GPUOpen-LibrariesAndSDKs/AMF/issues/455`：AMF 预分析需要 `D3D11_BIND_SHADER_RESOURCE`，否则硬件转码卡顿/需拷贝；FFmpeg 默认未给解码帧加该标志
- 本机实测（真实 4K60 样本）：
  - 软件解码 + 1080p 缩放 + AMF CQP（8 秒输出）：`-preencode auto` 中位 3.04s，`-preencode false` 中位 3.07s（3 轮交替，范围 2.94–3.62s，机器负载噪声为主）→ **无显著差异**，输出码率与体积完全一致（2002.3 kbps / 2.13 MB）。
  - `d3d11va` 硬解零拷贝直送 `h264_amf -pix_fmt d3d11`（4K 原分辨率，`-extra_hw_frames 16`）：`preencode auto` 0.79×、`false` 0.87×，均明显慢于软件解码+AMF 4K 的约 1.5× → **零拷贝直编不采用**。
- 落地动作：v3.0.3 在 AMF CQP 与 CBR 两条路径统一显式传 `-preencode false`（避免未来默认策略变化触发预分析拷贝）；不宣称其为 CQP 提速来源。

### 2.2 `scale_d3d11` 与 D3D11/Vulkan 互操作

- `libavfilter/vf_scale_d3d11.c`（2025 MulticoreWare 贡献，FFmpeg-devel 补丁 v1/v2）通过 `ID3D11VideoProcessor` 做 GPU 缩放，输出帧池固定设置 `BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER`。
- 本机实测无论输入来自 D3D11VA 解码帧还是 `hwupload`，都在创建输出纹理时报 `Could not create the texture (0x80070057 / E_INVALIDARG)`，`Failed to configure output pad`。说明该滤镜与 AMD 驱动/当前帧池标志组合不兼容，不是命令行参数可解；需要修改并自行编译 FFmpeg。
- 相关进行中的上游/社区工作：
  - FFmpeg Patchwork PR #25460（2026-10-25）`avfilter/amf: accept AMF surfaces on a D3D11VA or DXVA2 device`
  - FFmpeg PR #25150 / #25453 `avfilter/vf_frc_amf: use the DX11 engine on a DX11 device`、`hwcontext_d3d11va: request feature level 11_1`
  - `https://github.com/vidiko/pelorus/issues/138`（2026-10-08）：指出 Windows 上 FFmpeg 仍缺少 Vulkan↔D3D11/D3D12 硬件帧互通，导致 Vulkan 滤镜（如 `libplacebo`）无法零拷贝交给 AMF/QSV D3D11 编码器
- 结论：在官方构建中不可直接使用；若未来自编译 FFmpeg 可评估给帧池增加 `D3D11_BIND_SHADER_RESOURCE` 并验证 `scale_d3d11`，但属于中型研发项目，本轮不实施。

### 2.3 `libplacebo`（Vulkan）缩放 / `vpp_amf` / 其他滤镜

- `libplacebo=w=1920:h=1080:downscaler=lanczos`（软件解码上传 Vulkan 再下载）：71 fps（1.19×），慢于 swscale Lanczos 的 174 fps（2.9×）。
- 软件解码 → `hwupload`(AMF) → `vpp_amf` → `h264_amf -pix_fmt amf`：134 fps（2.24×），仍慢于现有 174 fps。
- `zscale`（zimg）：2.53×，与 swscale 持平略慢；`-filter_threads` / `scale threads=16`：无变化；AMF `quality=speed`：无变化。
- 结论：以上均不采用。

## 3. GitHub 可直接参考/选用的项目

| 项目 | 许可与规模 | 能力/亮点 | 评估与决定 |
|---|---|---|---|
| **rigaya/VCEEnc**（`https://github.com/rigaya/VCEEnc`） | 核心 MIT（内含 AMD AMF 示例组件等第三方许可文件）；最新 9.27（2026-12-30）；Windows x64 CLI `VCEEncC_9.27_x64.7z` 约 81.4 MB | AMD VCE/VCN 专用 CLI：GPU 解码、OpenCL/AMF VPP 缩放（Lanczos/Spline 等）、AMF 编码、SSIM/PSNR 统计、支持 CQP/CBR 与 H.264/HEVC/AV1；不经过 FFmpeg `amfenc` 的附加帧引用开销 | **本轮不集成**。需要额外分发约 81 MB 二进制与多份第三方许可（FFmpeg/libplacebo/OpenCL/AMF 等），且会绕开现有严格输出硬校验链路；作为后续候选，建议先用其官方 CLI 在本机真实样本上对比 H.264/1080p/30fps 的吞吐与 SSIM，再决定是否值得做可选后端 |
| **rigaya/NVEnc / QSVEnc** | MIT 类许可 | NVIDIA NVENC / Intel QSV 的高效 CLI 管线 | 本机为 AMD 核显，不适用 |
| **FFmpeg 官方 master / BtbN 最新构建** | GPL/LGPL | 已固定为最新 BtbN `N-130976-g4bb3912254`（2026-12-27） | 已是最新上游；`scale_d3d11` 与 AMF 路径仍在演进（见第 2 节），暂无法通过换构建获得提速 |
| **Tdarr / Unmanic / HandBrake / FileFlows** | 各类开源许可 | 批处理编排、队列或转码前端 | 核心仍调用 FFmpeg，不会带来单文件编码提速；本应用已自带并发、队列、ETA 与预检，不引入 |
| **GPUOpen-LibrariesAndSDKs/AMF** | MIT | AMD 官方 AMF 头文件/示例（含 D3D11 零拷贝、VPP 用法） | 可作为将来自研零拷贝后端或修 FFmpeg 补丁的参考资料；直接用需 C++/D3D11 实现与合规处理，本轮不实施 |
| **vidiko/pelorus**（相关 issue） | 开源项目参考 | 提出并跟踪 Vulkan↔D3D11/D3D12 互通补丁 | 属于上游 FFmpeg 大型改动，依赖链长，暂不采用 |

## 4. 对“预测时间不准”的重新测定

- 现有界面原本只有“测速推荐并发”的短片段倍速，**没有实时剩余时间**；且旧测速把进程启动/初始化耗时计入 4 秒窗口，导致显示的持续倍速明显偏低（真实 1080p60 持续约 2.4–2.9×，旧值在部分运行中仅 1.7–2.0×）。
- v3.0.3 改为：
  1. 从 ffmpeg 进度 `out_time` 时间戳序列计算持续斜率，并丢弃前 1 秒启动/预热阶段；界面明确标注“总吞吐”。
  2. 引擎侧新增实时 ETA：4 秒滑动窗口 + 累计均值混合速率、按当前速率外推进度使 ETA 连续递减、按实际并发数对运行/排队任务做 LPT 调度估算；探测中、取消中、速率过期时返回空值而不是猜测。
- 详细实测误差见 `docs/RELEASE-v3.0.3.md`（单文件 120s：25% 进度后误差 0.7%/1.1%/0.2%；3 文件 2 并发含排队 3.0%；CBR 目标容量 50%/75% 进度误差 0.4%/1.3%）。
