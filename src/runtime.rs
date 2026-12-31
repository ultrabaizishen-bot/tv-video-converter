//! 内嵌 ffmpeg：exe 里打包的是 ffmpeg shared 构建的 zip，首次运行解压到 %LOCALAPPDATA%。

use std::fs;
use std::io::{Cursor, Read};
use std::path::PathBuf;

static FFMPEG_ZIP: &[u8] = include_bytes!("../assets/ffmpeg.zip");

pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub source: &'static str,
}

fn beside_exe() -> Option<Tools> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let ffmpeg = dir.join("ffmpeg.exe");
    let ffprobe = dir.join("ffprobe.exe");
    if ffmpeg.is_file() && ffprobe.is_file() {
        Some(Tools {
            ffmpeg,
            ffprobe,
            source: "external",
        })
    } else {
        None
    }
}

fn from_path() -> Option<Tools> {
    let which = |name: &str| -> Option<PathBuf> {
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|p| p.join(name))
                .find(|candidate| candidate.is_file())
        })
    };
    let ffmpeg = which("ffmpeg.exe")?;
    let ffprobe = which("ffprobe.exe")?;
    Some(Tools {
        ffmpeg,
        ffprobe,
        source: "path",
    })
}

fn extract_embedded() -> Option<Tools> {
    if FFMPEG_ZIP.is_empty() {
        return None;
    }
    let base = dirs::data_local_dir()?
        .join("TVVideoPro")
        .join("runtime")
        .join(format!("v{}", crate::APP_VERSION));
    let marker = base.join(".ready");
    let ffmpeg = base.join("ffmpeg.exe");
    let ffprobe = base.join("ffprobe.exe");

    if !(marker.is_file() && ffmpeg.is_file() && ffprobe.is_file()) {
        fs::create_dir_all(&base).ok()?;
        let mut archive = zip::ZipArchive::new(Cursor::new(FFMPEG_ZIP)).ok()?;
        for i in 0..archive.len() {
            let mut entry = match archive.by_index(i) {
                Ok(e) => e,
                Err(_) => continue,
            };
            let Ok(raw_name) = entry.name() else { continue };
            let name = raw_name.to_string();
            if !name.contains("/bin/") {
                continue;
            }
            let file_name = name.rsplit('/').next().unwrap_or("").to_string();
            let lower = file_name.to_lowercase();
            let wanted = lower == "ffmpeg.exe" || lower == "ffprobe.exe" || lower.ends_with(".dll");
            if !wanted {
                continue;
            }
            let mut buf = Vec::new();
            if entry.read_to_end(&mut buf).is_err() {
                continue;
            }
            if fs::write(base.join(&file_name), &buf).is_err() {
                return None;
            }
        }
        if !(ffmpeg.is_file() && ffprobe.is_file()) {
            return None;
        }
        let _ = fs::write(&marker, b"ok");
    }
    Some(Tools {
        ffmpeg,
        ffprobe,
        source: "embedded",
    })
}

pub fn resolve() -> Result<Tools, String> {
    beside_exe()
        .or_else(extract_embedded)
        .or_else(from_path)
        .ok_or_else(|| "未找到 ffmpeg / ffprobe".to_string())
}
