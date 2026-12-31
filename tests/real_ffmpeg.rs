use serde_json::{json, Value};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tvvideopro::engine::{self, App, Shared};
use tvvideopro::ffmpeg::Accel;
use tvvideopro::proc::{run_process, ProcessConfig};
use tvvideopro::runtime::{self, Tools};

fn real_tools() -> Tools {
    static TOOLS: OnceLock<Tools> = OnceLock::new();
    TOOLS
        .get_or_init(|| {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-ffmpeg-runtime");
            runtime::install_from_zip(
                Cursor::new(runtime::embedded_zip_bytes()),
                runtime::FFMPEG_ZIP_SHA256,
                &root,
                &format!("test-{}", tvvideopro::APP_VERSION),
                true,
            )
            .expect("安装测试用内嵌 FFmpeg")
        })
        .clone()
}

struct TestDir(PathBuf);
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct EnvRestore;
impl Drop for EnvRestore {
    fn drop(&mut self) {
        std::env::remove_var("VK_ICD_FILENAMES");
        std::env::remove_var("VK_DRIVER_FILES");
    }
}

fn ffmpeg_run(tools: &Tools, args: &[&str]) {
    let strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let out = run_process(
        &tools.ffmpeg,
        &strings,
        ProcessConfig {
            timeout: Duration::from_secs(120),
            ..Default::default()
        },
    )
    .expect("启动 ffmpeg");
    assert!(
        out.success(),
        "生成测试素材失败：{}\n{}",
        out.code,
        out.stderr_text()
    );
}

fn run_batch(app: &Shared, payload: &Value, timeout_secs: u64) -> Value {
    let res = engine::start(app, payload);
    assert_eq!(res["ok"], json!(true), "启动失败：{res}");
    let t0 = Instant::now();
    loop {
        let st = app.snapshot();
        if st["running"].as_bool() != Some(true) && t0.elapsed() > Duration::from_millis(150) {
            return st;
        }
        if t0.elapsed() > Duration::from_secs(timeout_secs) {
            app.cancel();
            panic!("真实转码超时，状态：{st}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn probe_stream_details(tools: &Tools, path: &Path) -> Value {
    let out = run_process(
        &tools.ffprobe,
        &[
            "-v".into(), "error".into(), "-select_streams".into(), "v:0".into(),
            "-show_entries".into(), "stream=codec_name,profile,level,width,height,pix_fmt,color_space,color_primaries,color_transfer".into(),
            "-of".into(), "json".into(), path.to_string_lossy().into_owned(),
        ],
        ProcessConfig { timeout: Duration::from_secs(20), ..Default::default() },
    )
    .unwrap();
    assert!(out.success(), "ffprobe 失败：{}", out.stderr_text());
    let v: Value = serde_json::from_str(&out.stdout_text()).unwrap();
    v["streams"][0].clone()
}

fn base_payload(path: &Path, outdir: &Path, resolution: &str) -> Value {
    json!({
        "items": [{"id": "job0", "path": path.to_string_lossy(), "customName": Value::Null}],
        "resolution": resolution, "bitrate": "5000", "customMbps": 5.0, "fps": "src",
        "accel": "cpu", "parallel": "auto", "outdir": outdir.to_string_lossy(),
    })
}

#[test]
fn real_ffmpeg_end_to_end_matrix() {
    let tools = real_tools();
    runtime::verify_tools(&tools).expect("内嵌工具必须通过基础校验");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("tvp-real-e2e-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let _cleanup = TestDir(root.clone());
    let tstr = |p: PathBuf| p.to_string_lossy().into_owned();

    // 生成测试素材。
    let hdr_small = root.join("hdr_small.mkv");
    ffmpeg_run(
        &tools,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=640x360:r=24:d=0.8,format=yuv420p10le",
            "-f",
            "lavfi",
            "-i",
            "sine=f=800:d=0.8",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-shortest",
            "-vf",
            "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-crf",
            "26",
            "-pix_fmt",
            "yuv420p10le",
            "-tag:v",
            "hvc1",
            "-color_primaries",
            "bt2020",
            "-color_trc",
            "smpte2084",
            "-colorspace",
            "bt2020nc",
            "-c:a",
            "aac",
            tstr(hdr_small.clone()).as_str(),
        ],
    );

    let hdr_720 = root.join("hdr_720.mkv");
    ffmpeg_run(
        &tools,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=1280x720:r=24:d=0.7,format=yuv420p10le",
            "-vf",
            "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-crf",
            "26",
            "-pix_fmt",
            "yuv420p10le",
            "-tag:v",
            "hvc1",
            "-color_primaries",
            "bt2020",
            "-color_trc",
            "smpte2084",
            "-colorspace",
            "bt2020nc",
            tstr(hdr_720.clone()).as_str(),
        ],
    );

    let raw = root.join("raw.mp4");
    let rot90 = root.join("rot90.mp4");
    ffmpeg_run(
        &tools,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=1920x1080:r=24:d=0.3",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            tstr(raw.clone()).as_str(),
        ],
    );
    ffmpeg_run(
        &tools,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-display_rotation",
            "90",
            "-i",
            tstr(raw.clone()).as_str(),
            "-c",
            "copy",
            tstr(rot90.clone()).as_str(),
        ],
    );

    let uhd24 = root.join("uhd24.mp4");
    ffmpeg_run(
        &tools,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=3840x2160:r=24:d=0.22",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "32",
            tstr(uhd24.clone()).as_str(),
        ],
    );

    // 1. HDR 的 src 模式：真正保留尺寸、做 SDR 色调映射、带 BT.709 标签、自定义中文名、源哈希不变。
    let src_hash_before = runtime::sha256_file(&hdr_small).unwrap();
    let out1 = root.join("out1");
    let app1 = App::new(
        tools.ffmpeg.clone(),
        tools.ffprobe.clone(),
        Accel::default(),
    );
    let mut p1 = base_payload(&hdr_small, &out1, "src");
    p1["items"][0]["customName"] = json!("HDR 原尺寸自定义");
    let st1 = run_batch(&app1, &p1, 120);
    assert_eq!(st1["status"], json!("全部完成"), "{st1}");
    assert_eq!(st1["jobs"][0]["name"], json!("HDR 原尺寸自定义.mp4"));
    assert_eq!(st1["jobs"][0]["percent"].as_f64(), Some(100.0));
    let f1 = out1.join("HDR 原尺寸自定义.mp4");
    let s1 = probe_stream_details(&tools, &f1);
    assert_eq!(s1["width"], json!(640));
    assert_eq!(s1["height"], json!(360));
    assert_eq!(s1["pix_fmt"], json!("yuv420p"));
    assert_eq!(s1["color_space"], json!("bt709"));
    assert_eq!(s1["color_transfer"], json!("bt709"));
    assert_eq!(s1["color_primaries"], json!("bt709"));
    assert_eq!(
        runtime::sha256_file(&hdr_small).unwrap(),
        src_hash_before,
        "源文件绝不能被改动"
    );

    // 2. HDR 合并缩放路径（1280x720 -> 960x540）。
    let out2 = root.join("out2");
    let app2 = App::new(
        tools.ffmpeg.clone(),
        tools.ffprobe.clone(),
        Accel::default(),
    );
    let st2 = run_batch(&app2, &base_payload(&hdr_720, &out2, "540"), 120);
    assert_eq!(st2["status"], json!("全部完成"), "{st2}");
    let s2 = probe_stream_details(
        &tools,
        &PathBuf::from(st2["jobs"][0]["output_path"].as_str().unwrap()),
    );
    assert_eq!(
        (
            s2["width"].as_u64().unwrap(),
            s2["height"].as_u64().unwrap()
        ),
        (960, 540)
    );
    assert_eq!(s2["color_transfer"], json!("bt709"));

    // 3. 模拟无 Vulkan ICD：libplacebo 失败 -> 软件色调映射兼容链成功，不误报 GPU 回退。
    let out3 = root.join("out3");
    let app3 = App::new(
        tools.ffmpeg.clone(),
        tools.ffprobe.clone(),
        Accel::default(),
    );
    std::env::set_var(
        "VK_ICD_FILENAMES",
        "C:/nonexistent-tvp-test/no-vulkan-icd.json",
    );
    std::env::set_var(
        "VK_DRIVER_FILES",
        "C:/nonexistent-tvp-test/no-vulkan-icd.json",
    );
    let _env_guard = EnvRestore;
    let st3 = run_batch(&app3, &base_payload(&hdr_720, &out3, "540"), 180);
    std::env::remove_var("VK_ICD_FILENAMES");
    std::env::remove_var("VK_DRIVER_FILES");
    assert_eq!(
        st3["status"],
        json!("全部完成"),
        "无 Vulkan 环境 HDR 应通过软件兼容链成功：{st3}"
    );
    assert_eq!(st3["jobs"][0]["color_fallback"], json!(true), "{st3}");
    assert_eq!(
        st3["jobs"][0]["fallback"],
        json!(false),
        "软件色调映射回退不能误报成 GPU->CPU 回退：{st3}"
    );
    let s3 = probe_stream_details(
        &tools,
        &PathBuf::from(st3["jobs"][0]["output_path"].as_str().unwrap()),
    );
    assert_eq!(s3["color_space"], json!("bt709"));
    assert_eq!(s3["color_transfer"], json!("bt709"));

    // 4. 旋转 90°：显示宽高 1080x1920，选 1080p 只缩不放应得到 608x1080。
    let out4 = root.join("out4");
    let app4 = App::new(
        tools.ffmpeg.clone(),
        tools.ffprobe.clone(),
        Accel::default(),
    );
    let st4 = run_batch(&app4, &base_payload(&rot90, &out4, "1080"), 120);
    assert_eq!(st4["status"], json!("全部完成"), "{st4}");
    let s4 = probe_stream_details(
        &tools,
        &PathBuf::from(st4["jobs"][0]["output_path"].as_str().unwrap()),
    );
    assert_eq!(
        (
            s4["width"].as_u64().unwrap(),
            s4["height"].as_u64().unwrap()
        ),
        (608, 1080),
        "旋转缩放尺寸不符"
    );

    // 5. 4K24 必须输出合法 Level 5.1（level_idc=51），不再是 Level 4.0。
    let out5 = root.join("out5");
    let app5 = App::new(
        tools.ffmpeg.clone(),
        tools.ffprobe.clone(),
        Accel::default(),
    );
    let mut p5 = base_payload(&uhd24, &out5, "2160");
    p5["bitrate"] = json!("auto");
    let st5 = run_batch(&app5, &p5, 180);
    assert_eq!(st5["status"], json!("全部完成"), "{st5}");
    let s5 = probe_stream_details(
        &tools,
        &PathBuf::from(st5["jobs"][0]["output_path"].as_str().unwrap()),
    );
    assert_eq!(
        (
            s5["width"].as_u64().unwrap(),
            s5["height"].as_u64().unwrap()
        ),
        (3840, 2160)
    );
    assert_eq!(s5["level"], json!(51), "4K24 输出 level_idc 应为 51：{s5}");
}
