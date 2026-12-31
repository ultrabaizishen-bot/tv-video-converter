#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use tvvideopro::engine::{App, Shared};
use tvvideopro::ffmpeg::{Accel, Features};

const FAKE_RS: &str = r###"
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::process;
use std::thread;
use std::time::Duration;

fn props(path: &str) -> Option<HashMap<String, String>> {
    let text = fs::read_to_string(path).ok()?;
    let first = text.lines().next()?;
    if !first.starts_with("FAKEMP4") { return None; }
    let mut m = HashMap::new();
    for tok in first.split_whitespace().skip(1) {
        if let Some((k, v)) = tok.split_once('=') { m.insert(k.to_string(), v.to_string()); }
    }
    Some(m)
}

fn pv<'a>(m: &'a HashMap<String, String>, k: &str, def: &'a str) -> String {
    m.get(k).cloned().unwrap_or_else(|| def.to_string())
}

fn num_after(s: &str, key: &str) -> Option<String> {
    let p = s.find(key)? + key.len();
    let rest = &s[p..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    if digits.is_empty() { None } else { Some(digits) }
}

fn arg_after(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

fn probe(args: &[String]) {
    let path = args.last().cloned().unwrap_or_default();
    if path.contains("missing") {
        eprintln!("Invalid data found when processing input");
        process::exit(1);
    }
    let fname = path.clone();
    if fname.contains("slowprobe") {
        thread::sleep(Duration::from_secs(15));
    }
    let Some(m) = props(&path) else {
        eprintln!("Invalid data found when processing input");
        process::exit(1);
    };
    let w: u32 = pv(&m, "width", "640").parse().unwrap_or(640);
    let h: u32 = pv(&m, "height", "360").parse().unwrap_or(360);
    let fps: f64 = pv(&m, "fps", "24").parse().unwrap_or(24.0);
    let dur: f64 = pv(&m, "duration", "10").parse().unwrap_or(10.0);
    let audio = pv(&m, "audio", "1") == "1";
    let hdr = pv(&m, "hdr", "0") == "1";
    let rot: i32 = pv(&m, "rotation", "0").parse().unwrap_or(0);
    let vidx: u32 = pv(&m, "vindex", "0").parse().unwrap_or(0);
    let size: u64 = pv(&m, "size", "2000000").parse().unwrap_or(2_000_000);
    let tag = pv(&m, "tag", "src");
    let _ = tag;
    let codec = if hdr { "hevc" } else { "h264" };
    let pix = if hdr { "yuv420p10le" } else { "yuv420p" };
    let cs = if hdr { "bt2020nc" } else { "bt709" };
    let cp = if hdr { "bt2020" } else { "bt709" };
    let ct = if hdr { "smpte2084" } else { "bt709" };
    let mut streams = String::new();
    if pv(&m, "cover", "0") == "1" {
        streams.push_str(&format!("{{\"index\":0,\"codec_type\":\"video\",\"codec_name\":\"mjpeg\",\"width\":64,\"height\":64,\"pix_fmt\":\"yuvj420p\",\"avg_frame_rate\":\"0/1\",\"disposition\":{{\"attached_pic\":1,\"default\":0}}}},", ));
    }
    let side = if rot != 0 { format!(",\"side_data_list\":[{{\"rotation\":{rot}}}]") } else { String::new() };
    streams.push_str(&format!(
        "{{\"index\":{vidx},\"codec_type\":\"video\",\"codec_name\":\"{codec}\",\"width\":{w},\"height\":{h},\"pix_fmt\":\"{pix}\",\"avg_frame_rate\":\"{fps}/1\",\"r_frame_rate\":\"{fps}/1\",\"bit_rate\":\"8000000\",\"color_space\":\"{cs}\",\"color_primaries\":\"{cp}\",\"color_transfer\":\"{ct}\",\"color_range\":\"tv\",\"field_order\":\"progressive\",\"disposition\":{{\"attached_pic\":0,\"default\":1}}{side}}}"
    ));
    if audio {
        streams.push_str(&format!(",{{\"index\":1,\"codec_type\":\"audio\",\"codec_name\":\"aac\",\"channels\":2,\"disposition\":{{\"default\":1}}}}"));
    }
    println!("{{\"streams\":[{streams}],\"format\":{{\"duration\":\"{dur}\",\"size\":\"{size}\",\"bit_rate\":\"8000000\"}}}}");
}

fn transcode(args: &[String]) {
    let input = arg_after(args, "-i").unwrap_or_default();
    let output = args.last().cloned().unwrap_or_default();
    let Some(m) = props(&input) else { eprintln!("Invalid data found when processing input"); process::exit(1); };
    let encoder = arg_after(args, "-c:v").unwrap_or_else(|| "libx264".into());
    let vf = arg_after(args, "-vf").unwrap_or_default();
    let name = std::path::Path::new(&input).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();

    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(format!("{input}.calls.log")) {
        let _ = writeln!(f, "encoder={encoder} vf={vf} maps={}", args.join(" "));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(format!("{input}.pids.log")) {
        let _ = writeln!(f, "{}", process::id());
    }

    if name.contains("inputfail") {
        eprintln!("Invalid data found when processing input");
        process::exit(1);
    }
    if name.contains("failgpu") && (encoder.contains("amf") || encoder.contains("nvenc")) {
        thread::sleep(Duration::from_millis(50));
        eprintln!("Cannot init h264_amf device error");
        process::exit(5);
    }
    if name.contains("failfilter") && vf.contains("libplacebo") {
        thread::sleep(Duration::from_millis(50));
        eprintln!("[libplacebo] Failed creating instance: VK_ERROR_INCOMPATIBLE_DRIVER");
        eprintln!("[AVFilterGraph] Error initializing filters");
        process::exit(1);
    }

    let in_w: u32 = pv(&m, "width", "640").parse().unwrap_or(640);
    let in_h: u32 = pv(&m, "height", "360").parse().unwrap_or(360);
    let rot: i32 = pv(&m, "rotation", "0").parse().unwrap_or(0);
    let (dw, dh) = if rot % 180 != 0 { (in_h, in_w) } else { (in_w, in_h) };
    let mut out_w = dw;
    let mut out_h = dh;
    if num_after(&vf, "scale=").is_some() {
        let after_s = vf.split_once("scale=").unwrap().1;
        let parts: Vec<&str> = after_s.split(':').collect();
        out_w = parts.get(0).and_then(|s| s.parse().ok()).unwrap_or(dw);
        out_h = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(dh);
    } else if let Some(pw) = num_after(&vf, "w=") {
        out_w = pw.parse().unwrap_or(dw);
        out_h = num_after(&vf, "h=").and_then(|v| v.parse().ok()).unwrap_or(dh);
    }
    if name.contains("badwidth") { out_w += 10; }
    let fps: f64 = arg_after(args, "-r").and_then(|v| v.parse().ok()).unwrap_or_else(|| pv(&m, "fps", "24").parse().unwrap_or(24.0));
    let src_dur: f64 = pv(&m, "duration", "10").parse().unwrap_or(10.0);
    let dur: f64 = arg_after(args, "-t").and_then(|v| v.parse::<f64>().ok()).map(|d| d.min(src_dur)).unwrap_or(src_dur);
    let audio = pv(&m, "audio", "1");
    let tag = pv(&m, "tag", "src");
    let delay_ms: u64 = pv(&m, "delay_ms", "120").parse().unwrap_or(120);

    // 立即创建部分输出，用于验证取消/失败清理。
    if let Ok(mut f) = fs::File::create(&output) { let _ = f.write_all(b"partial-data"); }
    let enc_line = format!("Stream #0:0 -> #0:0 (hevc (native) -> h264 ({encoder}))\n");
    let _ = io::stderr().write_all(enc_line.as_bytes());
    let _ = io::stderr().flush();

    let steps = 12u64;
    for i in 0..steps {
        thread::sleep(Duration::from_millis((delay_ms / steps).max(2)));
        let us = ((i + 1) as f64 * dur * 1_000_000.0 / steps as f64) as u64;
        println!("out_time_us={us}");
        let _ = io::stdout().flush();
    }

    let size = arg_after(args, "-b:v")
        .and_then(|b| b.trim_end_matches('k').parse::<f64>().ok())
        .map(|kb| ((kb + if audio == "1" { 160.0 } else { 0.0 }) * dur / 8.0 * 1000.0) as u64)
        .unwrap_or(2_000_000);
    let final_text = format!("FAKEMP4 width={out_w} height={out_h} fps={fps} duration={dur} audio={audio} hdr=0 tag={tag} size={size}\n");
    if let Err(e) = fs::write(&output, final_text) { eprintln!("write output failed: {e}"); process::exit(2); }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--fake-sleep") { thread::sleep(Duration::from_secs(30)); return; }
    if args.iter().any(|a| a == "--fake-bytes") {
        let err = io::stderr();
        let mut lock = err.lock();
        for _ in 0..20000 { let _ = lock.write_all(&[0xff, 0xfe, b'\n']); }
        return;
    }
    if args.iter().any(|a| a == "-version") { println!("fake ffmpeg 9.10"); return; }
    if args.iter().any(|a| a == "-encoders") { println!(" V....D libx264\n V....D h264_amf\n A....D aac"); return; }
    if args.iter().any(|a| a == "-filters") { println!(" T. libplacebo N->V\n .S zscale V->V\n .S tonemap V->V"); return; }
    let exe = env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    if exe.contains("ffprobe") || args.iter().any(|a| a == "-print_format") { probe(&args); } else { transcode(&args); }
}
"###;

pub fn fake_tools() -> (&'static Path, &'static Path) {
    static PATHS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    let pair = PATHS.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("tvp-fake-tools-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("fake_tool.rs");
        let built = dir.join("fake_tool.exe");
        fs::write(&src, FAKE_RS).unwrap();
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let status = Command::new(rustc)
            .arg("--edition=2021")
            .arg("-C")
            .arg("opt-level=1")
            .arg(&src)
            .arg("-o")
            .arg(&built)
            .status()
            .expect("运行 rustc 编译假 ffmpeg");
        assert!(status.success(), "编译假 ffmpeg 失败");
        let ff = dir.join("ffmpeg.exe");
        let fp = dir.join("ffprobe.exe");
        fs::copy(&built, &ff).unwrap();
        fs::copy(&built, &fp).unwrap();
        (ff, fp)
    });
    (&pair.0, &pair.1)
}

pub struct TestEnv {
    pub root: PathBuf,
    pub out: PathBuf,
}

impl TestEnv {
    pub fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("tvp-it-{tag}-{}-{nanos}", std::process::id()));
        let out = root.join("out");
        fs::create_dir_all(&out).unwrap();
        Self { root, out }
    }

    pub fn write_source(&self, rel: &str, width: u32, height: u32, tag: &str) -> PathBuf {
        let p = self.root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        self.write_source_props(
            &p,
            width,
            height,
            tag,
            "duration=10 fps=24 audio=1 delay_ms=100",
        );
        p
    }

    pub fn write_source_props(&self, p: &Path, width: u32, height: u32, tag: &str, extra: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let line = format!("FAKEMP4 width={width} height={height} tag={tag} {extra}\n");
        fs::write(p, line).unwrap();
    }

    pub fn fake_app(&self, gpu: bool) -> Shared {
        let (ff, fp) = fake_tools();
        let accel = if gpu {
            Accel {
                encoder: "h264_amf".into(),
                label: "Fake AMF".into(),
                gpu: true,
                cpu_logical: 16,
                ..Default::default()
            }
        } else {
            Accel {
                encoder: String::new(),
                label: String::new(),
                gpu: false,
                cpu_logical: 16,
                ..Default::default()
            }
        };
        App::with_features(
            ff.to_path_buf(),
            fp.to_path_buf(),
            accel,
            Features {
                libplacebo: true,
                zscale: true,
                tonemap: true,
                libx264: true,
                aac: true,
            },
        )
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub fn wait_done(app: &Shared, timeout_ms: u64) -> serde_json::Value {
    let start = std::time::Instant::now();
    loop {
        let st = app.snapshot();
        if st["running"].as_bool() != Some(true) && start.elapsed().as_millis() > 120 {
            return st;
        }
        if start.elapsed().as_millis() > timeout_ms as u128 {
            app.cancel();
            panic!("等待批次结束超时，最后状态：{st}");
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

pub fn left_temp_files(dir: &Path) -> Vec<String> {
    if !dir.exists() {
        return Vec::new();
    }
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.ends_with(".part.mp4") || name.contains(".part-") || name.contains(".copy-")
        })
        .collect()
}

#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code);
        windows_sys::Win32::Foundation::CloseHandle(h);
        ok != 0 && code == 259 // STILL_ACTIVE
    }
}

#[cfg(not(windows))]
pub fn pid_alive(_pid: u32) -> bool {
    false
}
