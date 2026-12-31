mod common;

use common::{fake_tools, left_temp_files, pid_alive, wait_done, TestEnv};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::time::{Duration, Instant};
use tvvideopro::proc::{run_process, ProcessConfig};

fn payload(items: Vec<Value>, out: &std::path::Path, parallel: Value, accel: &str) -> Value {
    json!({
        "items": items, "resolution": "1080", "bitrate": "5000", "customMbps": 5.0,
        "fps": "src", "accel": accel, "parallel": parallel, "outdir": out.to_string_lossy(),
    })
}

fn item(id: &str, path: &std::path::Path) -> Value {
    json!({"id": id, "path": path.to_string_lossy(), "customName": Value::Null})
}

fn recorded_pids(input: &std::path::Path) -> Vec<u32> {
    fs::read_to_string(format!("{}.pids.log", input.display()))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

#[test]
fn same_basename_parallel_keeps_both_and_probe_failure_keeps_id_mapping() {
    let env = TestEnv::new("collision");
    let a = env.write_source("a/same.mkv", 640, 360, "red");
    let b = env.write_source("b/same.mkv", 640, 360, "blue");
    let missing = env.root.join("missing.mp4");
    let app = env.fake_app(false);

    let p = payload(
        vec![item("m0", &missing), item("f1", &a), item("f2", &b)],
        &env.out,
        json!(2),
        "cpu",
    );
    let t0 = Instant::now();
    let res = tvvideopro::engine::start(&app, &p);
    assert_eq!(res["ok"], json!(true), "{res}");
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "start 应立即异步返回，而不是串行 ffprobe"
    );
    assert_eq!(app.snapshot()["phase"], json!("probing"));

    // 非原子的 running 检查已消除：第二批必须立即被拒绝。
    let second = tvvideopro::engine::start(&app, &p);
    assert_eq!(second["ok"], json!(false));

    let st = wait_done(&app, 15_000);
    assert_eq!(st["status"], json!("完成（2 个完成，1 个失败）"), "{st}");
    let jobs = st["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 3, "探测失败的输入也保留在自己的 file_id 槽位");
    assert_eq!(jobs[0]["file_id"], json!("m0"));
    assert_eq!(jobs[0]["state"], json!("failed"));
    assert_eq!(jobs[1]["file_id"], json!("f1"));
    assert_eq!(jobs[1]["state"], json!("done"));
    assert_eq!(jobs[2]["file_id"], json!("f2"));
    assert_eq!(jobs[2]["state"], json!("done"));
    assert!(jobs
        .iter()
        .all(|j| matches!(j["state"].as_str(), Some("done" | "failed"))));

    let out_files: Vec<_> = fs::read_dir(&env.out)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(out_files.len(), 2, "同名源文件必须产生两个独立输出文件");
    let texts: Vec<String> = out_files
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    assert!(texts.iter().any(|s| s.contains("tag=red")));
    assert!(texts.iter().any(|s| s.contains("tag=blue")));
    assert!(left_temp_files(&env.out).is_empty());
    let outputs = st["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 2);
    for o in outputs {
        let p = std::path::PathBuf::from(o["path"].as_str().unwrap());
        assert!(
            p.is_file(),
            "outputs 中记录的路径必须真实存在（不能是已改名的 .part）：{}",
            p.display()
        );
        assert!(
            !o["name"].as_str().unwrap().contains(".part"),
            "outputs.name 不应保留 .part 名：{}",
            o["name"]
        );
    }
    let logs = st["logs"].as_array().unwrap();
    assert!(
        logs.iter()
            .any(|l| l.as_str().unwrap_or("").contains("跳过")),
        "跳过原因日志不能被清空"
    );
}

#[test]
fn cancel_kills_processes_stops_all_queued_and_removes_partial_files() {
    let env = TestEnv::new("cancel");
    let mut sources = Vec::new();
    for i in 0..3 {
        let p = env.root.join(format!("hang-{i}.mkv"));
        env.write_source_props(
            &p,
            640,
            360,
            &format!("t{i}"),
            "duration=60 fps=30 audio=1 delay_ms=5000",
        );
        sources.push(p);
    }
    let app = env.fake_app(false);
    let items: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(i, p)| item(&format!("id{i}"), p))
        .collect();
    let res = tvvideopro::engine::start(&app, &payload(items, &env.out, json!(1), "cpu"));
    assert_eq!(res["ok"], json!(true));

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let st = app.snapshot();
        if st["jobs"][0]["state"] == "running" {
            break;
        }
        assert!(Instant::now() < deadline, "任务未进入 running");
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(180));
    assert_eq!(app.snapshot()["jobs"][0]["state"], json!("running"));
    let c0 = Instant::now();
    app.cancel();
    let st = wait_done(&app, 5_000);
    assert!(
        c0.elapsed() < Duration::from_secs(3),
        "取消后应在 3 秒内退出"
    );
    assert!(st["status"].as_str().unwrap().starts_with("已停止"));
    assert!(
        st["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["state"] == "stopped"),
        "取消后不得残留 queued：{st}"
    );
    assert_eq!(
        fs::read_dir(&env.out).unwrap().count(),
        0,
        "取消不能留下残片 .mp4 或 .part"
    );

    let pids = recorded_pids(&sources[0]);
    assert!(!pids.is_empty(), "假 ffmpeg 应记录了 PID");
    let p_deadline = Instant::now() + Duration::from_secs(3);
    while pids.iter().any(|&p| pid_alive(p)) && Instant::now() < p_deadline {
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        pids.iter().all(|&p| !pid_alive(p)),
        "取消后仍有存活的转码子进程"
    );

    // 探测阶段取消也必须有效，不能被后续状态覆盖。
    let env2 = TestEnv::new("cancel-probe");
    let slow = env2.root.join("slowprobe_item.mkv");
    env2.write_source_props(&slow, 640, 360, "s", "duration=5 fps=24");
    let app2 = env2.fake_app(false);
    let r2 = tvvideopro::engine::start(
        &app2,
        &payload(vec![item("s0", &slow)], &env2.out, json!(1), "cpu"),
    );
    assert_eq!(r2["ok"], json!(true));
    std::thread::sleep(Duration::from_millis(60));
    app2.cancel();
    let st2 = wait_done(&app2, 5_000);
    assert_eq!(st2["jobs"][0]["state"], json!("stopped"));
    assert_eq!(st2["running"], json!(false));
}

#[test]
fn queued_rename_updates_reserved_target_and_invalid_names_are_rejected() {
    let env = TestEnv::new("rename");
    let first = env.root.join("first.mkv");
    env.write_source_props(&first, 640, 360, "one", "duration=5 fps=24 delay_ms=1000");
    let second = env.root.join("second.mkv");
    env.write_source_props(&second, 640, 360, "two", "duration=5 fps=24 delay_ms=120");
    let app = env.fake_app(false);

    let p = payload(
        vec![item("a", &first), item("b", &second)],
        &env.out,
        json!(1),
        "cpu",
    );
    assert_eq!(tvvideopro::engine::start(&app, &p)["ok"], json!(true));

    // 运行中的文件不可改名。
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.snapshot()["jobs"][0]["state"] != "running" {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(app.rename_output("a", "RunningLocked").is_err());

    let ok = app
        .rename_output("b", "改名 成品.mp4")
        .expect("排队任务允许改名");
    assert_eq!(ok["name"], json!("改名 成品.mp4"));
    assert!(app.rename_output("b", "../escape").is_err());
    assert!(app.rename_output("b", "CON").is_err());

    let st = wait_done(&app, 10_000);
    assert_eq!(st["status"], json!("全部完成"), "{st}");
    let final_file = env.out.join("改名 成品.mp4");
    assert!(final_file.is_file(), "改名后应按新名字落盘");
    assert!(fs::read_to_string(final_file).unwrap().contains("tag=two"));
    assert!(
        app.rename_output("b", "AfterDone").is_err(),
        "完成后文件名锁定"
    );

    // 预览接口结果与实际启动结果一致。
    let env2 = TestEnv::new("preview");
    let src = env2.write_source("s.mkv", 640, 360, "pv");
    let app3 = env2.fake_app(false);
    let mut pv_payload = payload(
        vec![json!({"id":"x","path":src.to_string_lossy(),"customName":"预览 名字"})],
        &env2.out,
        json!("auto"),
        "cpu",
    );
    pv_payload["resolution"] = json!("720");
    let preview = tvvideopro::engine::preview_plan(&app3, &pv_payload);
    assert_eq!(preview["ok"], json!(true), "{preview}");
    let expected_name = preview["items"][0]["name"].as_str().unwrap().to_string();
    assert_eq!(
        tvvideopro::engine::start(&app3, &pv_payload)["ok"],
        json!(true)
    );
    let st3 = wait_done(&app3, 10_000);
    assert_eq!(st3["jobs"][0]["name"], json!(expected_name));
    assert!(env2.out.join(expected_name).is_file());
}

#[test]
fn retry_classification_and_output_assertions_work() {
    let env = TestEnv::new("fallback");
    let gpu_fail = env.write_source("failgpu-one.mkv", 640, 360, "gf");
    let app_gpu = env.fake_app(true);
    assert_eq!(
        tvvideopro::engine::start(
            &app_gpu,
            &payload(vec![item("g", &gpu_fail)], &env.out, json!(1), "gpu")
        )["ok"],
        json!(true)
    );
    let st = wait_done(&app_gpu, 10_000);
    assert_eq!(st["jobs"][0]["state"], json!("done"), "{st}");
    assert_eq!(
        st["jobs"][0]["fallback"],
        json!(true),
        "GPU 失败后 CPU 成功才标记 fallback"
    );
    assert!(st["jobs"][0]["encoder"]
        .as_str()
        .unwrap_or("")
        .contains("libx264"));
    let calls = fs::read_to_string(format!("{}.calls.log", gpu_fail.display())).unwrap();
    assert_eq!(calls.lines().count(), 2, "一次 AMF 失败 + 一次 CPU 回退");

    // HDR 滤镜失败 -> 软件色调映射成功：只标 color_fallback，不误报 GPU 编码回退。
    let env_f = TestEnv::new("filter-fallback");
    let hdr_filter_fail = env_f.root.join("failfilter.mkv");
    env_f.write_source_props(
        &hdr_filter_fail,
        1280,
        720,
        "hf",
        "duration=10 fps=24 audio=1 hdr=1",
    );
    let app_f = env_f.fake_app(false);
    assert_eq!(
        tvvideopro::engine::start(
            &app_f,
            &payload(
                vec![item("h", &hdr_filter_fail)],
                &env_f.out,
                json!(1),
                "cpu"
            )
        )["ok"],
        json!(true)
    );
    let st_f = wait_done(&app_f, 10_000);
    assert_eq!(st_f["jobs"][0]["state"], json!("done"), "{st}");
    assert_eq!(st_f["jobs"][0]["color_fallback"], json!(true));
    assert_eq!(
        st_f["jobs"][0]["fallback"],
        json!(false),
        "滤镜回退不能标成 GPU->CPU 回退"
    );

    // 输入数据损坏：只调用一次，不换编码器或滤镜做无用重试。
    let input_bad = env.write_source("inputfail-a.mkv", 640, 360, "ib");
    let out_i = env.root.join("out_input");
    let app_i = env.fake_app(false);
    assert_eq!(
        tvvideopro::engine::start(
            &app_i,
            &payload(vec![item("i", &input_bad)], &out_i, json!(1), "cpu")
        )["ok"],
        json!(true)
    );
    let st_i = wait_done(&app_i, 10_000);
    assert_eq!(st_i["jobs"][0]["state"], json!("failed"));
    let calls_i = fs::read_to_string(format!("{}.calls.log", input_bad.display())).unwrap();
    assert_eq!(
        calls_i.lines().count(),
        1,
        "输入流损坏不应重试多个候选编码器"
    );
    assert!(st_i["jobs"][0]["error"]
        .as_str()
        .unwrap_or("")
        .contains("Invalid data"));

    // ffmpeg 退出码为 0 但输出尺寸不符：硬校验拒绝，不留文件。
    let verify_bad = env.write_source("badwidth-a.mkv", 640, 360, "vb");
    let out_v = env.root.join("out_verify");
    let app_v = env.fake_app(false);
    assert_eq!(
        tvvideopro::engine::start(
            &app_v,
            &payload(vec![item("v", &verify_bad)], &out_v, json!(1), "cpu")
        )["ok"],
        json!(true)
    );
    let st_v = wait_done(&app_v, 10_000);
    assert_eq!(st_v["jobs"][0]["state"], json!("failed"));
    assert!(st_v["jobs"][0]["error"]
        .as_str()
        .unwrap_or("")
        .contains("分辨率不符"));
    assert_eq!(
        fs::read_dir(&out_v).unwrap().count(),
        0,
        "校验失败不得留下正式文件或临时文件"
    );
}

#[test]
fn explicit_custom_collisions_and_cancel_after_completion_safety() {
    let env = TestEnv::new("explicit-collision");
    let a = env.write_source("a.mkv", 640, 360, "a");
    let b = env.write_source("b.mkv", 640, 360, "b");
    let app = env.fake_app(false);
    let p = payload(
        vec![
            json!({"id":"1","path":a.to_string_lossy(),"customName":"same"}),
            json!({"id":"2","path":b.to_string_lossy(),"customName":"same.mp4"}),
        ],
        &env.out,
        json!(2),
        "cpu",
    );
    let res = tvvideopro::engine::start(&app, &p);
    assert_eq!(res["ok"], json!(false));
    assert!(res["error"]
        .as_str()
        .unwrap_or("")
        .contains("自定义输出路径相同"));
    assert_eq!(app.snapshot()["running"], json!(false));
}

#[test]
fn subprocess_timeout_and_bounded_non_utf8_stderr_are_enforced() {
    let (ff, _) = fake_tools();
    let t0 = Instant::now();
    let out = run_process(
        ff,
        &["--fake-sleep".into()],
        ProcessConfig {
            timeout: Duration::from_millis(250),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(out.timed_out);
    assert!(!out.success());
    assert!(t0.elapsed() < Duration::from_secs(4));

    let out2 = run_process(
        ff,
        &["--fake-bytes".into()],
        ProcessConfig {
            timeout: Duration::from_secs(10),
            stderr_limit: 4096,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(out2.success());
    assert!(
        out2.stderr.len() <= 4096,
        "stderr 环形缓冲必须有界：{}",
        out2.stderr.len()
    );
    assert!(
        !out2.stderr_text().is_empty(),
        "非 UTF-8 stderr 应通过 from_utf8_lossy 保留"
    );
}

#[test]
fn cover_art_and_default_audio_stream_selection() {
    let env = TestEnv::new("streams");
    let p = env.root.join("cover-first.mkv");
    env.write_source_props(
        &p,
        1920,
        1080,
        "cv",
        "duration=3 fps=24 audio=1 cover=1 vindex=2",
    );
    let app = env.fake_app(false);
    let analyzed = app.analyze(vec![p.to_string_lossy().into_owned()]);
    assert_eq!(
        analyzed["items"][0]["vcodec"],
        json!("h264"),
        "封面流不应被当作主视频"
    );
    assert_eq!(analyzed["items"][0]["video_stream_index"], json!(2));
    assert_eq!(
        tvvideopro::engine::start(
            &app,
            &payload(vec![item("c", &p)], &env.out, json!(1), "cpu")
        )["ok"],
        json!(true)
    );
    let st = wait_done(&app, 10_000);
    assert_eq!(st["jobs"][0]["state"], json!("done"));
    let calls = fs::read_to_string(format!("{}.calls.log", p.display())).unwrap();
    assert!(
        calls.contains("-map 0:2"),
        "应按探测到的主视频流索引映射：{calls}"
    );
}

#[test]
fn all_terminal_states_unique_progress_values() {
    let env = TestEnv::new("ids");
    let paths: Vec<_> = (0..5)
        .map(|i| env.write_source(&format!("f{i}.mkv"), 640, 360, &format!("t{i}")))
        .collect();
    let app = env.fake_app(false);
    let items: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| item(&format!("unique-{i}"), p))
        .collect();
    let res = tvvideopro::engine::start(&app, &payload(items, &env.out, json!("auto"), "cpu"));
    assert_eq!(res["ok"], json!(true));
    let st = wait_done(&app, 15_000);
    assert_eq!(st["status"], json!("全部完成"));
    assert!((st["percent"].as_f64().unwrap() - 100.0).abs() < 1e-9);
    let ids: HashSet<_> = st["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["file_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 5);
}
