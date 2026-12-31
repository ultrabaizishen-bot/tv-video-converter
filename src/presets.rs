//! 挡位表：分辨率 / 码率 / 帧率。后端校验、估算和前端 config 下发都以这里为准。

use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
pub struct ResPreset {
    pub key: &'static str,
    pub label: &'static str,
    pub tag: &'static str,
    pub height: u32,
}

pub const RESOLUTIONS: &[ResPreset] = &[
    ResPreset {
        key: "2160",
        label: "4K",
        tag: "4k",
        height: 2160,
    },
    ResPreset {
        key: "1440",
        label: "1440p",
        tag: "1440p",
        height: 1440,
    },
    ResPreset {
        key: "1080",
        label: "1080p",
        tag: "1080p",
        height: 1080,
    },
    ResPreset {
        key: "900",
        label: "900p",
        tag: "900p",
        height: 900,
    },
    ResPreset {
        key: "720",
        label: "720p",
        tag: "720p",
        height: 720,
    },
    ResPreset {
        key: "540",
        label: "540p",
        tag: "540p",
        height: 540,
    },
    ResPreset {
        key: "480",
        label: "480p",
        tag: "480p",
        height: 480,
    },
    ResPreset {
        key: "360",
        label: "360p",
        tag: "360p",
        height: 360,
    },
    ResPreset {
        key: "src",
        label: "原分辨率",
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

/// 码率挡位（kbps；auto = CRF，custom = 自定义 Mbps）。
pub const BITRATES: &[(&str, &str)] = &[
    ("auto", "自动质量"),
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

/// 帧率挡位（src = 保持原样）。
pub const FPS: &[(&str, &str)] = &[
    ("src", "保持原样"),
    ("60", "60 fps"),
    ("50", "50 fps"),
    ("30", "30 fps"),
    ("25", "25 fps"),
    ("24", "24 fps"),
];

pub fn is_valid_resolution(key: &str) -> bool {
    RESOLUTIONS.iter().any(|r| r.key == key)
}

pub fn is_valid_bitrate(key: &str) -> bool {
    BITRATES.iter().any(|(k, _)| *k == key)
}

pub fn is_valid_fps(key: &str) -> bool {
    FPS.iter().any(|(k, _)| *k == key)
}

/// 严格返回数值 kbps；非法输入返回 None，不再静默回退到任意默认码率。
pub fn bitrate_kbps(bitrate: &str, custom_mbps: f64) -> Option<u32> {
    match bitrate {
        "auto" => Some(0),
        "custom" => {
            if !custom_mbps.is_finite() || !(0.3..=40.0).contains(&custom_mbps) {
                None
            } else {
                Some((custom_mbps * 1000.0).round() as u32)
            }
        }
        other if is_valid_bitrate(other) => other.parse::<u32>().ok(),
        _ => None,
    }
}

pub fn ui_config() -> serde_json::Value {
    let bitrates: Vec<_> = BITRATES
        .iter()
        .map(|(key, label)| serde_json::json!({"key": key, "label": label}))
        .collect();
    let fps: Vec<_> = FPS
        .iter()
        .map(|(key, label)| serde_json::json!({"key": key, "label": label}))
        .collect();
    serde_json::json!({
        "resolutions": RESOLUTIONS,
        "bitrates": bitrates,
        "fps": fps,
        "parallelOptions": ["auto", "1", "2", "3", "4"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_validation_is_strict() {
        assert_eq!(bitrate_kbps("auto", 5.0), Some(0));
        assert_eq!(bitrate_kbps("5000", 5.0), Some(5000));
        assert_eq!(bitrate_kbps("../../x", 5.0), None);
        assert_eq!(bitrate_kbps("999999", 5.0), None);
        assert_eq!(bitrate_kbps("custom", 0.0), None);
        assert_eq!(bitrate_kbps("custom", -1.0), None);
        assert_eq!(bitrate_kbps("custom", 1e12), None);
        assert_eq!(bitrate_kbps("custom", 5.5), Some(5500));
    }
}
