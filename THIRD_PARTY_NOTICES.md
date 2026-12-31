# 第三方组件许可与对应源码说明

TVVideoPro 自身的 Rust、JavaScript、HTML 与 CSS 代码按 MIT 许可证授权（见根目录 `LICENSE`）。

## 随程序内嵌的 FFmpeg 构建

本程序内嵌并在运行时作为**独立子进程**调用 FFmpeg，不将 FFmpeg 库链接进 Rust 可执行文件：

- 上游项目：FFmpeg（https://ffmpeg.org/）与 FFmpeg-Builds（https://github.com/FFmpeg-Builds/FFmpeg-Builds）
- 二进制版本：`N-130976-g4bb3912254`（构建日期标记 `20261227`）
- FFmpeg 源码提交：`4bb39122545d627f11db62ff3fb503c1d27218aa`
- 构建脚本仓库提交：`a205323295fe2ab7b3b7c459c73cd5b025fdce48`
- 不可变构建标签：`autobuild-2026-12-27-12-42`
- 官方资产文件名：`ffmpeg-N-130976-g4bb3912254-win64-gpl-shared.zip`
- 官方资产 SHA-256：`456480c93c09a14de3c9a86667347eed992e5bb795bf40325f0b5555edf0e248`
- 资产下载地址：
  `https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-12-27-12-42/ffmpeg-N-130976-g4bb3912254-win64-gpl-shared.zip`

该构建配置包含 `--enable-gpl`、`--enable-version3` 与 `--enable-libx264`，二进制分发受 **GNU General Public License v3.0**（及其中明确适用的 GPLv3+ 条款）约束。上游包内 `LICENSE.txt`（GPL-3.0 全文）位于 `licenses/GPL-3.0.txt`，在运行时也会释放到 FFmpeg 可执行文件所在目录的 `LICENSE.txt`。

### 主要许可证义务与对应源码获取方式

根据 GPLv3，分发上述目标代码/二进制时必须向接收者提供许可证文本以及对应的源码（Corresponding Source）或符合第 6 条的获取方案。由于 FFmpeg shared 构建的动态库还包含 `libx264`、`libplacebo`、`libzimg`、`libass`、`fontconfig`、`freetype` 等第三方依赖，**仅下载 FFmpeg 单个仓库源码不足以覆盖全部 Corresponding Source**。

仓库提供 `scripts/collect_corresponding_source.ps1`，基于上述精确构建脚本提交（该提交内固定了所有依赖版本与构建参数）拉取并打包上游构建脚本与依赖源码清单，发布流程必须在发布 Release 前生成对应源码归档并一并上传，或在 Release 中提供同等获取的书面要约。

许可完整性的最终法律确认由项目发布者负责；本说明不构成法律意见。

## Rust 依赖

Rust 依赖及其各自许可证由 Cargo.lock 锁定，主要包括 MIT/Apache-2.0 双许可的 `serde`、`serde_json`、`sha2`、`zip`（MIT）等，以及 WebView2 绑定的 Microsoft WebView2 SDK 许可。发布包可通过 `cargo about` / `cargo deny` 生成完整的第三方 Rust crate 许可清单。
