//! 真实 4K 样本实时 ETA 预测精度验收（默认忽略，不进入常规 CI）。
//! 运行：
//!   set TVV_TEST_4K_FILE=C:\path\to\sample.mp4
//!   cargo test --test real_sample_eta -- --ignored --nocapture --test-threads=1
//! 所有输出写系统临时目录并在结束时清理；源文件只读。

use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tvvideopro::{engine, ffmpeg, runtime};

struct TempOutDir(PathBuf);

impl Drop for TempOutDir {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

struct RunReport {
    actual_sec: f64,
    first_eta_sec: Option<f64>,
    first_eta_at_progress: Option<f64>,
    eta_seen_for_all_running: bool,
    queued_eta_seen: bool,
    checkpoint_errors: Vec<(f64, Option<f64>, f64)>, // (percent, eta, error_pct)
    final_elapsed: Option<f64>,
    final_speed: Option<f64>,
    status: String,
}

fn run_and_observe(app: &engine::Shared, payload: Value, checkpoints: &[f64]) -> RunReport {
    let start = Instant::now();
    let started = engine::start(app, &payload);
    assert_eq!(started["ok"], json!(true), "start 失败：{started}");
    let mut first_eta_sec = None;
    let mut first_eta_at_progress = None;
    let mut eta_seen_for_all_running = true;
    let mut queued_eta_seen = false;
    let mut seen_checkpoints: Vec<f64> = Vec::new();
    let mut cp_samples: Vec<(f64, f64, f64)> = Vec::new(); // (percent, wall_sec, eta)
    let final_state: Value;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let st = app.snapshot();
        let wall = start.elapsed().as_secs_f64();
        if st["running"] != json!(true) {
            final_state = st;
            break;
        }
        let pct = st["percent"].as_f64().unwrap_or(0.0);
        let eta = st["eta_seconds"].as_f64();
        if eta.is_some() && first_eta_sec.is_none() {
            first_eta_sec = Some(wall);
            first_eta_at_progress = Some(pct);
        }
        if let Some(jobs) = st["jobs"].as_array() {
            let warmup_done = first_eta_sec.is_some_and(|t| wall - t > 2.0);
            for j in jobs {
                if warmup_done && j["state"] == json!("running") && j["eta_seconds"].is_null() {
                    eta_seen_for_all_running = false;
                }
                if j["state"] == json!("queued") && j["eta_seconds"].is_number() {
                    queued_eta_seen = true;
                }
            }
        }
        if first_eta_sec.is_none() && eta.is_none() {
            eta_seen_for_all_running = true;
        }
        for cp in checkpoints {
            if pct >= *cp && !seen_checkpoints.iter().any(|c| (c - cp).abs() < 0.01) {
                if let Some(eta_s) = eta {
                    seen_checkpoints.push(*cp);
                    cp_samples.push((pct, wall, eta_s));
                }
            }
        }
        if wall > 600.0 {
            app.cancel();
            panic!("ETA 测试超时");
        }
    }
    let actual_sec = start.elapsed().as_secs_f64();
    let final_elapsed = final_state["elapsed_sec"].as_f64();
    let final_speed = final_state["speed_x"].as_f64();
    let checkpoint_errors = cp_samples
        .into_iter()
        .map(|(pct, wall, eta)| {
            let predicted_total = wall + eta;
            let err = ((predicted_total - actual_sec).abs() / actual_sec) * 100.0;
            (pct, Some(eta), err)
        })
        .collect();
    RunReport {
        actual_sec,
        first_eta_sec,
        first_eta_at_progress,
        eta_seen_for_all_running,
        queued_eta_seen,
        checkpoint_errors,
        final_elapsed,
        final_speed,
        status: final_state["status"].as_str().unwrap_or("").to_string(),
    }
}

#[test]
#[ignore = "manual real-sample ETA validation; set TVV_TEST_4K_FILE to run"]
fn real_4k_eta_prediction_accuracy() {
    let src = std::env::var("TVV_TEST_4K_FILE")
        .expect("必须通过 TVV_TEST_4K_FILE 指定真实 4K 测试视频路径");
    assert!(std::path::Path::new(&src).is_file(), "源视频不存在：{src}");
    let tools = runtime::resolve().unwrap();
    let accel = ffmpeg::detect_accel(&tools.ffmpeg);
    assert!(accel.gpu, "需要 GPU 编码器进行 ETA 验收");
    let app = engine::App::new(tools.ffmpeg.clone(), tools.ffprobe.clone(), accel.clone());

    let root = std::env::temp_dir().join(format!("tvp_eta_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let cleanup = TempOutDir(root.clone());

    // 先校验新的“测速推荐并发”持续吞吐是否与真实长片段持续速率一致。
    let rec = engine::recommend_parallel(
        &app,
        &json!({
            "path": src, "resolution": "1080", "accel": "gpu", "bitrate": "auto",
            "fps": "src", "speedMode": "balanced"
        }),
    );
    println!("ETA_RECOMMEND {rec}");
    assert_eq!(rec["ok"], json!(true), "recommend_parallel 失败：{rec}");
    let rec_single = rec["results"]
        .as_array()
        .and_then(|a| a.iter().find(|r| r["parallel"] == json!(1)))
        .and_then(|r| r["speed_x"].as_f64())
        .expect("缺少并发 1 的测速结果");

    // 场景 1：单文件 120 秒 1080p60 均衡档
    let dir1 = root.join("single");
    fs::create_dir_all(&dir1).unwrap();
    let r1 = run_and_observe(
        &app,
        json!({
            "items": [{"id": "s0", "path": src, "customName": "eta_single"}],
            "resolution": "1080", "bitrate": "auto", "fps": "src",
            "accel": "gpu", "speedMode": "balanced", "parallel": 1,
            "outdir": dir1.to_string_lossy(), "maxDurationSec": 120.0
        }),
        &[10.0, 25.0, 50.0, 75.0],
    );
    println!(
        "ETA_ROW {}",
        json!({
            "scenario": "single_1080p60_balanced_gpu_120s",
            "status": r1.status,
            "actual_sec": (r1.actual_sec * 10.0).round() / 10.0,
            "first_eta_at_sec": r1.first_eta_sec,
            "first_eta_progress": r1.first_eta_at_progress,
            "eta_seen_for_all_running": r1.eta_seen_for_all_running,
            "checkpoint_errors_pct": r1.checkpoint_errors.iter().map(|(p, _, e)| json!({"pct": p, "err_pct": (e * 10.0).round() / 10.0})).collect::<Vec<_>>(),
            "final_elapsed": r1.final_elapsed,
            "final_speed_x": r1.final_speed,
        })
    );
    assert_eq!(r1.status, "全部完成");
    assert!(
        r1.first_eta_sec.is_some() && r1.first_eta_at_progress.unwrap() <= 15.0,
        "ETA 应在开始后早期（≤15% 进度）出现：{:?}",
        r1.first_eta_at_progress
    );
    assert!(r1.eta_seen_for_all_running, "运行中任务的 ETA 不应缺失");
    assert!(r1.checkpoint_errors.len() >= 2, "至少应采集 2 个进度检查点");
    for (pct, _, err) in &r1.checkpoint_errors {
        // 片源不同段落复杂度变化会让早期 ETA 波动；中后期要求更严格。
        let limit = if *pct >= 50.0 {
            12.0
        } else if *pct >= 30.0 {
            22.0
        } else {
            35.0
        };
        assert!(
            *err <= limit,
            "单文件进度 {pct}% 时 ETA 预测总耗时误差 {err:.1}% 超过 {limit}%"
        );
    }
    // 测速基准的持续吞吐与 120 秒长片段实际有效吞吐（含启动/校验开销）应接近。
    let actual_sustained = 120.0 / (r1.actual_sec - 1.8).max(1.0);
    let rel_diff = (rec_single - actual_sustained).abs() / actual_sustained;
    println!(
        "ETA_RATE_CHECK recommend_parallel_single={rec_single:.2}x actual_sustained~{actual_sustained:.2}x diff={:.1}%",
        rel_diff * 100.0
    );
    assert!(
        rel_diff <= 0.25,
        "测速推荐并发给出的持续吞吐 {rec_single:.2}× 与长片段实测 {actual_sustained:.2}× 偏差过大（{:.1}%）",
        rel_diff * 100.0
    );

    // 场景 2：3 文件 2 并发（含排队任务）720p30 极速档
    let dir2 = root.join("batch");
    fs::create_dir_all(&dir2).unwrap();
    let r2 = run_and_observe(
        &app,
        json!({
            "items": [
                {"id": "b0", "path": src, "customName": "eta_batch_0"},
                {"id": "b1", "path": src, "customName": "eta_batch_1"},
                {"id": "b2", "path": src, "customName": "eta_batch_2"}
            ],
            "resolution": "720", "bitrate": "auto", "fps": "30",
            "accel": "gpu", "speedMode": "fast", "parallel": 2,
            "outdir": dir2.to_string_lossy(), "maxDurationSec": 30.0
        }),
        &[15.0, 35.0, 60.0],
    );
    println!(
        "ETA_ROW {}",
        json!({
            "scenario": "batch3_parallel2_720p30_fast_gpu_30s_each",
            "status": r2.status,
            "actual_sec": (r2.actual_sec * 10.0).round() / 10.0,
            "first_eta_at_sec": r2.first_eta_sec,
            "first_eta_progress": r2.first_eta_at_progress,
            "queued_eta_seen": r2.queued_eta_seen,
            "checkpoint_errors_pct": r2.checkpoint_errors.iter().map(|(p, _, e)| json!({"pct": p, "err_pct": (e * 10.0).round() / 10.0})).collect::<Vec<_>>(),
            "final_elapsed": r2.final_elapsed,
            "final_speed_x": r2.final_speed,
        })
    );
    assert_eq!(r2.status, "全部完成");
    assert!(r2.first_eta_sec.is_some(), "并发批次应显示 ETA");
    assert!(r2.queued_eta_seen, "排队任务应获得各自的剩余时间估算");
    for (pct, _, err) in &r2.checkpoint_errors {
        // 多文件调度切换点附近允许更宽误差。
        assert!(
            *err <= 30.0,
            "并发批次进度 {pct}% 时 ETA 误差 {err:.1}% 超过 30%"
        );
    }

    // 场景 3：目标容量 CBR 模式（200 MB 计划的 90 秒片段）
    let dir3 = root.join("target");
    fs::create_dir_all(&dir3).unwrap();
    let r3 = run_and_observe(
        &app,
        json!({
            "items": [{"id": "t0", "path": src, "customName": "eta_target"}],
            "resolution": "1080", "bitrate": "auto", "targetSizeMB": 200.0,
            "fps": "src", "accel": "gpu", "speedMode": "balanced", "parallel": 1,
            "outdir": dir3.to_string_lossy(), "maxDurationSec": 90.0
        }),
        &[25.0, 50.0, 75.0],
    );
    println!(
        "ETA_ROW {}",
        json!({
            "scenario": "single_target200MB_cbr_gpu_90s",
            "status": r3.status,
            "actual_sec": (r3.actual_sec * 10.0).round() / 10.0,
            "first_eta_at_sec": r3.first_eta_sec,
            "first_eta_progress": r3.first_eta_at_progress,
            "checkpoint_errors_pct": r3.checkpoint_errors.iter().map(|(p, _, e)| json!({"pct": p, "err_pct": (e * 10.0).round() / 10.0})).collect::<Vec<_>>(),
            "final_elapsed": r3.final_elapsed,
            "final_speed_x": r3.final_speed,
        })
    );
    assert_eq!(r3.status, "全部完成");
    assert!(r3.first_eta_sec.is_some(), "CBR 目标容量模式应显示 ETA");
    for (pct, _, err) in &r3.checkpoint_errors {
        let limit = if *pct >= 50.0 { 18.0 } else { 25.0 };
        assert!(
            *err <= limit,
            "CBR 模式进度 {pct}% 时 ETA 误差 {err:.1}% 超过 {limit}%"
        );
    }

    drop(cleanup);
    assert!(!root.exists(), "临时目录应已清理");
    println!("ETA_TEST_DONE");
}
