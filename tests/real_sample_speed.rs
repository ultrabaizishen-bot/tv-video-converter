//! 真实 4K 样本提速与画质基准（默认忽略，不进入常规 CI）。
//! 运行：
//!   set TVV_TEST_4K_FILE=C:\path\to\sample.mp4
//!   cargo test --test real_sample_speed -- --ignored --nocapture --test-threads=1
//! 每个场景只转 8 秒片段到系统临时目录，测速并从 stderr 解析 SSIM（参考：源按 Lanczos 缩放到输出尺寸）。

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use tvvideopro::{engine, ffmpeg, runtime};

struct TempOutDir(PathBuf);

impl Drop for TempOutDir {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn wait_batch(app: &engine::Shared, max_sec: u64) -> Value {
    let start = Instant::now();
    while start.elapsed().as_secs() < max_sec {
        let st = app.snapshot();
        if st["running"].as_bool() != Some(true) {
            return st;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    app.cancel();
    panic!("场景超过 {max_sec}s 未结束");
}

fn parse_ssim(text: &str) -> Option<f64> {
    let idx = text.rfind("All:")?;
    let rest = &text[idx + 4..];
    let num: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    num.parse::<f64>().ok()
}

fn measure_ssim(ffmpeg: &Path, src: &str, output: &Path, w: u32, h: u32, fps: f64) -> Option<f64> {
    let fps_txt = format!("{fps:.3}");
    let ref_chain = if (w, h) == (3840, 2160) {
        format!("[0:v]fps={fps_txt},format=yuv420p[ref]")
    } else {
        format!(
            "[0:v]fps={fps_txt},scale={w}:{h}:flags=lanczos:in_color_matrix=auto:out_color_matrix=bt709:in_range=auto:out_range=tv,format=yuv420p[ref]"
        )
    };
    let graph = format!("{ref_chain};[1:v]format=yuv420p[dis];[ref][dis]ssim");
    let out = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-i",
            src,
            "-i",
            &output.to_string_lossy(),
            "-filter_complex",
            &graph,
            "-t",
            "8",
            "-f",
            "null",
            "-",
        ])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    parse_ssim(&text)
}

#[test]
#[ignore = "manual real-sample speed benchmark; set TVV_TEST_4K_FILE to run"]
fn real_4k_speed_and_quality_scenarios() {
    let src = std::env::var("TVV_TEST_4K_FILE")
        .expect("必须通过 TVV_TEST_4K_FILE 指定真实 4K 测试视频路径");
    assert!(Path::new(&src).is_file(), "源视频不存在：{src}");
    let tools = runtime::resolve().unwrap();
    let accel = ffmpeg::detect_accel(&tools.ffmpeg);
    let app = engine::App::new(tools.ffmpeg.clone(), tools.ffprobe.clone(), accel.clone());

    let root = std::env::temp_dir().join(format!("tvp_speed_bench_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let cleanup = TempOutDir(root.clone());

    struct Scenario {
        tag: &'static str,
        res: &'static str,
        fps: &'static str,
        bitrate: &'static str,
        accel: &'static str,
        speed_mode: &'static str,
        ow: u32,
        oh: u32,
        ofps: f64,
    }
    let scenarios = [
        Scenario {
            tag: "1080p60_balanced_gpu",
            res: "1080",
            fps: "src",
            bitrate: "auto",
            accel: "gpu",
            speed_mode: "balanced",
            ow: 1920,
            oh: 1080,
            ofps: 60.0,
        },
        Scenario {
            tag: "1080p60_fast_gpu",
            res: "1080",
            fps: "src",
            bitrate: "auto",
            accel: "gpu",
            speed_mode: "fast",
            ow: 1920,
            oh: 1080,
            ofps: 60.0,
        },
        Scenario {
            tag: "1080p30_balanced_gpu",
            res: "1080",
            fps: "30",
            bitrate: "auto",
            accel: "gpu",
            speed_mode: "balanced",
            ow: 1920,
            oh: 1080,
            ofps: 30.0,
        },
        Scenario {
            tag: "1080p30_fast_gpu",
            res: "1080",
            fps: "30",
            bitrate: "auto",
            accel: "gpu",
            speed_mode: "fast",
            ow: 1920,
            oh: 1080,
            ofps: 30.0,
        },
        Scenario {
            tag: "720p30_balanced_gpu",
            res: "720",
            fps: "30",
            bitrate: "auto",
            accel: "gpu",
            speed_mode: "balanced",
            ow: 1280,
            oh: 720,
            ofps: 30.0,
        },
        Scenario {
            tag: "4k60_balanced_gpu",
            res: "2160",
            fps: "src",
            bitrate: "auto",
            accel: "gpu",
            speed_mode: "balanced",
            ow: 3840,
            oh: 2160,
            ofps: 60.0,
        },
        Scenario {
            tag: "1080p60_8M_gpu",
            res: "1080",
            fps: "src",
            bitrate: "8000",
            accel: "gpu",
            speed_mode: "balanced",
            ow: 1920,
            oh: 1080,
            ofps: 60.0,
        },
        Scenario {
            tag: "1080p30_balanced_cpu",
            res: "1080",
            fps: "30",
            bitrate: "auto",
            accel: "cpu",
            speed_mode: "balanced",
            ow: 1920,
            oh: 1080,
            ofps: 30.0,
        },
        Scenario {
            tag: "1080p30_fast_cpu",
            res: "1080",
            fps: "30",
            bitrate: "auto",
            accel: "cpu",
            speed_mode: "fast",
            ow: 1920,
            oh: 1080,
            ofps: 30.0,
        },
        Scenario {
            tag: "720p30_fast_cpu",
            res: "720",
            fps: "30",
            bitrate: "auto",
            accel: "cpu",
            speed_mode: "fast",
            ow: 1280,
            oh: 720,
            ofps: 30.0,
        },
    ];

    let content_sec = 8.0;
    for sc in scenarios {
        let tag = sc.tag;
        if sc.accel == "gpu" && !accel.gpu {
            println!("SPEED_SKIP {tag}: 无 GPU");
            continue;
        }
        let dir = root.join(tag);
        fs::create_dir_all(&dir).unwrap();
        let payload = json!({
            "items": [{"id": tag, "path": src, "customName": format!("speed_{tag}")}],
            "resolution": sc.res,
            "bitrate": sc.bitrate,
            "fps": sc.fps,
            "accel": sc.accel,
            "speedMode": sc.speed_mode,
            "parallel": 1,
            "outdir": dir.to_string_lossy(),
            "maxDurationSec": content_sec,
        });
        let started = engine::start(&app, &payload);
        assert_eq!(started["ok"], json!(true), "{tag} start 失败：{started}");
        let t0 = Instant::now();
        let st = wait_batch(&app, 180);
        let elapsed = t0.elapsed().as_secs_f64();
        if st["status"] != json!("全部完成") {
            println!(
                "SPEED_ROW {}",
                json!({"tag": tag, "ok": false, "status": st["status"], "jobs": st["jobs"]})
            );
            continue;
        }
        let out = &st["outputs"][0];
        let path = PathBuf::from(out["path"].as_str().unwrap());
        let size_mb = out["size"].as_f64().unwrap() / 1_000_000.0;
        let vkbps = out["video_bitrate"].as_f64().unwrap() / 1000.0;
        let ssim = measure_ssim(&tools.ffmpeg, &src, &path, sc.ow, sc.oh, sc.ofps);
        let row = json!({
            "tag": tag,
            "ok": true,
            "elapsed_sec": (elapsed * 100.0).round() / 100.0,
            "speed_x": ((content_sec / elapsed) * 100.0).round() / 100.0,
            "size_mb": (size_mb * 100.0).round() / 100.0,
            "video_kbps": (vkbps * 10.0).round() / 10.0,
            "out_fps": out["fps"],
            "duration": out["duration"],
            "ssim": ssim.map(|v| (v * 100000.0).round() / 100000.0),
        });
        println!("SPEED_ROW {row}");
    }
    drop(cleanup);
    println!("SPEED_DONE");
}
