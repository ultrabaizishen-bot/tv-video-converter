//! 视频转码器 · Rust（wry + WebView2）单文件桌面应用
#![windows_subsystem = "windows"]

use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use tvvideopro::{engine, ffmpeg, runtime, APP_VERSION};
use wry::WebViewBuilder;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");
const SHIM_JS: &str = include_str!("../ui/shim.js");
const ICON_ICO: &[u8] = include_bytes!("../assets/icon.ico");

enum UserEvent {
    Rpc { id: u64, payload: Value },
}

fn build_html() -> String {
    INDEX_HTML
        .replace("__APP_VERSION__", APP_VERSION)
        .replace(
            "<link rel=\"stylesheet\" href=\"styles.css\" />",
            &format!("<style>\n{STYLES_CSS}\n</style>"),
        )
        .replace(
            "<script src=\"app.js\"></script>",
            &format!("<script>\n{SHIM_JS}\n</script>\n<script>\n{APP_JS}\n</script>"),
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
                        "webm", "mpg", "mpeg", "mts",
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
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            app.analyze(paths)
        }
        "start" => {
            let payload = args.get(0).cloned().unwrap_or(Value::Null);
            engine::start(app, &payload)
        }
        "cancel" => {
            app.cancel();
            json!(true)
        }
        "get_state" => app.snapshot(),
        "open_folder" => {
            let path = args.get(0).and_then(|v| v.as_str()).unwrap_or("");
            if !path.is_empty() && Path::new(path).is_dir() {
                let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
                json!(true)
            } else {
                json!(false)
            }
        }
        _ => json!(null),
    }
}

fn selftest() {
    let mut report = json!({
        "version": APP_VERSION,
        "ui": {
            "html_bytes": INDEX_HTML.len(),
            "css_bytes": STYLES_CSS.len(),
            "js_bytes": APP_JS.len(),
        },
        "icon_bytes": ICON_ICO.len(),
    });
    match runtime::resolve() {
        Ok(tools) => {
            let accel = ffmpeg::detect_accel(&tools.ffmpeg);
            report["ffmpeg"] = json!(tools.ffmpeg.to_string_lossy());
            report["ffprobe"] = json!(tools.ffprobe.to_string_lossy());
            report["ffmpeg_source"] = json!(tools.source);
            report["accel"] = serde_json::to_value(&accel).unwrap_or(Value::Null);
            report["ok"] = json!(true);
        }
        Err(e) => {
            report["ok"] = json!(false);
            report["error"] = json!(e);
        }
    }
    let path = std::env::temp_dir().join("tvvideopro_selftest.json");
    let _ = std::fs::write(
        &path,
        serde_json::to_string_pretty(&report).unwrap_or_default(),
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_default()
    );
}

fn bench(args: &[String]) {
    let file = args
        .windows(2)
        .find(|w| w[0] == "--bench")
        .map(|w| w[1].clone())
        .unwrap_or_default();
    let accel = args
        .windows(2)
        .find(|w| w[0] == "--accel")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| "cpu".into());
    let res = args
        .windows(2)
        .find(|w| w[0] == "--res")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| "1080".into());

    let tools = match runtime::resolve() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return;
        }
    };
    let detected = ffmpeg::detect_accel(&tools.ffmpeg);
    let app = engine::App::new(
        tools.ffmpeg.clone(),
        tools.ffprobe.clone(),
        detected.clone(),
    );
    println!("ffmpeg_source={} accel={}", tools.source, detected.label);

    let payload = json!({
        "files": [file],
        "resolution": res,
        "bitrate": "auto",
        "fps": "src",
        "accel": accel,
        "parallel": 1,
        "outdir": "",
    });
    let started = engine::start(&app, &payload);
    println!("start={started}");

    let begin = std::time::Instant::now();
    loop {
        let st = app.snapshot();
        if st["running"].as_bool() != Some(true) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let elapsed = begin.elapsed().as_secs_f64();
    let st = app.snapshot();
    println!("elapsed_sec={elapsed:.1}");
    println!("status={}", st["status"]);
    if let Some(jobs) = st["jobs"].as_array() {
        for job in jobs {
            println!(
                "job state={} encoder={} fallback={} percent={}",
                job["state"], job["encoder"], job["fallback"], job["percent"]
            );
        }
    }
    if let Some(logs) = st["logs"].as_array() {
        for line in logs {
            println!("log: {}", line.as_str().unwrap_or(""));
        }
    }
    let out_path = std::env::temp_dir().join("tvvideopro_bench.log");
    let _ = std::fs::write(
        out_path,
        serde_json::to_string_pretty(&st).unwrap_or_default(),
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        selftest();
        return;
    }
    if args.iter().any(|a| a == "--bench") {
        bench(&args);
        return;
    }

    let tools = match runtime::resolve() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            rfd::MessageDialog::new()
                .set_title("视频转码器")
                .set_description("未找到可用的 ffmpeg，程序无法启动。")
                .show();
            return;
        }
    };
    let accel = ffmpeg::detect_accel(&tools.ffmpeg);
    let app = engine::App::new(tools.ffmpeg.clone(), tools.ffprobe.clone(), accel);

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("视频转码器")
        .with_inner_size(LogicalSize::new(820.0, 900.0))
        .with_min_inner_size(LogicalSize::new(720.0, 700.0))
        .with_resizable(true)
        .build(&event_loop)
        .expect("窗口创建失败");
    if let Some(icon) = load_icon() {
        window.set_window_icon(Some(icon));
    }

    let proxy = event_loop.create_proxy();
    let ipc_app: Arc<engine::App> = app.clone();
    let webview = WebViewBuilder::new()
        .with_html(build_html())
        .with_ipc_handler(move |request| {
            let body = request.body().to_string();
            let app = ipc_app.clone();
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let id = parsed["id"].as_u64().unwrap_or(0);
                let method = parsed["method"].as_str().unwrap_or("").to_string();
                let args = parsed["args"].clone();
                let payload = dispatch(&app, &method, &args);
                let _ = proxy.send_event(UserEvent::Rpc { id, payload });
            });
        })
        .build(&window)
        .expect("WebView 初始化失败");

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
                let json_text = serde_json::to_string(&payload).unwrap_or_else(|_| "null".into());
                let _ = webview.evaluate_script(&format!(
                    "window.__rpc && window.__rpc.resolve({}, {});",
                    id, json_text
                ));
            }
            _ => {}
        }
    });
}
