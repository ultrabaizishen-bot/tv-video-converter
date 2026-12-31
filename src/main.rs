//! 视频转码器 · Rust（wry + WebView2）单文件桌面应用
#![windows_subsystem = "windows"]

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use tvvideopro::proc::{run_process, ProcessConfig};
use tvvideopro::{engine, ffmpeg, runtime, APP_VERSION};
use wry::WebViewBuilder;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const ESTIMATOR_JS: &str = include_str!("../ui/estimator.js");
const APP_JS: &str = include_str!("../ui/app.js");
const SHIM_JS: &str = include_str!("../ui/shim.js");
const ICON_ICO: &[u8] = include_bytes!("../assets/icon.ico");
const THIRD_PARTY_NOTICES: &str = include_str!("../THIRD_PARTY_NOTICES.md");
const GPL_LICENSE: &str = include_str!("../licenses/GPL-3.0.txt");

enum UserEvent {
    Rpc { id: u64, payload: Value },
}

struct IpcJob {
    id: u64,
    method: String,
    args: Value,
}

fn build_html() -> String {
    INDEX_HTML
        .replace("__APP_VERSION__", APP_VERSION)
        .replace("<link rel=\"stylesheet\" href=\"styles.css\" />", &format!("<style>\n{STYLES_CSS}\n</style>"))
        .replace(
            "<script src=\"app.js\"></script>",
            &format!("<script>\n{SHIM_JS}\n</script>\n<script>\n{ESTIMATOR_JS}\n</script>\n<script>\n{APP_JS}\n</script>"),
        )
}

fn load_icon() -> Option<tao::window::Icon> {
    let dir = ico::IconDir::read(std::io::Cursor::new(ICON_ICO)).ok()?;
    let entry = dir.entries().iter().max_by_key(|e| e.width())?;
    let image = entry.decode().ok()?;
    tao::window::Icon::from_rgba(image.rgba_data().to_vec(), image.width(), image.height()).ok()
}

fn dispatch(app: &engine::Shared, method: &str, args: &Value) -> Value {
    match method {
        "env" => app.env(),
        "pick_files" => {
            let files = rfd::FileDialog::new()
                .add_filter(
                    "视频文件",
                    &[
                        "mp4", "mkv", "avi", "mov", "ts", "m2ts", "m4v", "wmv", "flv", "rmvb",
                        "webm", "mpg", "mpeg", "mts", "vob", "3gp", "asf", "rm", "m2v", "divx",
                        "ogv",
                    ],
                )
                .add_filter("所有文件", &["*"])
                .pick_files()
                .unwrap_or_default();
            json!(files
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>())
        }
        "pick_folder" => {
            let folder = rfd::FileDialog::new().pick_folder();
            json!(folder
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default())
        }
        "analyze" => {
            let paths: Vec<String> = args
                .get(0)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            app.analyze(paths)
        }
        "start" => engine::start(app, args.get(0).unwrap_or(&Value::Null)),
        "rename_output" => {
            let (job_id, name) = if let Some(obj) = args.get(0).filter(|v| v.is_object()) {
                (
                    obj["jobId"].as_str().unwrap_or("").to_string(),
                    obj["name"].as_str().unwrap_or("").to_string(),
                )
            } else {
                (
                    args.get(0)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    args.get(1)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                )
            };
            match app.rename_output(&job_id, &name) {
                Ok(v) => v,
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        "preview_plan" => engine::preview_plan(app, args.get(0).unwrap_or(&Value::Null)),
        "estimate" => engine::estimate(app, args.get(0).unwrap_or(&Value::Null)),
        "recommend_parallel" => {
            engine::recommend_parallel(app, args.get(0).unwrap_or(&Value::Null))
        }
        "cancel" => {
            app.cancel();
            json!(true)
        }
        "get_state" => app.snapshot(),
        "licenses" => json!({
            "ok": true,
            "thirdParty": THIRD_PARTY_NOTICES,
            "gpl": GPL_LICENSE,
            "ffmpegVersion": runtime::FFMPEG_VERSION,
            "ffmpegSourceCommit": runtime::FFMPEG_SOURCE_COMMIT,
        }),
        "open_folder" => open_folder(args.get(0).and_then(Value::as_str).unwrap_or("")),
        _ => json!({"ok": false, "error": format!("未知的 IPC 方法：{method}")}),
    }
}

fn open_folder(path: &str) -> Value {
    if path.is_empty() || !Path::new(path).is_dir() {
        return json!(false);
    }
    #[cfg(windows)]
    {
        let windir = std::env::var_os("WINDIR").map(PathBuf::from);
        let explorer = windir
            .map(|w| w.join("explorer.exe"))
            .filter(|p| p.is_file());
        let Some(exe) = explorer else {
            return json!(false);
        };
        json!(std::process::Command::new(exe).arg(path).spawn().is_ok())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        json!(false)
    }
}

struct RemoveFileGuard(PathBuf);

impl Drop for RemoveFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn attach_console_for_cli() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

fn selftest(args: &[String]) {
    attach_console_for_cli();
    let mut failures: Vec<String> = Vec::new();
    let mut report = json!({
        "version": APP_VERSION,
        "ok": false,
        "ui": {
            "html_bytes": INDEX_HTML.len(),
            "css_bytes": STYLES_CSS.len(),
            "js_bytes": APP_JS.len() + ESTIMATOR_JS.len(),
            "inlined_ok": !build_html().contains("<script src="),
        },
        "icon_bytes": ICON_ICO.len(),
        "third_party_notices_bytes": THIRD_PARTY_NOTICES.len(),
    });
    if report["ui"]["inlined_ok"] != json!(true) {
        failures.push("界面脚本未正确内联".into());
    }

    match runtime::resolve() {
        Ok(tools) => {
            report["ffmpeg"] = json!(tools.ffmpeg.to_string_lossy());
            report["ffprobe"] = json!(tools.ffprobe.to_string_lossy());
            report["ffmpeg_source"] = json!(tools.source);
            if tools.source == "embedded"
                && !tools
                    .ffmpeg
                    .parent()
                    .map(|d| d.join("LICENSE.txt").is_file())
                    .unwrap_or(false)
            {
                failures.push("内嵌运行时目录缺少 LICENSE.txt".into());
            }
            let features = ffmpeg::detect_features(&tools.ffmpeg);
            report["features"] = serde_json::to_value(&features).unwrap_or(Value::Null);
            if !features.libx264 || !features.aac {
                failures.push("ffmpeg 缺少 libx264 或 aac 编码能力".into());
            }
            let accel = ffmpeg::detect_accel(&tools.ffmpeg);
            report["accel"] = serde_json::to_value(&accel).unwrap_or(Value::Null);

            // 真实短样编码 + ffprobe 探测，验证完整链路而非仅检查文件存在。
            let sample = std::env::temp_dir()
                .join(format!("tvp_selftest_sample_{}.mp4", std::process::id()));
            let _cleanup = RemoveFileGuard(sample.clone());
            let sample_str = sample.to_string_lossy().into_owned();
            let encode_args = vec![
                "-hide_banner".into(),
                "-loglevel".into(),
                "error".into(),
                "-y".into(),
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                "color=c=blue:s=320x180:r=24:d=0.4".into(),
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                "sine=f=440:d=0.4".into(),
                "-map".into(),
                "0:v:0".into(),
                "-map".into(),
                "1:a:0".into(),
                "-shortest".into(),
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-profile:v".into(),
                "high".into(),
                "-level".into(),
                "3.1".into(),
                "-c:a".into(),
                "aac".into(),
                "-ac".into(),
                "2".into(),
                "-ar".into(),
                "48000".into(),
                sample_str,
            ];
            match run_process(
                &tools.ffmpeg,
                &encode_args,
                ProcessConfig {
                    timeout: std::time::Duration::from_secs(30),
                    ..Default::default()
                },
            ) {
                Ok(out) if out.success() => {
                    match ffmpeg::probe(&tools.ffprobe, &sample.to_string_lossy()) {
                        Ok(info)
                            if info.vcodec == "h264"
                                && info.width == 320
                                && info.height == 180
                                && info.has_audio =>
                        {
                            report["smoke_encode"] = json!({"ok": true, "width": info.width, "height": info.height, "vcodec": info.vcodec, "has_audio": info.has_audio});
                        }
                        Ok(info) => failures.push(format!(
                            "自测输出参数不符：{}x{} {}",
                            info.width, info.height, info.vcodec
                        )),
                        Err(e) => failures.push(format!("自测输出 ffprobe 失败：{e}")),
                    }
                }
                Ok(out) => failures.push(format!(
                    "自测短样编码失败（退出码 {}）：{}",
                    out.code,
                    out.stderr_text()
                )),
                Err(e) => failures.push(format!("自测无法启动 ffmpeg：{e}")),
            }
        }
        Err(e) => failures.push(e),
    }

    let ok = failures.is_empty();
    report["ok"] = json!(ok);
    if !ok {
        report["errors"] = json!(failures);
    }
    let pretty = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into());
    let path = arg_value(args, "--selftest-output")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("tvvideopro_selftest.json"));
    if let Err(e) = std::fs::write(&path, &pretty) {
        eprintln!("无法写入自检报告 {}：{e}", path.display());
        std::process::exit(1);
    }
    println!("{pretty}");
    std::process::exit(if ok { 0 } else { 1 });
}

fn bench(args: &[String]) {
    attach_console_for_cli();
    let file = arg_value(args, "--bench").unwrap_or_default();
    let accel = arg_value(args, "--accel").unwrap_or_else(|| "cpu".into());
    let res = arg_value(args, "--res").unwrap_or_else(|| "1080".into());
    let duration = arg_value(args, "--duration")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(5.0);
    let keep = args.iter().any(|a| a == "--keep-output");

    let tools = match runtime::resolve() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let detected = ffmpeg::detect_accel(&tools.ffmpeg);
    let label = detected.label.clone();
    let app = engine::App::new(tools.ffmpeg.clone(), tools.ffprobe.clone(), detected);
    println!("ffmpeg_source={} accel={}", tools.source, label);

    let bench_dir = std::env::temp_dir().join(format!("tvp_bench_{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&bench_dir) {
        eprintln!("无法创建基准临时目录：{e}");
        std::process::exit(1);
    }
    let payload = json!({
        "items": [{"id": "bench", "path": file, "customName": "bench_output"}],
        "resolution": res, "bitrate": "auto", "fps": "src", "accel": accel,
        "parallel": 1, "outdir": bench_dir.to_string_lossy(), "maxDurationSec": duration,
    });
    let started = engine::start(&app, &payload);
    println!("start={started}");
    if started["ok"] != json!(true) {
        let _ = std::fs::remove_dir_all(&bench_dir);
        std::process::exit(1);
    }

    let begin = std::time::Instant::now();
    loop {
        let st = app.snapshot();
        if st["running"].as_bool() != Some(true) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let elapsed = begin.elapsed().as_secs_f64();
    let st = app.snapshot();
    println!("elapsed_sec={elapsed:.3} status={}", st["status"]);
    let out_json = json!({"elapsed_sec": elapsed, "state": st});
    let _ = std::fs::write(
        std::env::temp_dir().join("tvvideopro_bench.json"),
        serde_json::to_string_pretty(&out_json).unwrap_or_default(),
    );
    println!("{out_json}");
    let all_done = st["jobs"]
        .as_array()
        .map(|jobs| jobs.iter().all(|j| j["state"] == "done"))
        .unwrap_or(false)
        && st["jobs"].as_array().is_some_and(|j| !j.is_empty());
    if !keep {
        let _ = std::fs::remove_dir_all(&bench_dir);
    } else {
        println!("保留基准输出目录：{}", bench_dir.display());
    }
    std::process::exit(if all_done { 0 } else { 1 });
}

fn fatal_dialog(title: &str, detail: &str) -> ! {
    let _ = rfd::MessageDialog::new()
        .set_title(title)
        .set_description(detail)
        .show();
    std::process::exit(1);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        selftest(&args);
        return;
    }
    if args.iter().any(|a| a == "--bench") {
        bench(&args);
        return;
    }

    let tools = match runtime::resolve() {
        Ok(t) => t,
        Err(e) => fatal_dialog("视频转码器 · 无法启动 FFmpeg", &format!("未找到可用的 FFmpeg 运行环境，程序无法启动。\n\n详细原因：{e}\n\n可检查磁盘空间/杀毒软件拦截，或设置 TVVIDEOPRO_EXTERNAL_FFMPEG_DIR 指定成对的 ffmpeg 与 ffprobe。")),
    };
    let initial_accel = ffmpeg::Accel {
        cpu_logical: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4),
        ..Default::default()
    };
    let app = engine::App::new(tools.ffmpeg.clone(), tools.ffprobe.clone(), initial_accel);
    app.mark_accel_pending();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let window = match WindowBuilder::new()
        .with_title("视频转码器")
        .with_inner_size(LogicalSize::new(960.0, 920.0))
        .with_min_inner_size(LogicalSize::new(780.0, 720.0))
        .with_resizable(true)
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(e) => fatal_dialog("视频转码器 · 窗口创建失败", &format!("无法创建窗口：{e}")),
    };
    if let Some(icon) = load_icon() {
        window.set_window_icon(Some(icon));
    }

    // 有界 IPC 工作池：不再为每次轮询或每次 analyze 无限制新建 OS 线程。
    let (tx, rx) = mpsc::sync_channel::<IpcJob>(64);
    let rx = Arc::new(Mutex::new(rx));
    let pool_proxy = event_loop.create_proxy();
    for idx in 0..6 {
        let app_w = app.clone();
        let rx_w = rx.clone();
        let proxy_w = pool_proxy.clone();
        if let Err(e) = std::thread::Builder::new()
            .name(format!("tvp-ipc-{idx}"))
            .spawn(move || loop {
                let job = {
                    let lock = rx_w.lock().unwrap();
                    lock.recv()
                };
                let Ok(job) = job else { break };
                let payload = dispatch(&app_w, &job.method, &job.args);
                let _ = proxy_w.send_event(UserEvent::Rpc {
                    id: job.id,
                    payload,
                });
            })
        {
            fatal_dialog(
                "视频转码器 · 线程创建失败",
                &format!("无法创建 IPC 工作线程：{e}"),
            );
        }
    }

    let ipc_proxy = event_loop.create_proxy();
    let webview = match WebViewBuilder::new()
        .with_html(build_html())
        .with_ipc_handler(move |request| {
            let parsed: Value = serde_json::from_str(request.body()).unwrap_or(Value::Null);
            let id = parsed["id"].as_u64().unwrap_or(0);
            let job = IpcJob {
                id,
                method: parsed["method"].as_str().unwrap_or("").to_string(),
                args: parsed["args"].clone(),
            };
            if let Err(err) = tx.try_send(job) {
                let message = match err {
                    mpsc::TrySendError::Full(_) => "请求队列繁忙，请稍后重试",
                    mpsc::TrySendError::Disconnected(_) => "后台请求通道已关闭",
                };
                let _ = ipc_proxy.send_event(UserEvent::Rpc { id, payload: json!({"ok": false, "error": message}) });
            }
        })
        .build(&window)
    {
        Ok(w) => w,
        Err(e) => fatal_dialog(
            "视频转码器 · WebView2 初始化失败",
            &format!("WebView2 界面组件初始化失败：{e}\n\n请安装或修复 Microsoft Edge WebView2 Runtime：\nhttps://developer.microsoft.com/microsoft-edge/webview2/"),
        ),
    };

    // 后台探测硬件编码器，窗口立即可用 CPU 模式。
    {
        let app_gpu = app.clone();
        let proxy_gpu = event_loop.create_proxy();
        let ffmpeg_path = app.ffmpeg.clone();
        std::thread::spawn(move || {
            let detected = ffmpeg::detect_accel(&ffmpeg_path);
            app_gpu.set_accel(detected);
            // 发送一次状态快照，前端下一次轮询/env 检查即可看到 GPU 可用状态。
            let _ = proxy_gpu.send_event(UserEvent::Rpc {
                id: 0,
                payload: serde_json::Value::Null,
            });
        });
    }

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                app.cancel();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Rpc { id, payload }) => {
                if id == 0 {
                    // id=0 是后台探测完成提示；递增一个不会占用的回调由前端 env 轮询获取，无需注入 JS。
                    return;
                }
                let json_text = serde_json::to_string(&payload).unwrap_or_else(|_| "null".into());
                let _ = webview.evaluate_script(&format!(
                    "window.__rpc && window.__rpc.resolve({id}, {json_text});"
                ));
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_inlines_all_scripts_styles_and_version() {
        let html = build_html();
        assert!(html.contains(&format!("v{APP_VERSION}")));
        assert!(!html.contains("__APP_VERSION__"));
        assert!(!html.contains("<script src="));
        assert!(!html.contains("href=\"styles.css\""));
        assert!(html.contains("TVEstimator"));
    }
}
