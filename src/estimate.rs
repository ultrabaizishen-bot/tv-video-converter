//! 纯函数体积估算与目标大小反算码率。与 ui/estimator.js 使用共享测试向量保证结果一致。

use serde::{Deserialize, Serialize};

use crate::presets;

pub const FAT32_SAFE_BYTES: u64 = 3_800_000_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EstimateItem {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub rotation: i32,
    pub fps: f64,
    #[serde(default)]
    pub video_bitrate: f64,
    pub has_audio: bool,
    /// 每文件音频码率（kbps），0 或缺省按 160 kbps 估算；AAC 直拷时填源音轨实际码率。
    #[serde(default)]
    pub audio_kbps: f64,
}

fn audio_kbps_of(item: &EstimateItem) -> f64 {
    if !item.has_audio {
        0.0
    } else if item.audio_kbps.is_finite() && item.audio_kbps > 0.0 {
        item.audio_kbps
    } else {
        160.0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EstimateOptions {
    pub resolution: String,
    pub bitrate: String,
    pub custom_mbps: f64,
    pub fps: String,
    pub accel: String,
    #[serde(default)]
    pub target_size_mb: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileEstimate {
    pub video_kbps: u32,
    pub estimated_bytes: u64,
    pub low_bytes: u64,
    pub high_bytes: u64,
    pub feasible: bool,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct EstimateSummary {
    pub estimated_bytes: u64,
    pub low_bytes: u64,
    pub high_bytes: u64,
    pub avg_video_kbps: u32,
    pub mode: String,
    pub note: String,
    pub files: Vec<FileEstimate>,
}

pub fn validate_estimate_options(opts: &EstimateOptions) -> Result<(), String> {
    if !presets::is_valid_resolution(&opts.resolution) {
        return Err(format!("不支持的分辨率挡位：{}", opts.resolution));
    }
    if !presets::is_valid_bitrate(&opts.bitrate) {
        return Err(format!("不支持的码率挡位：{}", opts.bitrate));
    }
    if !presets::is_valid_fps(&opts.fps) {
        return Err(format!("不支持的帧率挡位：{}", opts.fps));
    }
    if opts.accel != "cpu" && opts.accel != "gpu" {
        return Err(format!("不支持的编码加速方式：{}", opts.accel));
    }
    if opts.bitrate == "custom"
        && (!opts.custom_mbps.is_finite() || !(0.3..=40.0).contains(&opts.custom_mbps))
    {
        return Err("自定义码率必须在 0.3–40 Mbps 之间".into());
    }
    if let Some(mb) = opts.target_size_mb {
        if !mb.is_finite() || !(10.0..=100_000.0).contains(&mb) {
            return Err("单文件目标大小必须在 10–100000 MB 之间".into());
        }
    }
    Ok(())
}

/// 按旋转后的显示宽高和“只缩不放”策略计算实际输出宽高。
pub fn effective_dimensions(
    width: u32,
    height: u32,
    rotation: i32,
    resolution: &str,
) -> (u32, u32) {
    let angle = rotation.rem_euclid(360);
    let (dw, dh) = if angle % 180 != 0 {
        (height, width)
    } else {
        (width, height)
    };
    let target_h = presets::resolution(resolution).height;
    if target_h > 0 && dh > target_h && dw > 0 && dh > 0 {
        let ratio = dw as f64 * target_h as f64 / dh as f64 / 2.0;
        let out_w = ((ratio.round() as u32).max(1)) * 2;
        (out_w, target_h)
    } else {
        (dw.max(2) & !1, dh.max(2) & !1)
    }
}

fn anchor_kbps(width: u32, height: u32) -> f64 {
    match height {
        2160 => 11_000.0,
        1440 => 7_500.0,
        1080 => 4_500.0,
        900 => 3_400.0,
        720 => 2_200.0,
        540 => 1_450.0,
        480 => 950.0,
        360 => 600.0,
        _ => {
            let px_ratio = (width as f64 * height as f64) / (1920.0 * 1080.0);
            4500.0 * px_ratio.powf(0.85)
        }
    }
}

pub fn video_kbps_for_item(
    item: &EstimateItem,
    opts: &EstimateOptions,
) -> Result<(u32, bool), String> {
    validate_estimate_options(opts)?;
    if !item.duration.is_finite() || item.duration < 0.0 {
        return Err("输入文件时长无效".into());
    }
    if let Some(target_mb) = opts.target_size_mb {
        if item.duration <= 0.0 {
            return Err("目标容量反算码率需要已知文件时长（当前有时长未知的文件）".into());
        }
        let target_bytes = target_mb * 1_000_000.0;
        let audio_bps = audio_kbps_of(item) * 1000.0;
        let audio_bytes = audio_bps * item.duration / 8.0;
        let available_video_bytes = target_bytes / 1.02 - audio_bytes;
        let raw_kbps = available_video_bytes * 8.0 / item.duration / 1000.0;
        let feasible = raw_kbps >= 300.0;
        let kbps = raw_kbps.floor().clamp(300.0, 40_000.0) as u32;
        return Ok((kbps, feasible));
    }
    if opts.bitrate != "auto" {
        let kbps =
            presets::bitrate_kbps(&opts.bitrate, opts.custom_mbps).ok_or("非法的固定码率参数")?;
        return Ok((kbps.clamp(300, 40_000), true));
    }
    // auto = CRF/CQ 模型：以实际输出面积、帧率比例和轻度源复杂度因子估计模型 kbps。
    let (out_w, out_h) =
        effective_dimensions(item.width, item.height, item.rotation, &opts.resolution);
    let src_fps = if item.fps.is_finite() && item.fps > 0.0 {
        item.fps
    } else {
        30.0
    };
    let out_fps = if opts.fps == "src" {
        src_fps
    } else {
        opts.fps.parse::<f64>().unwrap_or(src_fps)
    };
    let fps_factor = (out_fps / src_fps).powf(0.7).clamp(0.45, 2.2);
    let expected_src_kbps =
        (item.width as f64 * item.height as f64 * src_fps * 0.06 / 1000.0).max(200.0);
    let complexity = if item.video_bitrate > 0.0 && item.video_bitrate.is_finite() {
        ((item.video_bitrate / 1000.0) / expected_src_kbps)
            .powf(0.2)
            .clamp(0.75, 1.3)
    } else {
        1.0
    };
    let encoder_factor = if opts.accel == "gpu" { 1.08 } else { 1.0 };
    let model = anchor_kbps(out_w, out_h) * fps_factor * complexity * encoder_factor;
    Ok((model.round().clamp(100.0, 80_000.0) as u32, true))
}

pub fn estimate_files(
    items: &[EstimateItem],
    opts: &EstimateOptions,
) -> Result<EstimateSummary, String> {
    validate_estimate_options(opts)?;
    let mode = if opts.target_size_mb.is_some() {
        "target"
    } else if opts.bitrate == "auto" {
        "crf"
    } else {
        "fixed"
    };
    let is_gpu = opts.accel == "gpu";
    let mut files = Vec::with_capacity(items.len());
    let mut total = 0u64;
    let mut low_total = 0u64;
    let mut high_total = 0u64;
    let mut weighted_kbps = 0.0;
    let mut total_duration = 0.0;

    for item in items {
        let (kbps, feasible) = video_kbps_for_item(item, opts)?;
        let audio_kbps = audio_kbps_of(item);
        let bytes_f = (kbps as f64 + audio_kbps) * 1000.0 * item.duration / 8.0 * 1.02;
        let (lo_f, hi_f) = match mode {
            "target" => (0.90, 1.12),
            "fixed" if is_gpu => (0.90, 1.10),
            "fixed" => (0.95, 1.05),
            _ if is_gpu => (0.60, 1.60),
            _ => (0.65, 1.50),
        };
        let bytes = bytes_f.round() as u64;
        let low_bytes = (bytes_f * lo_f).round() as u64;
        let high_bytes = (bytes_f * hi_f).round() as u64;
        total = total.saturating_add(bytes);
        low_total = low_total.saturating_add(low_bytes);
        high_total = high_total.saturating_add(high_bytes);
        weighted_kbps += kbps as f64 * item.duration;
        total_duration += item.duration;
        let (width, height) =
            effective_dimensions(item.width, item.height, item.rotation, &opts.resolution);
        files.push(FileEstimate {
            video_kbps: kbps,
            estimated_bytes: bytes,
            low_bytes,
            high_bytes,
            feasible,
            width,
            height,
        });
    }

    let note = match mode {
        "target" => {
            "目标容量模式：按每文件时长反算码率；低于 300 kbps 下限的行会标红提示。MB 按十进制计。"
                .into()
        }
        "crf" => "画质模式（CRF/CQ）：体积随画面复杂度变化，区间仅供规划，不作硬保证。".into(),
        "fixed" if opts.fps != "src" => {
            "固定码率模式：码率决定体积，改帧率主要影响画质而非预计大小。".into()
        }
        "fixed" => "固定码率模式：按视频码率、各文件音轨状态和封装开销估算。".into(),
        _ => String::new(),
    };

    Ok(EstimateSummary {
        estimated_bytes: total,
        low_bytes: low_total,
        high_bytes: high_total,
        avg_video_kbps: if total_duration > 0.0 {
            (weighted_kbps / total_duration).round() as u32
        } else {
            0
        },
        mode: mode.into(),
        note,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn estimate_responds_and_handles_no_audio_and_target() {
        let base_item = EstimateItem {
            duration: 7200.0,
            width: 3840,
            height: 2160,
            rotation: 0,
            fps: 30.0,
            video_bitrate: 40_000_000.0,
            has_audio: true,
            audio_kbps: 0.0,
        };
        let mut opts = EstimateOptions {
            resolution: "1080".into(),
            bitrate: "5000".into(),
            custom_mbps: 5.0,
            fps: "30".into(),
            accel: "cpu".into(),
            target_size_mb: None,
        };
        let a = estimate_files(std::slice::from_ref(&base_item), &opts).unwrap();
        opts.bitrate = "2000".into();
        let b = estimate_files(std::slice::from_ref(&base_item), &opts).unwrap();
        assert!(b.estimated_bytes < a.estimated_bytes);

        let mut silent = base_item.clone();
        silent.has_audio = false;
        let c = estimate_files(&[silent], &opts).unwrap();
        assert!(c.estimated_bytes < b.estimated_bytes);

        opts.target_size_mb = Some(1800.0);
        let t = estimate_files(&[base_item], &opts).unwrap();
        assert!(t.estimated_bytes <= 1_800_000_000);
        assert!(t.files[0].feasible);
    }

    #[test]
    fn explicit_audio_kbps_changes_size_and_target_video_kbps() {
        let item = EstimateItem {
            duration: 100.0,
            width: 1920,
            height: 1080,
            rotation: 0,
            fps: 30.0,
            video_bitrate: 4_000_000.0,
            has_audio: true,
            audio_kbps: 125.353,
        };
        let mut opts = EstimateOptions {
            resolution: "1080".into(),
            bitrate: "auto".into(),
            custom_mbps: 5.0,
            fps: "src".into(),
            accel: "cpu".into(),
            target_size_mb: None,
        };
        let low_audio = estimate_files(std::slice::from_ref(&item), &opts).unwrap();
        let mut default_item = item.clone();
        default_item.audio_kbps = 0.0;
        let default_audio = estimate_files(std::slice::from_ref(&default_item), &opts).unwrap();
        assert!(low_audio.estimated_bytes < default_audio.estimated_bytes);

        opts.target_size_mb = Some(100.0);
        let (vk_src, _) = video_kbps_for_item(&item, &opts).unwrap();
        let (vk_def, _) = video_kbps_for_item(&default_item, &opts).unwrap();
        assert!(vk_src > vk_def, "AAC 直拷节省的音频码率应转给视频预算");
        assert_eq!(audio_kbps_of(&item), 125.353);
        assert_eq!(
            audio_kbps_of(&EstimateItem {
                has_audio: false,
                ..default_item.clone()
            }),
            0.0
        );
    }

    #[test]
    fn shared_vectors_match_js_estimator() {
        let text = include_str!("../tests/fixtures/estimate_vectors.json");
        let vectors: Value = serde_json::from_str(text).unwrap();
        for (idx, v) in vectors.as_array().unwrap().iter().enumerate() {
            let items: Vec<EstimateItem> = serde_json::from_value(v["items"].clone()).unwrap();
            let opts: EstimateOptions = serde_json::from_value(v["options"].clone()).unwrap();
            let r = estimate_files(&items, &opts).unwrap();
            let bytes = r.estimated_bytes.to_string();
            let expected = v["expected_estimated_bytes"].as_u64().unwrap().to_string();
            assert_eq!(bytes, expected, "vector {idx}");
        }
    }
}
