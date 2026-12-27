//! 挡位表：分辨率 / 码率 / 帧率。后端校验与文件名标签都以这里为准。

pub struct ResPreset {
    pub key: &'static str,
    pub label: &'static str,
    pub tag: &'static str,
    pub height: u32,
}

pub const RESOLUTIONS: &[ResPreset] = &[
    ResPreset { key: "2160", label: "4K", tag: "4k", height: 2160 },
    ResPreset { key: "1440", label: "1440p", tag: "1440p", height: 1440 },
    ResPreset { key: "1080", label: "1080p", tag: "1080p", height: 1080 },
    ResPreset { key: "900", label: "900p", tag: "900p", height: 900 },
    ResPreset { key: "720", label: "720p", tag: "720p", height: 720 },
    ResPreset { key: "540", label: "540p", tag: "540p", height: 540 },
    ResPreset { key: "480", label: "480p", tag: "480p", height: 480 },
    ResPreset { key: "360", label: "360p", tag: "360p", height: 360 },
    ResPreset { key: "src", label: "原分辨率", tag: "原分辨率", height: 0 },
];

pub fn resolution(key: &str) -> &'static ResPreset {
    RESOLUTIONS
        .iter()
        .find(|r| r.key == key)
        .unwrap_or(&RESOLUTIONS[2])
}

/// 码率挡位（kbps；auto = CRF，custom = 自定义）
pub const BITRATES: &[(&str, &str)] = &[
    ("auto", "自动"),
    ("20000", "20 Mbps"),
    ("12000", "12 Mbps"),
    ("8000", "8 Mbps"),
    ("6000", "6 Mbps"),
    ("5000", "5 Mbps"),
    ("4000", "4 Mbps"),
    ("3000", "3 Mbps"),
    ("2000", "2 Mbps"),
    ("1000", "1 Mbps"),
    ("custom", "自定义"),
];

/// 帧率挡位（src = 保持原样）
pub const FPS: &[(&str, &str)] = &[
    ("src", "保持原样"),
    ("60", "60 fps"),
    ("50", "50 fps"),
    ("30", "30 fps"),
    ("25", "25 fps"),
    ("24", "24 fps"),
];

pub fn bitrate_kbps(bitrate: &str, custom_mbps: f64) -> u32 {
    match bitrate {
        "auto" => 0,
        "custom" => ((custom_mbps * 1000.0) as u32).max(300),
        other => other.parse::<u32>().unwrap_or(5000).max(300),
    }
}
