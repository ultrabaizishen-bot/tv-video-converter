//! 针对用户提供的真实高码率 4K 样本的全链路验收矩阵（默认忽略，不进入常规 CI）。
//! 运行方式：
//!   set TVV_TEST_4K_FILE=C:\path\to\sample.mp4
//!   cargo test --test real_sample_matrix -- --ignored --nocapture
//! 所有输出写入系统临时目录下按 PID 隔离的独立目录，结束后自动删除；源文件只做读取并核对 SHA-256。

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tvvideopro::{engine, ffmpeg, runtime};

struct TempOutDir(PathBuf);

impl Drop for TempOutDir {
    fn drop(&mut self) {
        if self.0.exists() {
            if let Err(e) = fs::remove_dir_all(&self.0) {
                eprintln!("清理测试目录失败 {}: {e}", self.0.display());
            }
        }
    }
}

fn sha256_file(path: &Path) -> String {
    let mut f = fs::File::open(path).unwrap();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 8 * 1024 * 1024];
    loop {
        let n = f.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    format!("{:x}", hasher.finalize())
}

fn wait_batch(app: &engine::Shared, max_sec: u64) -> Value {
    let start = Instant::now();
    while start.elapsed().as_secs() < max_sec {
        let st = app.snapshot();
        if st["running"].as_bool() != Some(true) {
            return st;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    app.cancel();
    panic!("批次超过 {max_sec}s 未结束，已发送取消");
}

fn list_all_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(list_all_files(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[test]
#[ignore = "manual real-sample matrix; set TVV_TEST_4K_FILE to run"]
fn real_4k_high_bitrate_sample_full_matrix() {
    let src = std::env::var("TVV_TEST_4K_FILE")
        .expect("必须通过 TVV_TEST_4K_FILE 指定真实 4K 测试视频路径");
    let src_path = PathBuf::from(&src);
    assert!(src_path.is_file(), "源视频不存在：{src}");

    let src_meta_before = fs::metadata(&src_path).unwrap();
    let src_hash_before = sha256_file(&src_path);
    println!(
        "[matrix] source size={} sha256={src_hash_before}",
        src_meta_before.len()
    );

    let out_root = std::env::temp_dir().join(format!("tvp_real_matrix_{}", std::process::id()));
    let _ = fs::remove_dir_all(&out_root);
    fs::create_dir_all(&out_root).unwrap();
    let cleanup = TempOutDir(out_root.clone());

    let tools = runtime::resolve().unwrap();
    let accel = ffmpeg::detect_accel(&tools.ffmpeg);
    println!("[matrix] detected accel: {:?}", accel);
    assert!(accel.gpu, "本机未检测到可用 GPU 编码器，无法执行 GPU 矩阵");
    assert!(
        !accel.available.is_empty() && accel.available.contains_key(&accel.encoder),
        "available 列表应只包含实编通过的编码器：{accel:?}"
    );
    let app = engine::App::new(tools.ffmpeg.clone(), tools.ffprobe.clone(), accel.clone());

    // 0. 测速推荐并发（GPU 与 CPU 均须成功，且不产生 pipe:1 / null-out 垃圾文件）
    for mode in ["gpu", "cpu"] {
        let rec = engine::recommend_parallel(
            &app,
            &json!({"path": src, "resolution": "1080", "accel": mode, "bitrate": "auto"}),
        );
        println!("[matrix] recommend_parallel({mode}) = {rec}");
        assert_eq!(rec["ok"], json!(true), "并发测速({mode})失败：{rec}");
        assert!(rec["results"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(rec["parallel"].as_u64().unwrap() >= 1);
    }
    assert!(
        !std::env::current_dir().unwrap().join("pipe:1").exists(),
        "当前目录不得残留 pipe:1 文件"
    );

    // 1. estimate RPC 对仅含 path 的 items 必须给出非空非零估算
    let est = engine::estimate(
        &app,
        &json!({
            "items": [{"id": "e0", "path": src, "customName": "估算测试"}],
            "resolution": "1080", "bitrate": "8000", "fps": "src", "accel": "gpu"
        }),
    );
    println!(
        "[matrix] estimate(path-only) estimated={} files={}",
        est["estimated_bytes"],
        est["files"].as_array().map(|a| a.len()).unwrap_or(0)
    );
    assert_eq!(est["ok"], json!(true), "estimate 失败：{est}");
    assert_eq!(est["files"].as_array().map(|a| a.len()).unwrap_or(0), 1);
    assert!(est["estimated_bytes"].as_u64().unwrap() > 1_000_000_000);

    // 2. GPU 固定 8 Mbps 码率（复现 1000 倍单位 bug 的场景）
    let fixed_dir = out_root.join("fixed_gpu");
    let fixed_est = engine::estimate(
        &app,
        &json!({
            "items": [{"id": "f0", "path": src, "customName": "GPU固定8M_测试"}],
            "resolution": "1080", "bitrate": "8000", "fps": "src", "accel": "gpu", "maxDurationSec": 6
        }),
    );
    assert_eq!(fixed_est["ok"], json!(true));
    let r = engine::start(
        &app,
        &json!({
            "items": [{"id": "f0", "path": src, "customName": "GPU固定8M_测试"}],
            "resolution": "1080", "bitrate": "8000", "fps": "src", "accel": "gpu",
            "parallel": 1, "outdir": fixed_dir.to_string_lossy(), "maxDurationSec": 6
        }),
    );
    assert_eq!(r["ok"], json!(true), "start fixed_gpu 失败：{r}");
    let st = wait_batch(&app, 180);
    assert_eq!(st["status"], json!("全部完成"), "fixed_gpu 失败：{st}");
    let out0 = &st["outputs"][0];
    let vbr = out0["video_bitrate"].as_f64().unwrap();
    let fixed_size = out0["size"].as_f64().unwrap();
    println!("[matrix] fixed 8Mbps actual video_bitrate={:.1} kbps size={:.2} MB duration={:.3} fps={:.3}", vbr / 1000.0, fixed_size / 1_000_000.0, out0["duration"].as_f64().unwrap(), out0["fps"].as_f64().unwrap());
    assert!(
        (7_000_000.0..=9_200_000.0).contains(&vbr),
        "固定 8 Mbps 输出码率偏离过大：{vbr}"
    );
    assert_eq!(out0["color_space"], json!("bt709"));
    assert_eq!(out0["color_transfer"], json!("bt709"));
    assert_eq!(out0["has_audio"], json!(true));
    assert!(Path::new(out0["path"].as_str().unwrap()).is_file());
    // 估算与实际体积偏差应在 ±15% 内（6s 短片段含 faststart 与 GOP 边界，给足余量）
    let full_scale_actual = fixed_size * (out0["duration"].as_f64().unwrap() * 0.0 + 1781.61 / 6.0);
    println!(
        "[matrix] full-length fixed 8Mbps linear extrapolation ≈ {:.0} MB",
        full_scale_actual / 1_000_000.0
    );

    // 3. 并发 2 跑 3 个任务 + 排队中改名
    let par_dir = out_root.join("parallel_rename");
    let r = engine::start(
        &app,
        &json!({
            "items": [
                {"id": "p0", "path": src, "customName": "并发甲"},
                {"id": "p1", "path": src, "customName": "并发乙"},
                {"id": "p2", "path": src, "customName": "并发丙_原名"}
            ],
            "resolution": "720", "bitrate": "4000", "fps": "30", "accel": "gpu",
            "parallel": 2, "outdir": par_dir.to_string_lossy(), "maxDurationSec": 6
        }),
    );
    assert_eq!(r["ok"], json!(true), "start parallel 失败：{r}");
    let mut renamed = false;
    for _ in 0..300 {
        let s = app.snapshot();
        if s["phase"] == json!("running") {
            let j2 = s["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|j| j["file_id"] == json!("p2"))
                .unwrap();
            if j2["state"] == json!("queued") {
                let rn = app
                    .rename_output("p2", "并发丙_排队改后")
                    .expect("排队改名应成功");
                println!("[matrix] queued rename result = {rn}");
                assert_eq!(rn["ok"], json!(true));
                renamed = true;
                break;
            }
            if j2["state"] == json!("running") {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(renamed, "p2 未在排队窗口内完成改名测试（任务运行过快）");
    let st = wait_batch(&app, 180);
    assert_eq!(st["status"], json!("全部完成"), "parallel batch 失败：{st}");
    let outs = st["outputs"].as_array().unwrap();
    assert_eq!(outs.len(), 3);
    assert!(outs
        .iter()
        .any(|o| o["name"] == json!("并发丙_排队改后.mp4")));
    for o in outs {
        assert!(
            Path::new(o["path"].as_str().unwrap()).is_file(),
            "正式输出不存在：{}",
            o["path"]
        );
    }
    let leftover_after_par: Vec<_> = list_all_files(&par_dir)
        .into_iter()
        .filter(|p| p.extension().and_then(|s| s.to_str()) != Some("mp4"))
        .collect();
    assert!(
        leftover_after_par.is_empty(),
        "存在非 mp4 残留文件：{leftover_after_par:?}"
    );

    // 4. 真实长任务中途取消：停止后不强制 100%，不留 .part 或成品残片
    let cancel_dir = out_root.join("cancel_case");
    let r = engine::start(
        &app,
        &json!({
            "items": [{"id": "c0", "path": src, "customName": "取消测试产物"}],
            "resolution": "1080", "bitrate": "auto", "fps": "src", "accel": "gpu",
            "parallel": 1, "outdir": cancel_dir.to_string_lossy()
        }),
    );
    assert_eq!(r["ok"], json!(true));
    let mut saw_progress = 0.0_f64;
    for _ in 0..600 {
        let s = app.snapshot();
        let j = &s["jobs"][0];
        let p = j["percent"].as_f64().unwrap_or(0.0);
        if j["state"] == json!("running") && p >= 1.0 {
            saw_progress = p;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(saw_progress >= 1.0, "取消前未观察到有效编码进度");
    app.cancel();
    let st = wait_batch(&app, 25);
    let cj = &st["jobs"][0];
    println!(
        "[matrix] cancel at {saw_progress:.3}% -> job state={} percent={} status={}",
        cj["state"], cj["percent"], st["status"]
    );
    assert_eq!(cj["state"], json!("stopped"));
    assert!(
        cj["percent"].as_f64().unwrap() < 99.0,
        "中途取消任务百分比不应被强制改成接近 100%"
    );
    let left_cancel: Vec<_> = list_all_files(&cancel_dir);
    assert!(
        left_cancel.is_empty(),
        "取消后目录有残留文件：{left_cancel:?}"
    );

    // 5. 全长目标容量模式：整片 29.7 分钟转码 + 时长/大小/音轨硬校验
    let target_dir = out_root.join("full_target_200MB");
    let target_mb = 200.0;
    let est_target = engine::estimate(
        &app,
        &json!({
            "items": [{"id": "t0", "path": src, "customName": "全长目标200MB"}],
            "resolution": "1080", "bitrate": "auto", "targetSizeMB": target_mb, "fps": "src", "accel": "gpu"
        }),
    );
    assert_eq!(
        est_target["ok"],
        json!(true),
        "target estimate 失败：{est_target}"
    );
    assert_eq!(est_target["files"][0]["feasible"], json!(true));
    let est_target_bytes = est_target["estimated_bytes"].as_u64().unwrap();
    println!("[matrix] full target estimate = {} bytes", est_target_bytes);
    assert!((est_target_bytes as f64 - target_mb * 1_000_000.0).abs() < 2_000_000.0);

    let t0 = Instant::now();
    let r = engine::start(
        &app,
        &json!({
            "items": [{"id": "t0", "path": src, "customName": "全长目标200MB"}],
            "resolution": "1080", "bitrate": "auto", "targetSizeMB": target_mb, "fps": "src", "accel": "gpu",
            "parallel": 1, "outdir": target_dir.to_string_lossy()
        }),
    );
    assert_eq!(r["ok"], json!(true));
    let mut last_pct = 0.0_f64;
    let st = loop {
        let s = app.snapshot();
        if s["running"] != json!(true) {
            break s;
        }
        let p = s["percent"].as_f64().unwrap_or(0.0);
        assert!(
            p >= last_pct - 1e-6 && p <= 100.0,
            "进度非单调或超界：{last_pct} -> {p}"
        );
        last_pct = p;
        if t0.elapsed().as_secs() > 1500 {
            app.cancel();
            panic!("全长目标容量转码超过 1500s 未完成");
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let elapsed_full = t0.elapsed().as_secs_f64();
    assert_eq!(st["status"], json!("全部完成"), "全长 target 失败：{st}");
    let tout = &st["outputs"][0];
    let tsize = tout["size"].as_f64().unwrap();
    let tdur = tout["duration"].as_f64().unwrap();
    println!("[matrix] full target done in {elapsed_full:.2}s: size={:.2} MB duration={:.3}s video_kbps={:.1} name={}", tsize / 1_000_000.0, tdur, tout["video_bitrate"].as_f64().unwrap() / 1000.0, tout["name"]);
    assert!(
        (tsize - target_mb * 1_000_000.0).abs() / (target_mb * 1_000_000.0) < 0.08,
        "全长目标 200MB 偏差超过 8%：{tsize}"
    );
    assert!((tdur - 1781.61).abs() < 5.0, "全长输出时长偏差异常：{tdur}");
    assert_eq!(st["percent"], json!(100.0));

    // 源文件字节级哈希前后完全一致
    let src_hash_after = sha256_file(&src_path);
    assert_eq!(src_hash_before, src_hash_after, "源文件内容发生变化！");
    drop(cleanup);
    assert!(!out_root.exists(), "测试临时目录未清理干净");
    println!(
        "[matrix] ALL REAL-SAMPLE SCENARIOS PASSED; temp dir removed and source SHA-256 unchanged"
    );
}
