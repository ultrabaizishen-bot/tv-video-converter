//! 挡位表：分辨率 / 码率 / 帧率。后端校验与文件名标签都以这里为准。

pub struct ResPreset {
    pub key: &'static str,
    pub tag: &'static str,
    pub height: u32,
}

pub const RESOLUTIONS: &[ResPreset] = &[
    ResPreset {
        key: "2160",
        tag: "4k",
        height: 2160,
    },
    ResPreset {
        key: "1440",
        tag: "1440p",
        height: 1440,
    },
    ResPreset {
        key: "1080",
        tag: "1080p",
        height: 1080,
    },
    ResPreset {
        key: "900",
        tag: "900p",
        height: 900,
    },
    ResPreset {
        key: "720",
        tag: "720p",
        height: 720,
    },
    ResPreset {
        key: "540",
        tag: "540p",
        height: 540,
    },
    ResPreset {
        key: "480",
        tag: "480p",
        height: 480,
    },
    ResPreset {
        key: "360",
        tag: "360p",
        height: 360,
    },
    ResPreset {
        key: "src",
        tag: "src",
        height: 0,
    },
];

pub fn resolution(key: &str) -> &'static ResPreset {
    RESOLUTIONS
        .iter()
        .find(|r| r.key == key)
        .unwrap_or(&RESOLUTIONS[2])
}

pub fn bitrate_kbps(bitrate: &str, custom_mbps: f64) -> u32 {
    match bitrate {
        "auto" => 0,
        "custom" => ((custom_mbps * 1000.0) as u32).max(300),
        other => other.parse::<u32>().unwrap_or(5000).max(300),
    }
}
