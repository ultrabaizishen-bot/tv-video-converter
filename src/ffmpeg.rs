//! ffmpeg 相关：媒体探测、硬件编码器探测、命令构建、进度与日志解析。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::presets;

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
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Accel {
    pub encoder: String,
    pub label: String,
    pub gpu: bool,
    pub cpu_logical: usize,
    pub available: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct Opts {
    pub resolution: String,
    pub bitrate: String,
    pub custom_mbps: f64,
    pub fps: String,
    pub accel: String,
    pub parallel: u8,
    pub outdir: String,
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
            outdir: String::new(),
        }
    }
}

fn run_capture(exe: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output();
    match output {
        Ok(o) => (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        ),
        Err(e) => (-1, String::new(), e.to_string()),
    }
}

pub fn probe(ffprobe: &Path, path: &str) -> Result<MediaInfo, String> {
    let (code, out, err) = run_capture(
        ffprobe,
        &[
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
            path,
        ],
    );
    if code != 0 || out.trim().is_empty() {
        return Err(format!(
            "无法读取媒体信息：{} {}",
            file_name(path),
            err.trim()
        ));
    }
    let json: serde_json::Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    let streams = json["streams"].as_array().cloned().unwrap_or_default();
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .ok_or_else(|| format!("文件里没有视频流：{}", file_name(path)))?;
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    let fmt = &json["format"];

    let fps = parse_fps(video["avg_frame_rate"].as_str().unwrap_or("0/1"));
    let transfer = video["color_transfer"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    let primaries = video["color_primaries"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    let hdr = transfer == "smpte2084" || transfer == "arib-std-b67" || primaries == "bt2020";

    Ok(MediaInfo {
        path: path.to_string(),
        name: file_name(path),
        size: fmt["size"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0),
        duration: fmt["duration"]
            .as_str()
            .and_then(|s| s.parse().ok())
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

fn encoder_works(ffmpeg: &Path, encoder: &str) -> bool {
    let (code, _out, _err) = run_capture(
        ffmpeg,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x144:d=0.2",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ],
    );
    code == 0
}

/// 探测硬件编码器：列表里存在 ≠ 本机可用，必须实际试编一次。
pub fn detect_accel(ffmpeg: &Path) -> Accel {
    let mut accel = Accel {
        cpu_logical: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4),
        ..Default::default()
    };
    let (code, out, _err) = run_capture(ffmpeg, &["-hide_banner", "-encoders"]);
    if code != 0 {
        return accel;
    }
    let candidates = [
        ("h264_nvenc", "NVIDIA NVENC"),
        ("h264_qsv", "Intel QuickSync"),
        ("h264_amf", "AMD AMF"),
    ];
    for (name, label) in candidates {
        if out.contains(name) {
            accel.available.insert(name.to_string(), label.to_string());
        }
    }
    for (name, label) in candidates {
        if accel.available.contains_key(name) && encoder_works(ffmpeg, name) {
            accel.encoder = name.to_string();
            accel.label = label.to_string();
            accel.gpu = true;
            break;
        }
    }
    accel
}

fn scale_filter(info: &MediaInfo, target_h: u32) -> Option<String> {
    if target_h == 0 {
        if info.width > 1920 {
            return Some("scale=1920:-2:flags=lanczos".to_string());
        }
        None
    } else if info.height > target_h {
        Some(format!("scale=-2:{}:flags=lanczos", target_h))
    } else {
        None
    }
}

fn level_for(out_h: u32, out_fps: f64) -> &'static str {
    if out_h >= 1080 && out_fps > 31.0 {
        "4.2"
    } else {
        "4.0"
    }
}

fn gpu_codec_args(encoder: &str, kbps: u32, crf_like: u32, level: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    match encoder {
        "h264_nvenc" => {
            v.extend(["-c:v", "h264_nvenc", "-preset", "p5"].map(String::from));
            if kbps > 0 {
                let b = kbps.to_string();
                v.extend(["-rc", "vbr", "-b:v"].map(String::from));
                v.push(format!("{}k", b));
                v.extend(["-maxrate"].map(String::from));
                v.push(format!("{}k", b));
                v.extend(["-bufsize"].map(String::from));
                v.push(format!("{}k", kbps * 2));
            } else {
                v.extend(["-rc", "vbr", "-cq"].map(String::from));
                v.push((crf_like + 2).to_string());
                v.extend(["-b:v", "0"].map(String::from));
            }
        }
        "h264_qsv" => {
            v.extend(["-c:v", "h264_qsv"].map(String::from));
            if kbps > 0 {
                v.extend(["-b:v"].map(String::from));
                v.push(format!("{}k", kbps));
                v.extend(["-maxrate"].map(String::from));
                v.push(format!("{}k", kbps));
                v.extend(["-bufsize"].map(String::from));
                v.push(format!("{}k", kbps * 2));
            } else {
                v.extend(["-global_quality"].map(String::from));
                v.push(crf_like.to_string());
            }
        }
        _ => {
            v.extend(["-c:v", "h264_amf", "-quality", "balanced"].map(String::from));
            if kbps > 0 {
                v.extend(["-rc", "cbr", "-b:v"].map(String::from));
                v.push(format!("{}k", kbps));
                v.extend(["-maxrate"].map(String::from));
                v.push(format!("{}k", kbps));
                v.extend(["-bufsize"].map(String::from));
                v.push(format!("{}k", kbps * 2));
            } else {
                v.extend(
                    ["-rc", "cqp", "-qp_i", "22", "-qp_p", "24", "-qp_b", "26"].map(String::from),
                );
            }
        }
    }
    v.extend(["-profile:v", "high", "-level", level, "-pix_fmt", "yuv420p"].map(String::from));
    v
}

fn cpu_codec_args(kbps: u32, crf_like: u32, level: &str, threads: usize) -> Vec<String> {
    let mut v: Vec<String> = vec![
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "medium".into(),
    ];
    if kbps > 0 {
        v.push("-b:v".into());
        v.push(format!("{}k", kbps));
        v.push("-maxrate".into());
        v.push(format!("{}k", (kbps as f64 * 1.2) as u32));
        v.push("-bufsize".into());
        v.push(format!("{}k", kbps * 2));
    } else {
        v.push("-crf".into());
        v.push(crf_like.to_string());
    }
    v.extend(["-profile:v", "high", "-level", level, "-pix_fmt", "yuv420p"].map(String::from));
    if threads > 0 {
        v.push("-threads".into());
        v.push(threads.to_string());
    }
    v
}

/// 返回候选命令：GPU 首选 → CPU 回退。
pub fn build_candidates(
    ffmpeg: &Path,
    info: &MediaInfo,
    opts: &Opts,
    accel: &Accel,
    output: &Path,
) -> Vec<Vec<String>> {
    let res = presets::resolution(&opts.resolution);
    let target_h = res.height;
    let mut filters: Vec<String> = Vec::new();

    if info.hdr && opts.resolution != "src" {
        filters.push(
            "libplacebo=tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv"
                .to_string(),
        );
    }
    if let Some(scale) = scale_filter(info, target_h) {
        filters.push(scale);
    }
    filters.push("format=yuv420p".into());

    let out_h = if target_h == 0 {
        info.height.min(1080)
    } else {
        target_h
    };
    let out_fps = if opts.fps == "src" {
        info.fps
    } else {
        opts.fps.parse::<f64>().unwrap_or(info.fps)
    };
    let level = level_for(out_h, out_fps);
    let kbps = presets::bitrate_kbps(&opts.bitrate, opts.custom_mbps);
    let crf_like = if out_h >= 1080 { 21 } else { 23 };

    let use_gpu = opts.accel == "gpu" && accel.gpu;
    let threads = if !use_gpu && opts.parallel > 1 {
        (accel.cpu_logical / opts.parallel.max(1) as usize).max(2)
    } else {
        0
    };

    let base = |codec: Vec<String>| -> Vec<String> {
        let mut cmd: Vec<String> = vec![ffmpeg.to_string_lossy().to_string()];
        cmd.extend(["-hide_banner", "-nostdin", "-y", "-loglevel", "info"].map(String::from));
        cmd.push("-i".into());
        cmd.push(info.path.clone());
        cmd.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(String::from));
        cmd.push("-vf".into());
        cmd.push(filters.join(","));
        cmd.extend(codec);
        if opts.fps != "src" {
            cmd.extend(["-r".to_string(), opts.fps.clone()]);
        }
        cmd.extend(
            [
                "-c:a",
                "aac",
                "-b:a",
                "160k",
                "-ac",
                "2",
                "-ar",
                "48000",
                "-movflags",
                "+faststart",
                "-progress",
                "pipe:1",
                "-nostats",
            ]
            .map(String::from),
        );
        cmd.push(output.to_string_lossy().to_string());
        cmd
    };

    let mut out = Vec::new();
    if use_gpu {
        out.push(base(gpu_codec_args(&accel.encoder, kbps, crf_like, level)));
    }
    out.push(base(cpu_codec_args(kbps, crf_like, level, threads)));
    out
}

pub fn target_path(info: &MediaInfo, opts: &Opts) -> PathBuf {
    let dir = if opts.outdir.trim().is_empty() {
        Path::new(&info.path)
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf()
    } else {
        PathBuf::from(&opts.outdir)
    };
    let res = presets::resolution(&opts.resolution);
    let mut stamp = String::new();
    if opts.bitrate != "auto" {
        let rate = if opts.bitrate == "custom" {
            format!("{}", opts.custom_mbps)
        } else {
            opts.bitrate.clone()
        };
        stamp = format!("_{}k", rate);
    }
    let fps_tag = if opts.fps == "src" {
        String::new()
    } else {
        format!("_{}fps", opts.fps)
    };
    let stem = sanitize(
        Path::new(&info.name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "video".into()),
    );
    let name = format!("{}_{}{}{}.mp4", stem, res.tag, stamp, fps_tag);
    let mut candidate = dir.join(&name);
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!(
            "{}_{}{}{}_{}.mp4",
            stem, res.tag, stamp, fps_tag, n
        ));
        n += 1;
    }
    candidate
}

fn sanitize(input: String) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "video".into()
    } else {
        trimmed.chars().take(60).collect()
    }
}

/// 从 ffmpeg 日志里抓实际编码器，例如 `Stream #0:0 -> #0:0 (hevc (native) -> h264 (h264_amf))`。
pub fn parse_encoder(stderr: &str) -> Option<String> {
    const MARK: &str = "-> h264";
    for line in stderr.lines() {
        let Some(pos) = line.find(MARK) else { continue };
        let rest = line[pos + MARK.len()..].trim_start();
        let Some(inner) = rest.strip_prefix('(') else {
            continue;
        };
        let Some(end) = inner.find(')') else { continue };
        let name = inner[..end].trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

pub fn parse_out_time(line: &str) -> Option<f64> {
    let value = line.strip_prefix("out_time=")?;
    let parts: Vec<&str> = value.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let s: f64 = parts[2].parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

pub fn last_error_line(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with("frame=") && !l.starts_with("size="))
        .collect();
    lines
        .iter()
        .rev()
        .take(3)
        .rev()
        .cloned()
        .collect::<Vec<_>>()
        .join(" | ")
}
