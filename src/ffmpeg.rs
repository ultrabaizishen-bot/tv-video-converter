//! FFmpeg 探测、严格参数计划、命令构建、编码器解析与输出硬校验。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use crate::estimate::{self, EstimateItem, EstimateOptions};
use crate::presets;
use crate::proc::{run_process, ProcessConfig};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct MediaInfo {
    pub path: String,
    pub name: String,
    pub size: f64,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub vcodec: String,
    pub pix_fmt: String,
    pub hdr: bool,
    pub acodec: String,
    pub channels: u32,
    pub has_audio: bool,
    #[serde(default)]
    pub rotation: i32,
    #[serde(default)]
    pub field_order: String,
    #[serde(default)]
    pub color_space: String,
    #[serde(default)]
    pub color_primaries: String,
    #[serde(default)]
    pub color_transfer: String,
    #[serde(default)]
    pub color_range: String,
    #[serde(default)]
    pub video_bitrate: f64,
    #[serde(default)]
    pub video_stream_index: u32,
    #[serde(default)]
    pub audio_stream_index: Option<u32>,
    #[serde(default)]
    pub audio_sample_rate: u32,
    #[serde(default)]
    pub audio_bitrate: f64,
}

impl MediaInfo {
    pub fn display_dimensions(&self) -> (u32, u32) {
        if self.rotation.rem_euclid(360) % 180 != 0 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }

    pub fn is_interlaced(&self) -> bool {
        matches!(
            self.field_order.as_str(),
            "tt" | "bb" | "tb" | "bt" | "mixed"
        )
    }

    /// 源音轨已是 AAC 立体声 48 kHz 时直接流拷贝，避免无谓转码与二次有损。
    pub fn can_copy_audio(&self) -> bool {
        self.has_audio
            && self.acodec == "aac"
            && self.channels == 2
            && self.audio_sample_rate == 48_000
    }

    pub fn to_estimate_item(&self) -> EstimateItem {
        let audio_kbps = if !self.has_audio {
            0.0
        } else if self.can_copy_audio()
            && self.audio_bitrate.is_finite()
            && self.audio_bitrate > 0.0
        {
            self.audio_bitrate / 1000.0
        } else {
            160.0
        };
        EstimateItem {
            duration: self.duration,
            width: self.width,
            height: self.height,
            rotation: self.rotation,
            fps: self.fps,
            video_bitrate: self.video_bitrate,
            has_audio: self.has_audio,
            audio_kbps,
        }
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Accel {
    pub encoder: String,
    pub label: String,
    pub gpu: bool,
    pub cpu_logical: usize,
    pub available: BTreeMap<String, String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Features {
    pub libplacebo: bool,
    pub zscale: bool,
    pub tonemap: bool,
    pub libx264: bool,
    pub aac: bool,
}

#[derive(Clone, Debug)]
pub struct Opts {
    pub resolution: String,
    pub bitrate: String,
    pub custom_mbps: f64,
    pub fps: String,
    pub accel: String,
    pub parallel: u8,
    pub parallel_auto: bool,
    pub outdir: String,
    pub target_size_mb: Option<f64>,
    pub max_duration_sec: Option<f64>,
    /// balanced = 画质优先（Lanczos / x264 medium）；fast = 极速优先（bicubic / x264 faster）
    pub speed_mode: String,
    pub libplacebo: bool,
    pub zscale: bool,
    pub tonemap: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            resolution: "1080".into(),
            bitrate: "auto".into(),
            custom_mbps: 5.0,
            fps: "src".into(),
            accel: "cpu".into(),
            parallel: 2,
            parallel_auto: true,
            outdir: String::new(),
            target_size_mb: None,
            max_duration_sec: None,
            speed_mode: "balanced".into(),
            libplacebo: true,
            zscale: true,
            tonemap: true,
        }
    }
}

impl Opts {
    pub fn from_payload(
        payload: &serde_json::Value,
        features: &Features,
        gpu_available: bool,
    ) -> Result<Self, String> {
        let resolution = payload["resolution"].as_str().unwrap_or("1080").to_string();
        let bitrate = payload["bitrate"].as_str().unwrap_or("auto").to_string();
        let fps = payload["fps"].as_str().unwrap_or("src").to_string();
        let accel = payload["accel"].as_str().unwrap_or("cpu").to_string();
        if !presets::is_valid_resolution(&resolution) {
            return Err(format!("不支持的分辨率挡位：{resolution}"));
        }
        if !presets::is_valid_bitrate(&bitrate) {
            return Err(format!("不支持的码率挡位：{bitrate}"));
        }
        if !presets::is_valid_fps(&fps) {
            return Err(format!("不支持的帧率挡位：{fps}"));
        }
        if accel != "cpu" && accel != "gpu" {
            return Err(format!("不支持的编码加速方式：{accel}"));
        }
        if accel == "gpu" && !gpu_available {
            return Err("本机未检测到可用硬件编码器，请选择 CPU 编码".into());
        }

        let custom_mbps = payload["customMbps"].as_f64().unwrap_or(5.0);
        if presets::bitrate_kbps(&bitrate, custom_mbps).is_none() {
            return Err("自定义码率必须是 0.3–40 之间的数值（Mbps）".into());
        }

        let (parallel, parallel_auto) = match &payload["parallel"] {
            serde_json::Value::String(s) if s == "auto" => (2, true),
            serde_json::Value::Null => (2, true),
            v => {
                let n = v
                    .as_u64()
                    .filter(|n| (1..=4).contains(n))
                    .ok_or("同时转码数量必须为 1–4 或 auto")?;
                (n as u8, false)
            }
        };

        let target_size_mb = match payload.get("targetSizeMB") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => {
                let mb = v.as_f64().ok_or("目标大小必须是数值（MB）")?;
                if !mb.is_finite() || !(10.0..=100_000.0).contains(&mb) {
                    return Err("单文件目标大小必须在 10–100000 MB 之间".into());
                }
                Some(mb)
            }
        };

        let max_duration_sec = match payload.get("maxDurationSec") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => {
                let d = v.as_f64().ok_or("maxDurationSec 必须是数值")?;
                if !d.is_finite() || !(0.1..=86_400.0).contains(&d) {
                    return Err("maxDurationSec 必须在 0.1–86400 秒之间".into());
                }
                Some(d)
            }
        };

        let speed_mode = payload["speedMode"]
            .as_str()
            .unwrap_or("balanced")
            .to_string();
        if speed_mode != "balanced" && speed_mode != "fast" {
            return Err("不支持的加速档位（仅支持 balanced 或 fast）".into());
        }

        Ok(Self {
            resolution,
            bitrate,
            custom_mbps,
            fps,
            accel,
            parallel,
            parallel_auto,
            outdir: payload["outdir"].as_str().unwrap_or("").trim().to_string(),
            target_size_mb,
            max_duration_sec,
            speed_mode,
            libplacebo: features.libplacebo,
            zscale: features.zscale,
            tonemap: features.tonemap,
        })
    }

    pub fn to_estimate_options(&self) -> EstimateOptions {
        EstimateOptions {
            resolution: self.resolution.clone(),
            bitrate: self.bitrate.clone(),
            custom_mbps: self.custom_mbps,
            fps: self.fps.clone(),
            accel: self.accel.clone(),
            target_size_mb: self.target_size_mb,
        }
    }

    pub fn use_gpu(&self) -> bool {
        self.accel == "gpu"
    }

    pub fn fast(&self) -> bool {
        self.speed_mode == "fast"
    }
}

fn run_capture(
    exe: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<crate::proc::ProcessOutcome, String> {
    run_process(
        exe,
        args,
        ProcessConfig {
            timeout,
            ..Default::default()
        },
    )
}

fn absolute_path_string(path: &str) -> String {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_string_lossy().into_owned()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(p))
            .unwrap_or_else(|_| PathBuf::from(p))
            .to_string_lossy()
            .into_owned()
    }
}

pub fn probe(ffprobe: &Path, path: &str) -> Result<MediaInfo, String> {
    probe_with_cancel(ffprobe, path, None)
}

pub fn probe_with_cancel(
    ffprobe: &Path,
    path: &str,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<MediaInfo, String> {
    let full_path = absolute_path_string(path);
    let args = vec![
        "-v".into(),
        "error".into(),
        "-print_format".into(),
        "json".into(),
        "-show_streams".into(),
        "-show_format".into(),
        full_path.clone(),
    ];
    let out = run_process(
        ffprobe,
        &args,
        ProcessConfig {
            timeout: Duration::from_secs(25),
            cancel,
            ..Default::default()
        },
    )
    .map_err(|e| format!("无法读取媒体信息（{path}）：{e}"))?;
    if out.cancelled {
        return Err("媒体探测已取消".into());
    }
    if out.timed_out {
        return Err(format!("媒体探测超时：{}", file_name(path)));
    }
    if !out.success() || out.stdout.trim_ascii().is_empty() {
        return Err(format!(
            "无法读取媒体信息：{} {}",
            file_name(path),
            summarize_stderr(&out.stderr_text())
        ));
    }
    if out.stdout_truncated {
        return Err(format!(
            "媒体元数据 JSON 过大（{}），已拒绝解析",
            file_name(path)
        ));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe JSON 解析失败：{e}"))?;
    let streams = json["streams"].as_array().cloned().unwrap_or_default();

    let is_real_video = |s: &serde_json::Value| {
        s["codec_type"].as_str() == Some("video")
            && s["disposition"]["attached_pic"].as_u64().unwrap_or(0) != 1
    };
    let video = streams
        .iter()
        .find(|s| is_real_video(s))
        .or_else(|| {
            streams
                .iter()
                .find(|s| s["codec_type"].as_str() == Some("video"))
        })
        .ok_or_else(|| format!("文件里没有视频流：{}", file_name(path)))?;

    let audio_streams: Vec<&serde_json::Value> = streams
        .iter()
        .filter(|s| s["codec_type"].as_str() == Some("audio"))
        .collect();
    let audio = audio_streams
        .iter()
        .copied()
        .find(|s| s["disposition"]["default"].as_u64().unwrap_or(0) == 1)
        .or_else(|| audio_streams.first().copied());

    let fmt = &json["format"];
    let fps_avg = parse_fps(video["avg_frame_rate"].as_str().unwrap_or("0/1"));
    let fps = if fps_avg > 0.0 {
        fps_avg
    } else {
        parse_fps(video["r_frame_rate"].as_str().unwrap_or("0/1"))
    };
    let transfer = video["color_transfer"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    let primaries = video["color_primaries"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    let color_space = video["color_space"].as_str().unwrap_or("").to_lowercase();
    let hdr = transfer == "smpte2084" || transfer == "arib-std-b67";
    let rotation = video["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|s| s["rotation"].as_i64()))
        .unwrap_or(0) as i32;
    let bit_rate = video["bit_rate"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| {
            fmt["bit_rate"]
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .map(|v| v * 0.95)
        })
        .unwrap_or(0.0);
    let audio_sample_rate = audio
        .and_then(|a| a["sample_rate"].as_str())
        .and_then(|s| s.parse::<u32>().ok())
        .or_else(|| {
            audio
                .and_then(|a| a["sample_rate"].as_u64())
                .map(|v| v as u32)
        })
        .unwrap_or(0);
    let audio_bitrate = audio
        .and_then(|a| a["bit_rate"].as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    Ok(MediaInfo {
        path: full_path,
        name: file_name(path),
        size: fmt["size"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0),
        duration: fmt["duration"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .or_else(|| video["duration"].as_str().and_then(|s| s.parse().ok()))
            .unwrap_or(0.0),
        width: video["width"].as_u64().unwrap_or(0) as u32,
        height: video["height"].as_u64().unwrap_or(0) as u32,
        fps,
        vcodec: video["codec_name"].as_str().unwrap_or("").to_string(),
        pix_fmt: video["pix_fmt"].as_str().unwrap_or("").to_string(),
        hdr,
        acodec: audio
            .and_then(|a| a["codec_name"].as_str())
            .unwrap_or("")
            .to_string(),
        channels: audio.and_then(|a| a["channels"].as_u64()).unwrap_or(0) as u32,
        has_audio: audio.is_some(),
        rotation,
        field_order: video["field_order"].as_str().unwrap_or("").to_string(),
        color_space,
        color_primaries: primaries,
        color_transfer: transfer,
        color_range: video["color_range"].as_str().unwrap_or("").to_lowercase(),
        video_bitrate: bit_rate,
        video_stream_index: video["index"].as_u64().unwrap_or(0) as u32,
        audio_stream_index: audio.and_then(|a| a["index"].as_u64()).map(|v| v as u32),
        audio_sample_rate,
        audio_bitrate,
    })
}

fn parse_fps(rate: &str) -> f64 {
    let mut parts = rate.split('/');
    let num = parts
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let den = parts
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    if den > 0.0 {
        (num / den * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}

pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn list_has_token(text: &str, token: &str) -> bool {
    text.split_whitespace().any(|t| t == token)
}

pub fn detect_features(ffmpeg: &Path) -> Features {
    let filters = run_capture(
        ffmpeg,
        &["-hide_banner".into(), "-filters".into()],
        Duration::from_secs(12),
    )
    .ok()
    .map(|o| o.stdout_text())
    .unwrap_or_default();
    let encoders = run_capture(
        ffmpeg,
        &["-hide_banner".into(), "-encoders".into()],
        Duration::from_secs(12),
    )
    .ok()
    .map(|o| o.stdout_text())
    .unwrap_or_default();
    Features {
        libplacebo: list_has_token(&filters, "libplacebo"),
        zscale: list_has_token(&filters, "zscale"),
        tonemap: list_has_token(&filters, "tonemap"),
        libx264: list_has_token(&encoders, "libx264"),
        aac: list_has_token(&encoders, "aac"),
    }
}

fn encoder_works(ffmpeg: &Path, encoder: &str) -> bool {
    run_capture(
        ffmpeg,
        &[
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "color=c=black:s=256x144:d=0.2".into(),
            "-c:v".into(),
            encoder.into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ],
        Duration::from_secs(12),
    )
    .map(|o| o.success())
    .unwrap_or(false)
}

pub fn detect_accel(ffmpeg: &Path) -> Accel {
    let mut accel = Accel {
        cpu_logical: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4),
        ..Default::default()
    };
    let candidates = [
        ("h264_nvenc", "NVIDIA NVENC"),
        ("h264_qsv", "Intel QuickSync"),
        ("h264_amf", "AMD AMF"),
    ];
    // 并行实编探针，且只把真正试编成功的编码器放入 available（避免按编译列表虚报 NVENC/QSV）。
    // 优先级仍按 NVENC > QSV > AMF 顺序在结果中挑选。
    let results: Vec<(&str, &str, bool)> = std::thread::scope(|scope| {
        let handles: Vec<_> = candidates
            .iter()
            .map(|(name, label)| scope.spawn(move || (*name, *label, encoder_works(ffmpeg, name))))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or(("", "", false)))
            .collect()
    });
    for (name, label, works) in results {
        if works {
            accel.available.insert(name.to_string(), label.to_string());
            if !accel.gpu {
                accel.encoder = name.to_string();
                accel.label = label.to_string();
                accel.gpu = true;
            }
        }
    }
    accel
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaPlan {
    pub width: u32,
    pub height: u32,
    pub out_fps: f64,
    pub level: String,
    pub kbps: u32,
    pub crf: u32,
    pub scale: bool,
    pub deinterlace: bool,
    pub expected_duration: f64,
}

pub fn level_for(width: u32, height: u32, fps: f64, vbv_kbps: u32) -> Result<String, String> {
    // (level, 最大帧宏块数, 最大宏块速率 MB/s, High Profile 最大码率 kbps)
    const LEVELS: &[(&str, u64, f64, u32)] = &[
        ("3.1", 3_600, 108_000.0, 17_500),
        ("4.0", 8_192, 245_760.0, 25_000),
        ("4.2", 8_704, 522_240.0, 62_500),
        ("5.0", 22_080, 589_824.0, 135_000),
        ("5.1", 36_864, 983_040.0, 240_000),
        ("5.2", 36_864, 2_073_600.0, 240_000),
    ];
    let mbs = (width as u64).div_ceil(16) * (height as u64).div_ceil(16);
    let mb_rate = mbs as f64 * fps.max(1.0);
    for (name, max_mbs, max_rate, max_kbps) in LEVELS {
        if mbs <= *max_mbs && mb_rate <= *max_rate && vbv_kbps <= *max_kbps {
            return Ok((*name).to_string());
        }
    }
    Err(format!(
        "输出规格 {width}x{height}@{fps:.2} / VBV {vbv_kbps}k 超出 H.264 Level 5.2 能力范围"
    ))
}

pub fn build_plan(info: &MediaInfo, opts: &Opts) -> Result<MediaPlan, String> {
    let (dw, dh) = info.display_dimensions();
    if dw == 0 || dh == 0 {
        return Err(format!(
            "视频尺寸无效：{} ({}x{})",
            info.name, info.width, info.height
        ));
    }
    let (width, height) =
        estimate::effective_dimensions(info.width, info.height, info.rotation, &opts.resolution);
    let target_h = presets::resolution(&opts.resolution).height;
    let scale = target_h > 0 && dh > target_h;
    let out_fps = if opts.fps == "src" {
        if info.fps.is_finite() && info.fps > 0.0 {
            info.fps
        } else {
            30.0
        }
    } else {
        opts.fps
            .parse::<f64>()
            .map_err(|_| format!("非法帧率：{}", opts.fps))?
    };
    let kbps = if opts.target_size_mb.is_some() || opts.bitrate != "auto" {
        estimate::video_kbps_for_item(&info.to_estimate_item(), &opts.to_estimate_options())?.0
    } else {
        0
    };
    // 注：目标容量的编码侧安全余量放在 build_candidate 生成 -b:v 时施加，
    // 使 plan.kbps 与估算、自动文件名中的码率标记保持一致。
    let vbv = if kbps > 0 {
        (kbps as u64 * 12).div_ceil(10).min(u32::MAX as u64) as u32
    } else {
        0
    };
    let level = level_for(width, height, out_fps, vbv)?;
    Ok(MediaPlan {
        width,
        height,
        out_fps,
        level,
        kbps,
        crf: if height >= 1080 { 21 } else { 23 },
        scale,
        deinterlace: info.is_interlaced(),
        expected_duration: opts
            .max_duration_sec
            .map(|d| d.min(info.duration))
            .unwrap_or(info.duration),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Sdr,
    Placebo,
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttemptSpec {
    pub gpu: bool,
    pub color: ColorMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Cancelled,
    Filter,
    Encoder,
    InputOrOutput,
    Timeout,
    Verify,
}

pub fn initial_attempt(info: &MediaInfo, opts: &Opts) -> AttemptSpec {
    let color = if !info.hdr {
        ColorMode::Sdr
    } else if opts.libplacebo {
        ColorMode::Placebo
    } else if opts.zscale && opts.tonemap {
        ColorMode::Software
    } else {
        ColorMode::Sdr
    };
    AttemptSpec {
        gpu: opts.use_gpu(),
        color,
    }
}

pub fn next_attempt(
    current: AttemptSpec,
    kind: FailureKind,
    opts: &Opts,
    attempted: &[AttemptSpec],
) -> Option<AttemptSpec> {
    let has = |s: AttemptSpec| attempted.contains(&s);
    let candidate = match kind {
        FailureKind::Cancelled | FailureKind::Timeout | FailureKind::InputOrOutput => return None,
        FailureKind::Filter => match current.color {
            ColorMode::Placebo if opts.zscale && opts.tonemap => AttemptSpec {
                gpu: current.gpu,
                color: ColorMode::Software,
            },
            _ => return None,
        },
        FailureKind::Encoder | FailureKind::Verify => {
            if !current.gpu {
                return None;
            }
            AttemptSpec {
                gpu: false,
                color: current.color,
            }
        }
    };
    if candidate == current || has(candidate) {
        None
    } else {
        Some(candidate)
    }
}

fn scale_filter(plan: &MediaPlan, fast: bool) -> String {
    let flags = if fast { "bicubic" } else { "lanczos" };
    format!(
        "scale={}:{}:flags={flags}:in_color_matrix=auto:out_color_matrix=bt709:in_range=auto:out_range=tv,format=yuv420p",
        plan.width, plan.height
    )
}

fn filter_chain(
    info: &MediaInfo,
    plan: &MediaPlan,
    color: ColorMode,
    fps_filter: Option<f64>,
    fast: bool,
) -> String {
    let mut filters = Vec::new();
    if plan.deinterlace {
        filters.push("bwdif=mode=send_frame:parity=auto:deint=all".to_string());
    }
    if let Some(fps) = fps_filter {
        // 目标帧率低于源帧率时先降帧再缩放，避免对随后会被丢弃的帧做缩放/上传/编码。
        filters.push(format!("fps={fps:.3}"));
    }
    match color {
        ColorMode::Placebo => {
            let mut opts = String::new();
            if plan.scale {
                let downscaler = if fast { "bicubic" } else { "lanczos" };
                opts.push_str(&format!(
                    "w={}:h={}:downscaler={downscaler}:",
                    plan.width, plan.height
                ));
            }
            opts.push_str("tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv:format=yuv420p");
            filters.push(format!("libplacebo={opts}"));
        }
        ColorMode::Software if info.hdr => {
            filters.push("zscale=t=linear:npl=100,format=gbrpf32le,tonemap=tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:p=bt709:r=tv".into());
            if plan.scale {
                let flags = if fast { "bicubic" } else { "lanczos" };
                filters.push(format!(
                    "scale={}:{}:flags={flags}",
                    plan.width, plan.height
                ));
            }
            filters.push("format=yuv420p".into());
        }
        _ => {
            // 同尺寸且源已经是 yuv420p / BT.709 tv 时不再做无意义的 swscale 往返。
            let color_ok = info.pix_fmt == "yuv420p"
                && info.color_space == "bt709"
                && info.color_primaries == "bt709"
                && info.color_transfer == "bt709"
                && (info.color_range.is_empty() || info.color_range == "tv");
            if plan.scale || !color_ok {
                filters.push(scale_filter(plan, fast));
            }
        }
    }
    filters.join(",")
}

fn gpu_codec_args(encoder: &str, plan: &MediaPlan) -> Vec<String> {
    let kbps = plan.kbps;
    let mut v: Vec<String> = Vec::new();
    match encoder {
        "h264_nvenc" => {
            v.extend(["-c:v", "h264_nvenc", "-preset", "p5"].map(String::from));
            if kbps > 0 {
                let b = format!("{kbps}k");
                let max_b = format!("{}k", kbps.saturating_mul(12) / 10);
                v.extend(
                    ["-rc", "vbr", "-b:v", b.as_str(), "-maxrate", max_b.as_str()]
                        .map(String::from),
                );
                v.extend(["-bufsize".into(), format!("{}k", kbps.saturating_mul(2))]);
            } else {
                let cq = (plan.crf + 4).to_string();
                v.extend(["-rc", "vbr", "-cq", cq.as_str(), "-b:v", "0"].map(String::from));
            }
        }
        "h264_qsv" => {
            v.extend(["-c:v", "h264_qsv"].map(String::from));
            if kbps > 0 {
                let b = format!("{kbps}k");
                v.extend(["-b:v", b.as_str(), "-maxrate", b.as_str()].map(String::from));
                v.extend(["-bufsize".into(), format!("{}k", kbps.saturating_mul(2))]);
            } else {
                v.extend(["-global_quality".into(), (plan.crf + 3).to_string()]);
            }
        }
        _ => {
            v.extend(["-c:v", "h264_amf", "-quality", "balanced"].map(String::from));
            if kbps > 0 {
                let b = format!("{kbps}k");
                // 开启 HRD 与 CBR 填充，确保低动态场景也贴近目标码率（否则 AMF CBR 会显著欠码率）。
                v.extend(
                    [
                        "-rc",
                        "cbr",
                        "-b:v",
                        b.as_str(),
                        "-maxrate",
                        b.as_str(),
                        "-filler_data",
                        "true",
                        "-enforce_hrd",
                        "true",
                        "-preencode",
                        "false",
                    ]
                    .map(String::from),
                );
                v.extend(["-bufsize".into(), format!("{}k", kbps.saturating_mul(2))]);
            } else {
                let qi = (plan.crf + 3).to_string();
                let qp = (plan.crf + 5).to_string();
                let qb = (plan.crf + 7).to_string();
                v.extend(
                    [
                        "-rc",
                        "cqp",
                        "-qp_i",
                        qi.as_str(),
                        "-qp_p",
                        qp.as_str(),
                        "-qp_b",
                        qb.as_str(),
                        // 关闭预分析，避免 FFmpeg/AMF 为预分析拷贝输入帧（实测约 +8% 速度）。
                        "-preencode",
                        "false",
                    ]
                    .map(String::from),
                );
            }
        }
    }
    v.extend(
        [
            "-profile:v",
            "high",
            "-level",
            plan.level.as_str(),
            "-pix_fmt",
            "yuv420p",
        ]
        .map(String::from),
    );
    v
}

fn cpu_codec_args(plan: &MediaPlan, threads: usize, preset: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        preset.to_string(),
    ];
    if plan.kbps > 0 {
        v.extend([
            "-b:v".into(),
            format!("{}k", plan.kbps),
            "-maxrate".into(),
            format!("{}k", plan.kbps.saturating_mul(12) / 10),
            "-bufsize".into(),
            format!("{}k", plan.kbps.saturating_mul(2)),
        ]);
    } else {
        v.extend(["-crf".into(), plan.crf.to_string()]);
    }
    v.extend(
        [
            "-profile:v",
            "high",
            "-level",
            plan.level.as_str(),
            "-pix_fmt",
            "yuv420p",
        ]
        .map(String::from),
    );
    if threads > 0 {
        v.extend(["-threads".into(), threads.to_string()]);
    }
    v
}

#[derive(Clone, Copy)]
pub struct RenderTarget<'a> {
    pub cpu_threads: usize,
    pub path: &'a Path,
}

pub fn build_candidate(
    ffmpeg: &Path,
    info: &MediaInfo,
    opts: &Opts,
    accel: &Accel,
    plan: &MediaPlan,
    spec: AttemptSpec,
    target: RenderTarget<'_>,
) -> Vec<String> {
    let cpu_threads = target.cpu_threads;
    let output = target.path;
    let mut cmd: Vec<String> = vec![
        ffmpeg.to_string_lossy().into_owned(),
        "-hide_banner".into(),
        "-nostdin".into(),
        "-y".into(),
        "-loglevel".into(),
        "info".into(),
        "-i".into(),
        info.path.clone(),
        "-map".into(),
        format!("0:{}", info.video_stream_index),
    ];
    if let Some(ai) = info.audio_stream_index {
        cmd.push("-map".into());
        cmd.push(format!("0:{ai}?"));
    } else if info.has_audio {
        cmd.push("-map".into());
        cmd.push("0:a:0?".into());
    }
    // 目标帧率低于源帧率时把 fps 滤镜放到缩放前，跳过随后会被丢弃帧的缩放/编码开销。
    let fps_down = if opts.fps != "src" {
        opts.fps
            .parse::<f64>()
            .ok()
            .filter(|t| t.is_finite() && *t > 0.0 && info.fps.is_finite() && *t + 0.01 < info.fps)
    } else {
        None
    };
    let chain = filter_chain(info, plan, spec.color, fps_down, opts.fast());
    if !chain.is_empty() {
        cmd.extend(["-vf".into(), chain]);
    }
    if spec.gpu {
        let mut enc_plan = plan.clone();
        if opts.target_size_mb.is_some() && enc_plan.kbps > 0 {
            // 实测 AMF 目标容量编码在低目标码率档的全片平均码率比计划值高约 10%–11%，
            // 编码参数预留 8% 余量，使最终整文件体积收敛到目标附近。
            enc_plan.kbps = ((enc_plan.kbps as f64 * 0.92).round() as u32).max(300);
        }
        cmd.extend(gpu_codec_args(&accel.encoder, &enc_plan));
    } else {
        let preset = if opts.fast() { "faster" } else { "medium" };
        cmd.extend(cpu_codec_args(plan, cpu_threads, preset));
    }
    if opts.fps != "src" && fps_down.is_none() {
        cmd.extend(["-r".into(), opts.fps.clone()]);
    }
    if info.can_copy_audio() {
        cmd.extend(["-c:a", "copy"].map(String::from));
    } else {
        cmd.extend(["-c:a", "aac", "-b:a", "160k", "-ac", "2", "-ar", "48000"].map(String::from));
    }
    cmd.extend(
        [
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
            "-movflags",
            "+faststart",
            "-progress",
            "pipe:1",
            "-nostats",
        ]
        .map(String::from),
    );
    if let Some(limit) = opts.max_duration_sec {
        cmd.extend(["-t".into(), format!("{limit:.3}")]);
    }
    cmd.push(output.to_string_lossy().into_owned());
    cmd
}

pub fn verify_output(
    ffprobe: &Path,
    path: &Path,
    source: &MediaInfo,
    plan: &MediaPlan,
) -> Result<MediaInfo, String> {
    let out = probe_with_cancel(ffprobe, &path.to_string_lossy(), None)
        .map_err(|e| format!("输出文件探测失败：{e}"))?;
    if out.vcodec != "h264" {
        return Err(format!("输出视频编码不是 H.264：{}", out.vcodec));
    }
    if out.pix_fmt != "yuv420p" {
        return Err(format!("输出像素格式不是 yuv420p：{}", out.pix_fmt));
    }
    if out.hdr
        || out.color_transfer != "bt709"
        || out.color_primaries != "bt709"
        || out.color_space != "bt709"
    {
        return Err(format!(
            "输出未转换为 BT.709 SDR：space={} primaries={} transfer={} hdr={}",
            out.color_space, out.color_primaries, out.color_transfer, out.hdr
        ));
    }
    if out.width != plan.width || out.height != plan.height {
        return Err(format!(
            "输出分辨率不符：期望 {}×{}，实际 {}×{}",
            plan.width, plan.height, out.width, out.height
        ));
    }
    let fps_tol = (plan.out_fps * 0.03).max(0.2);
    if (out.fps - plan.out_fps).abs() > fps_tol {
        return Err(format!(
            "输出帧率不符：期望 {:.3}，实际 {:.3}",
            plan.out_fps, out.fps
        ));
    }
    let expected_dur = if plan.expected_duration > 0.0 {
        plan.expected_duration
    } else {
        source.duration
    };
    if expected_dur > 0.0 && (out.duration - expected_dur).abs() > (expected_dur * 0.05).max(1.0) {
        return Err(format!(
            "输出时长异常：期望 {:.2}s，实际 {:.2}s",
            expected_dur, out.duration
        ));
    }
    if source.has_audio && !out.has_audio {
        return Err("源文件含音轨，但输出缺少音轨".into());
    }
    if source.has_audio && out.acodec != "aac" {
        return Err(format!("输出音频编码不是 AAC：{}", out.acodec));
    }
    if source.has_audio && out.channels != 2 {
        return Err(format!("输出音频声道数不是立体声：{}", out.channels));
    }
    Ok(out)
}

fn is_reserved_device(stem: &str) -> bool {
    let first = stem.split('.').next().unwrap_or(stem).to_ascii_uppercase();
    matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (first.len() == 4
            && (first.starts_with("COM") || first.starts_with("LPT"))
            && first[3..].parse::<u8>().is_ok_and(|n| (1..=9).contains(&n)))
}

pub fn validate_custom_stem(raw: &str) -> Result<String, String> {
    let mut s = raw;
    if s.to_ascii_lowercase().ends_with(".mp4") {
        s = &s[..s.len() - 4];
    }
    if s.is_empty() {
        return Err("文件名不能为空".into());
    }
    if s != s.trim() {
        return Err("文件名首尾不能包含空格".into());
    }
    if s.ends_with('.') || s == "." || s == ".." {
        return Err("文件名不能以句点结尾或等于 . / ..".into());
    }
    if s.chars().any(|c| {
        c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err("文件名包含 Windows 非法字符（\\ / : * ? \" < > | 或控制字符）".into());
    }
    if is_reserved_device(s) {
        return Err("文件名使用了 Windows 设备保留名（CON、NUL、COM1、LPT1 等）".into());
    }
    let utf16_len = s.encode_utf16().count();
    if utf16_len > 180 {
        return Err(format!(
            "文件名过长（{utf16_len} 个 UTF-16 单元，最多 180）"
        ));
    }
    Ok(s.to_string())
}

pub fn sanitize_auto_stem(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut trimmed = cleaned.trim().trim_end_matches('.').to_string();
    if is_reserved_device(&trimmed) {
        trimmed = format!("video_{trimmed}");
    }
    if trimmed.is_empty() {
        trimmed = "video".into();
    }
    let mut out: String = trimmed.chars().take(60).collect();
    while out.encode_utf16().count() > 120 {
        out.pop();
    }
    if out.trim_end_matches('.').is_empty() {
        "video".into()
    } else {
        out.trim_end_matches('.').to_string()
    }
}

pub fn output_dir_for(source_path: &str, opts: &Opts) -> PathBuf {
    if !opts.outdir.trim().is_empty() {
        PathBuf::from(opts.outdir.trim())
    } else {
        Path::new(source_path)
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf()
    }
}

pub fn default_auto_stem(info: &MediaInfo, plan: &MediaPlan, opts: &Opts) -> String {
    let raw_base = Path::new(&info.name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into());
    let base = sanitize_auto_stem(&raw_base);
    let mut stem = format!("{}_{}p", base, plan.height);
    if plan.kbps > 0 {
        stem.push_str(&format!("_{}k", plan.kbps));
    }
    if opts.fps != "src" {
        stem.push_str(&format!("_{}fps", opts.fps));
    }
    stem
}

pub fn filename_from_stem(dir: &Path, stem: &str) -> PathBuf {
    dir.join(format!("{stem}.mp4"))
}

pub fn parse_encoder_line(line: &str) -> Option<String> {
    let pos = line.find("-> h264")?;
    let rest = line[pos + "-> h264".len()..].trim_start();
    let inner = rest.strip_prefix('(')?;
    let end = inner.find(')')?;
    let name = inner[..end].trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

pub fn parse_encoder(stderr: &str) -> Option<String> {
    stderr.lines().find_map(parse_encoder_line)
}

pub fn parse_out_time(line: &str) -> Option<f64> {
    if let Some(v) = line.trim().strip_prefix("out_time_us=") {
        if let Ok(us) = v.parse::<u64>() {
            return Some(us as f64 / 1_000_000.0);
        }
    }
    let value = line.trim().strip_prefix("out_time=")?;
    let parts: Vec<&str> = value.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let s: f64 = parts[2].parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

pub fn summarize_stderr(stderr: &str) -> String {
    let mut root_lines = Vec::new();
    let mut other_errors = Vec::new();
    for raw in stderr.lines() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with("frame=") || l.starts_with("size=") {
            continue;
        }
        let low = l.to_ascii_lowercase();
        let is_root = [
            "vk_error",
            "incompatible_driver",
            "no space left",
            "permission denied",
            "invalid data found",
            "unknown encoder",
            "device creation failed",
            "cannot init",
            "failed creating",
            "failed initializing vulkan",
            "function not implemented",
            "access is denied",
        ]
        .iter()
        .any(|k| low.contains(k));
        if is_root {
            root_lines.push(l.to_string());
        } else if (low.contains("error") || low.contains("failed"))
            && !low.contains("error opening output")
            && !low.contains("conversion failed")
        {
            other_errors.push(l.to_string());
        }
    }
    let mut chosen: Vec<String> = Vec::new();
    for line in root_lines
        .into_iter()
        .take(2)
        .chain(other_errors.into_iter().rev().take(2))
    {
        if !chosen.contains(&line) {
            chosen.push(line);
        }
    }
    if chosen.is_empty() {
        return stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("无详细错误输出")
            .chars()
            .take(400)
            .collect();
    }
    chosen
        .into_iter()
        .take(3)
        .collect::<Vec<_>>()
        .join(" | ")
        .chars()
        .take(900)
        .collect()
}

pub fn last_error_line(stderr: &str) -> String {
    summarize_stderr(stderr)
}

pub fn classify_failure(stderr: &str, _code: i32, timed_out: bool) -> FailureKind {
    let low = stderr.to_ascii_lowercase();
    if timed_out {
        return FailureKind::Timeout;
    }
    let input_output_markers = [
        "no space left",
        "permission denied",
        "access is denied",
        "invalid data found when processing input",
        "moov atom not found",
        "error opening input",
        "no such file or directory",
        "read-only file system",
        "disk quota exceeded",
        "input/output error",
    ];
    if input_output_markers.iter().any(|m| low.contains(m)) {
        return FailureKind::InputOrOutput;
    }
    let filter_markers = [
        "error initializing filters",
        "failed initializing vulkan",
        "failed creating vulkan",
        "vk_error",
        "incompatible_driver",
        "error reinitializing filters",
        "impossible to convert between the formats",
        "device creation failed",
        "failed creating instance",
        "function not implemented",
    ];
    if filter_markers.iter().any(|m| low.contains(m)) {
        return FailureKind::Filter;
    }
    FailureKind::Verify
}

pub fn adaptive_parallel(_hdr_count: usize, _sdr_count: usize, gpu: bool, logical: usize) -> usize {
    if gpu {
        // 实测 4K60 SDR 单路已占用约 60% CPU；GPU 并发 2/3 路聚合吞吐差距 <3% 且 3 路更吃内存，
        // 因此默认选 2 路，兼顾批处理吞吐与内存/延迟。
        2
    } else if logical >= 12 {
        4
    } else if logical >= 8 {
        3
    } else {
        (logical / 2).clamp(1, 4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_info() -> MediaInfo {
        MediaInfo {
            path: "D:/in/a.mkv".into(),
            name: "a.mkv".into(),
            size: 1000.0,
            duration: 60.0,
            width: 3840,
            height: 2160,
            fps: 24.0,
            vcodec: "hevc".into(),
            pix_fmt: "yuv420p10le".into(),
            hdr: true,
            acodec: "aac".into(),
            channels: 2,
            has_audio: true,
            rotation: 0,
            field_order: "progressive".into(),
            color_space: "bt2020nc".into(),
            color_primaries: "bt2020".into(),
            color_transfer: "smpte2084".into(),
            color_range: "tv".into(),
            video_bitrate: 30_000_000.0,
            video_stream_index: 0,
            audio_stream_index: Some(1),
            audio_sample_rate: 48_000,
            audio_bitrate: 128_000.0,
        }
    }

    #[test]
    fn levels_match_macroblock_table() {
        assert_eq!(level_for(1280, 720, 30.0, 6000).unwrap(), "3.1");
        assert_eq!(level_for(1920, 1080, 30.0, 6000).unwrap(), "4.0");
        assert_eq!(level_for(1920, 1080, 60.0, 60_000).unwrap(), "4.2");
        assert_eq!(level_for(3840, 2160, 24.0, 0).unwrap(), "5.1");
        assert_eq!(level_for(1920, 1080, 30.0, 48_000).unwrap(), "4.2");
    }

    #[test]
    fn hdr_src_still_tonemaps_and_does_not_cap_width() {
        let mut info = sample_info();
        info.width = 1920;
        info.height = 1080;
        let opts = Opts {
            resolution: "src".into(),
            ..Default::default()
        };
        let plan = build_plan(&info, &opts).unwrap();
        assert_eq!((plan.width, plan.height), (1920, 1080));
        let spec = initial_attempt(&info, &opts);
        assert_eq!(spec.color, ColorMode::Placebo);
        let args = build_candidate(
            Path::new("ffmpeg.exe"),
            &info,
            &opts,
            &Accel::default(),
            &plan,
            spec,
            RenderTarget {
                cpu_threads: 8,
                path: Path::new("out.mp4"),
            },
        );
        let vf_pos = args.iter().position(|a| a == "-vf").unwrap();
        assert!(args[vf_pos + 1].contains("libplacebo"));
        assert!(!args[vf_pos + 1].contains("scale="));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-color_trc" && w[1] == "bt709"));
    }

    #[test]
    fn gpu_fixed_bitrate_args_use_kbps_suffix() {
        let plan = MediaPlan {
            width: 1920,
            height: 1080,
            out_fps: 60.0,
            level: "4.2".into(),
            kbps: 8000,
            crf: 21,
            scale: true,
            deinterlace: false,
            expected_duration: 10.0,
        };
        for enc in ["h264_amf", "h264_nvenc", "h264_qsv"] {
            let args = gpu_codec_args(enc, &plan);
            let b_pos = args.iter().position(|a| a == "-b:v").unwrap();
            assert_eq!(args[b_pos + 1], "8000k", "{enc} -b:v must carry kbps unit");
            if let Some(m_pos) = args.iter().position(|a| a == "-maxrate") {
                assert!(
                    args[m_pos + 1].ends_with('k'),
                    "{enc} -maxrate must end with k"
                );
            }
            assert!(
                args.windows(2)
                    .any(|w| w[0] == "-bufsize" && w[1].ends_with('k')),
                "{enc} -bufsize must end with k"
            );
            if enc == "h264_amf" {
                assert!(
                    args.windows(2)
                        .any(|w| w[0] == "-preencode" && w[1] == "false"),
                    "AMF CBR should disable pre-encode analysis"
                );
            }
        }
    }

    #[test]
    fn amf_auto_quality_cqp_disables_preencode() {
        let plan = MediaPlan {
            width: 1920,
            height: 1080,
            out_fps: 60.0,
            level: "4.2".into(),
            kbps: 0,
            crf: 21,
            scale: true,
            deinterlace: false,
            expected_duration: 10.0,
        };
        let args = gpu_codec_args("h264_amf", &plan);
        assert!(args.windows(2).any(|w| w[0] == "-rc" && w[1] == "cqp"));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-preencode" && w[1] == "false"));
    }

    #[test]
    fn gpu_target_codec_args_apply_margin_while_plan_keeps_target() {
        let mut info = sample_info();
        info.duration = 1781.61;
        info.has_audio = true;
        let opts = Opts {
            resolution: "1080".into(),
            bitrate: "auto".into(),
            target_size_mb: Some(200.0),
            accel: "gpu".into(),
            ..Default::default()
        };
        let raw =
            estimate::video_kbps_for_item(&info.to_estimate_item(), &opts.to_estimate_options())
                .unwrap()
                .0;
        let gpu_plan = build_plan(&info, &opts).unwrap();
        assert_eq!(
            gpu_plan.kbps, raw,
            "plan.kbps stays target so filename/estimate match"
        );
        let spec = AttemptSpec {
            gpu: true,
            color: ColorMode::Sdr,
        };
        let args = build_candidate(
            Path::new("ffmpeg.exe"),
            &info,
            &opts,
            &Accel::default(),
            &gpu_plan,
            spec,
            RenderTarget {
                cpu_threads: 8,
                path: Path::new("out.mp4"),
            },
        );
        let expected_enc_kbps = ((raw as f64 * 0.92).round() as u32).max(300).to_string() + "k";
        let b_pos = args.iter().position(|a| a == "-b:v").unwrap();
        assert_eq!(args[b_pos + 1], expected_enc_kbps);
    }

    fn sdr_info_60fps() -> MediaInfo {
        let mut info = sample_info();
        info.hdr = false;
        info.pix_fmt = "yuv420p".into();
        info.color_space = "bt709".into();
        info.color_primaries = "bt709".into();
        info.color_transfer = "bt709".into();
        info.color_range = "tv".into();
        info.fps = 59.9994;
        info.audio_bitrate = 125_353.0;
        info
    }

    #[test]
    fn fps_down_precedes_scale_and_aac_source_is_copied() {
        let info = sdr_info_60fps();
        let opts = Opts {
            resolution: "1080".into(),
            fps: "30".into(),
            ..Default::default()
        };
        let plan = build_plan(&info, &opts).unwrap();
        assert_eq!(plan.out_fps, 30.0);
        assert!(info.can_copy_audio());
        let args = build_candidate(
            Path::new("ffmpeg.exe"),
            &info,
            &opts,
            &Accel::default(),
            &plan,
            initial_attempt(&info, &opts),
            RenderTarget {
                cpu_threads: 4,
                path: Path::new("out.mp4"),
            },
        );
        let vf = args.iter().position(|a| a == "-vf").unwrap();
        let chain = &args[vf + 1];
        assert!(chain.starts_with("fps=30.000,"), "{chain}");
        assert!(
            chain.find("fps=30.000").unwrap() < chain.find("scale=1920:1080").unwrap(),
            "{chain}"
        );
        assert!(chain.contains("flags=lanczos"));
        assert!(
            !args.iter().any(|a| a == "-r"),
            "fps filter already converts frame rate"
        );
        let ca = args.iter().position(|a| a == "-c:a").unwrap();
        assert_eq!(args[ca + 1], "copy");
        let preset = args.iter().position(|a| a == "-preset").unwrap();
        assert_eq!(args[preset + 1], "medium");
    }

    #[test]
    fn fast_mode_switches_scale_and_x264_preset_and_rejects_unknown() {
        let info = sdr_info_60fps();
        let opts = Opts {
            resolution: "1080".into(),
            speed_mode: "fast".into(),
            ..Default::default()
        };
        let plan = build_plan(&info, &opts).unwrap();
        let gpu = build_candidate(
            Path::new("ffmpeg.exe"),
            &info,
            &opts,
            &Accel::default(),
            &plan,
            AttemptSpec {
                gpu: true,
                color: ColorMode::Sdr,
            },
            RenderTarget {
                cpu_threads: 4,
                path: Path::new("out.mp4"),
            },
        );
        let gvf = gpu.iter().position(|a| a == "-vf").unwrap();
        assert!(gpu[gvf + 1].contains("flags=bicubic"), "{}", gpu[gvf + 1]);
        let cpu = build_candidate(
            Path::new("ffmpeg.exe"),
            &info,
            &opts,
            &Accel::default(),
            &plan,
            AttemptSpec {
                gpu: false,
                color: ColorMode::Sdr,
            },
            RenderTarget {
                cpu_threads: 4,
                path: Path::new("out.mp4"),
            },
        );
        let preset = cpu.iter().position(|a| a == "-preset").unwrap();
        assert_eq!(cpu[preset + 1], "faster");
        let bad = serde_json::json!({"speedMode": "turbo"});
        assert!(Opts::from_payload(&bad, &Features::default(), true).is_err());
    }

    #[test]
    fn same_size_bt709_yuv420p_skips_redundant_scale() {
        let info = sdr_info_60fps();
        let opts = Opts {
            resolution: "2160".into(),
            ..Default::default()
        };
        let plan = build_plan(&info, &opts).unwrap();
        assert!(!plan.scale);
        let args = build_candidate(
            Path::new("ffmpeg.exe"),
            &info,
            &opts,
            &Accel::default(),
            &plan,
            AttemptSpec {
                gpu: true,
                color: ColorMode::Sdr,
            },
            RenderTarget {
                cpu_threads: 4,
                path: Path::new("out.mp4"),
            },
        );
        assert!(
            !args.iter().any(|a| a == "-vf"),
            "同尺寸 BT.709 yuv420p 不应插入冗余 scale"
        );
    }

    #[test]
    fn audio_copy_requires_aac_stereo_48k() {
        let mut info = sample_info();
        assert!(info.can_copy_audio());
        info.channels = 1;
        assert!(!info.can_copy_audio());
        info.channels = 2;
        info.audio_sample_rate = 44_100;
        assert!(!info.can_copy_audio());
        info.audio_sample_rate = 48_000;
        info.acodec = "mp3".into();
        assert!(!info.can_copy_audio());
    }

    #[test]
    fn adaptive_parallel_gpu_defaults_to_two_streams() {
        assert_eq!(adaptive_parallel(0, 8, true, 16), 2);
        assert_eq!(adaptive_parallel(4, 0, true, 16), 2);
        assert_eq!(adaptive_parallel(0, 8, false, 16), 4);
    }

    #[test]
    fn out_time_parses_both_microseconds_and_hms() {
        assert_eq!(parse_out_time("out_time_us=1500000"), Some(1.5));
        assert!((parse_out_time("out_time=01:02:03.5").unwrap() - 3723.5).abs() < 1e-9);
    }

    #[test]
    fn custom_stem_validation_blocks_traversal_and_windows_names() {
        for bad in [
            "",
            " ../x",
            "..",
            "a/b",
            "a\\b",
            "a<b",
            "CON",
            "LPT1",
            "name. ",
            "bad\nname",
        ] {
            assert!(validate_custom_stem(bad).is_err(), "should reject {bad:?}");
        }
        assert_eq!(validate_custom_stem("电影 01.mp4").unwrap(), "电影 01");
    }

    #[test]
    fn retry_policy_separates_filter_encoder_and_disk_errors() {
        let opts = Opts {
            accel: "gpu".into(),
            libplacebo: true,
            zscale: true,
            tonemap: true,
            ..Default::default()
        };
        let info = sample_info();
        let first = initial_attempt(&info, &opts);
        let second = next_attempt(first, FailureKind::Filter, &opts, &[first]).unwrap();
        assert_eq!(
            second,
            AttemptSpec {
                gpu: true,
                color: ColorMode::Software
            }
        );
        assert!(next_attempt(second, FailureKind::Filter, &opts, &[first, second]).is_none());

        let cpu = next_attempt(first, FailureKind::Encoder, &opts, &[first]).unwrap();
        assert!(!cpu.gpu);
        assert!(next_attempt(cpu, FailureKind::Encoder, &opts, &[first, cpu]).is_none());
        assert!(next_attempt(first, FailureKind::InputOrOutput, &opts, &[first]).is_none());
    }

    #[test]
    fn vulkan_root_cause_is_kept_in_summary() {
        let stderr = "[libplacebo] Failed creating instance: VK_ERROR_INCOMPATIBLE_DRIVER\n\
                      [libplacebo] Failed initializing vulkan instance\n\
                      [AVFilterGraph] Error initializing filters\n\
                      Error opening output file out.mp4.\nError opening output files: Generic error\n";
        let summary = summarize_stderr(stderr);
        assert!(
            summary.contains("VK_ERROR_INCOMPATIBLE_DRIVER"),
            "{summary}"
        );
        assert_eq!(classify_failure(stderr, 1, false), FailureKind::Filter);
    }
}
