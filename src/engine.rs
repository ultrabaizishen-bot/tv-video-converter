//! 任务调度：并发执行、进度聚合、取消、状态快照。

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::ffmpeg::{self, Accel, MediaInfo, Opts};
use crate::presets;

#[derive(Serialize, Clone)]
pub struct JobState {
    pub index: usize,
    pub name: String,
    pub percent: f64,
    pub state: String, // queued | running | done | failed | stopped
    pub encoder: Option<String>,
    pub fallback: bool,
}

#[derive(Serialize, Clone, Default)]
pub struct EngineState {
    pub running: bool,
    pub cancel: bool,
    pub index: usize,
    pub total: usize,
    pub percent: f64,
    pub status: String,
    pub logs: Vec<String>,
    pub jobs: Vec<JobState>,
    pub outputs: Vec<MediaInfo>,
    pub parallel: u8,
}

pub struct App {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub accel: Arc<Accel>,
    pub state: Mutex<EngineState>,
    pub procs: Mutex<HashMap<usize, Child>>,
}

pub type Shared = Arc<App>;

impl App {
    pub fn new(ffmpeg: PathBuf, ffprobe: PathBuf, accel: Accel) -> Shared {
        Arc::new(App {
            ffmpeg,
            ffprobe,
            accel: Arc::new(accel),
            state: Mutex::new(EngineState::default()),
            procs: Mutex::new(HashMap::new()),
        })
    }

    pub fn log(&self, message: impl Into<String>) {
        let mut st = self.state.lock().unwrap();
        st.logs.push(message.into());
        if st.logs.len() > 800 {
            let drop_n = st.logs.len() - 800;
            st.logs.drain(0..drop_n);
        }
    }

    pub fn snapshot(&self) -> Value {
        let st = self.state.lock().unwrap();
        serde_json::to_value(&*st).unwrap_or(Value::Null)
    }

    pub fn env(&self) -> Value {
        json!({
            "ok": true,
            "ffmpeg": self.ffmpeg.to_string_lossy(),
            "ffprobe": self.ffprobe.to_string_lossy(),
            "accel": self.accel.as_ref(),
            "appVersion": crate::APP_VERSION,
        })
    }

    pub fn analyze(&self, paths: Vec<String>) -> Value {
        let mut items: Vec<MediaInfo> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for path in paths {
            let p = PathBuf::from(&path);
            if p.is_dir() {
                if let Ok(entries) = fs::read_dir(&p) {
                    let mut files: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|c| c.is_file() && has_video_ext(c))
                        .collect();
                    files.sort();
                    for f in files {
                        match ffmpeg::probe(&self.ffprobe, &f.to_string_lossy()) {
                            Ok(info) => items.push(info),
                            Err(e) => errors.push(e),
                        }
                    }
                }
            } else if p.is_file() {
                match ffmpeg::probe(&self.ffprobe, &path) {
                    Ok(info) => items.push(info),
                    Err(e) => errors.push(e),
                }
            }
        }
        json!({ "items": items, "errors": errors })
    }

    pub fn cancel(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.cancel = true;
            st.status = "正在停止…".into();
        }
        let mut procs = self.procs.lock().unwrap();
        for child in procs.values_mut() {
            let _ = child.kill();
        }
    }

    fn finish(&self) {
        let mut st = self.state.lock().unwrap();
        st.running = false;
        let failed = st.jobs.iter().filter(|j| j.state == "failed").count();
        let done = st
            .jobs
            .iter()
            .filter(|j| matches!(j.state.as_str(), "done" | "failed" | "stopped"))
            .count();
        st.index = done;
        if st.cancel {
            st.status = "已停止".into();
        } else if failed > 0 {
            st.status = format!("完成（{} 个失败）", failed);
        } else {
            st.status = "全部完成".into();
            st.percent = 100.0;
        }
    }
}

fn has_video_ext(path: &Path) -> bool {
    const EXTS: &[&str] = &[
        "mp4", "mkv", "avi", "mov", "ts", "m2ts", "m4v", "wmv", "flv", "rmvb", "webm", "mpg",
        "mpeg", "mts",
    ];
    path.extension()
        .map(|e| {
            let lower = e.to_string_lossy().to_lowercase();
            EXTS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

pub fn start(app: &Shared, payload: &Value) -> Value {
    {
        let st = app.state.lock().unwrap();
        if st.running {
            return json!({"ok": false, "error": "已有任务在运行"});
        }
    }

    let files: Vec<String> = payload["files"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if files.is_empty() {
        return json!({"ok": false, "error": "请先添加文件"});
    }

    let mut opts = Opts {
        resolution: payload["resolution"].as_str().unwrap_or("1080").to_string(),
        bitrate: payload["bitrate"].as_str().unwrap_or("auto").to_string(),
        custom_mbps: payload["customMbps"].as_f64().unwrap_or(5.0),
        fps: payload["fps"].as_str().unwrap_or("src").to_string(),
        accel: payload["accel"].as_str().unwrap_or("cpu").to_string(),
        parallel: payload["parallel"].as_u64().unwrap_or(2).clamp(1, 4) as u8,
        outdir: payload["outdir"].as_str().unwrap_or("").to_string(),
    };
    if opts.accel == "gpu" && !app.accel.gpu {
        opts.accel = "cpu".into();
    }
    if !presets::RESOLUTIONS
        .iter()
        .any(|r| r.key == opts.resolution)
    {
        opts.resolution = "1080".into();
    }
    if !opts.outdir.trim().is_empty() {
        let _ = fs::create_dir_all(&opts.outdir);
    }

    let mut infos: Vec<MediaInfo> = Vec::new();
    for path in &files {
        match ffmpeg::probe(&app.ffprobe, path) {
            Ok(info) => infos.push(info),
            Err(e) => app.log(format!("跳过 {e}")),
        }
    }
    if infos.is_empty() {
        return json!({"ok": false, "error": "没有可转换的文件"});
    }

    let jobs: Vec<JobState> = infos
        .iter()
        .enumerate()
        .map(|(i, info)| JobState {
            index: i,
            name: info.name.clone(),
            percent: 0.0,
            state: "queued".into(),
            encoder: None,
            fallback: false,
        })
        .collect();

    {
        let mut st = app.state.lock().unwrap();
        *st = EngineState {
            running: true,
            cancel: false,
            index: 0,
            total: infos.len(),
            percent: 0.0,
            status: format!("并发 {} 开始转换", opts.parallel),
            logs: Vec::new(),
            jobs,
            outputs: Vec::new(),
            parallel: opts.parallel,
        };
    }

    let total = infos.len();
    let parallel = opts.parallel as usize;
    let queue = Arc::new(Mutex::new(
        (0..total).collect::<std::collections::VecDeque<usize>>(),
    ));
    let infos = Arc::new(infos);
    let shared = app.clone();
    let worker_opts = opts.clone();

    std::thread::spawn(move || {
        let mut handles = Vec::new();
        for _ in 0..parallel {
            let s = shared.clone();
            let q = queue.clone();
            let data = infos.clone();
            let o = worker_opts.clone();
            handles.push(std::thread::spawn(move || loop {
                let idx = {
                    let mut guard = q.lock().unwrap();
                    match guard.pop_front() {
                        Some(i) => i,
                        None => break,
                    }
                };
                if s.state.lock().unwrap().cancel {
                    break;
                }
                run_job(&s, idx, &data[idx], &o);
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        shared.finish();
    });

    json!({"ok": true, "total": total, "parallel": parallel, "accel": opts.accel})
}

fn update_progress(app: &Shared, idx: usize, percent: f64) {
    let mut st = app.state.lock().unwrap();
    if let Some(job) = st.jobs.get_mut(idx) {
        job.percent = percent;
    }
    if !st.jobs.is_empty() {
        let sum: f64 = st.jobs.iter().map(|j| j.percent).sum();
        st.percent = (sum / st.jobs.len() as f64 * 10.0).round() / 10.0;
    }
}

fn run_job(app: &Shared, idx: usize, info: &MediaInfo, opts: &Opts) {
    {
        let mut st = app.state.lock().unwrap();
        if let Some(job) = st.jobs.get_mut(idx) {
            job.state = "running".into();
            st.status = format!("正在转换 {}", job.name);
        }
    }

    let target = ffmpeg::target_path(info, opts);
    let candidates = ffmpeg::build_candidates(&app.ffmpeg, info, opts, &app.accel, &target);
    let want_gpu = opts.accel == "gpu" && app.accel.gpu;
    if want_gpu {
        app.log(format!(
            "GPU 编码器：{}（体积可能偏差 ±30%）",
            app.accel.label
        ));
    }
    app.log(format!(
        "开始：{} → {}",
        info.name,
        target
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    ));

    let mut success = false;
    let mut used_encoder: Option<String> = None;
    for (attempt, cmd) in candidates.iter().enumerate() {
        if app.state.lock().unwrap().cancel {
            break;
        }
        if attempt > 0 {
            app.log(format!("GPU 编码失败，回退 CPU：{}", info.name));
            let mut st = app.state.lock().unwrap();
            if let Some(job) = st.jobs.get_mut(idx) {
                job.fallback = true;
            }
        }
        match run_cmd(app, idx, cmd, info.duration) {
            Ok(encoder) => {
                success = true;
                used_encoder = encoder;
                break;
            }
            Err(e) => {
                app.log(format!("错误：{e}"));
            }
        }
    }

    if success {
        let encoder = used_encoder.unwrap_or_else(|| "unknown".into());
        let mut out_info = ffmpeg::probe(&app.ffprobe, &target.to_string_lossy()).ok();
        {
            let mut st = app.state.lock().unwrap();
            if let Some(job) = st.jobs.get_mut(idx) {
                job.state = "done".into();
                job.percent = 100.0;
                job.encoder = Some(encoder.clone());
            }
            if let Some(info2) = out_info.take() {
                st.logs.push(format!(
                    "完成：{}  {}×{}  {}  {:.1}fps  {:.1}MB  编码器 {}",
                    info2.name,
                    info2.width,
                    info2.height,
                    info2.vcodec,
                    info2.fps,
                    info2.size / 1048576.0,
                    encoder
                ));
                st.outputs.push(info2);
            }
        }
    } else {
        let cancelled = app.state.lock().unwrap().cancel;
        let mut st = app.state.lock().unwrap();
        if let Some(job) = st.jobs.get_mut(idx) {
            job.state = if cancelled {
                "stopped".into()
            } else {
                "failed".into()
            };
            job.percent = if cancelled { job.percent } else { 100.0 };
        }
        if !cancelled {
            st.logs.push(format!("失败：{}", info.name));
        }
    }

    let st = app.state.lock().unwrap();
    if !st.jobs.is_empty() {
        let sum: f64 = st.jobs.iter().map(|j| j.percent).sum();
        let done = st
            .jobs
            .iter()
            .filter(|j| matches!(j.state.as_str(), "done" | "failed" | "stopped"))
            .count();
        drop(st);
        let mut st = app.state.lock().unwrap();
        st.percent = (sum / st.jobs.len() as f64 * 10.0).round() / 10.0;
        st.index = done;
    }
}

/// 返回 Ok(实际编码器名)。stderr 用于解析 `-> h264 (h264_amf)`。
fn run_cmd(
    app: &Shared,
    idx: usize,
    cmd: &[String],
    duration: f64,
) -> Result<Option<String>, String> {
    let mut process = Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| format!("无法启动 ffmpeg：{e}"))?;

    let stdout = process.stdout.take().ok_or("无法读取 ffmpeg 输出")?;
    let stderr = process.stderr.take().ok_or("无法读取 ffmpeg 日志")?;

    let err_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        let mut reader = BufReader::new(stderr);
        let _ = reader.read_to_string(&mut buf);
        buf
    });

    app.procs.lock().unwrap().insert(idx, process);

    let mut last = 0.0;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(sec) = ffmpeg::parse_out_time(&line) {
            if duration > 0.0 {
                let pct = (sec / duration * 1000.0).round() / 10.0;
                let pct = pct.min(99.0);
                if pct > last {
                    last = pct;
                    update_progress(app, idx, pct);
                }
            }
        }
    }

    let mut child = app.procs.lock().unwrap().remove(&idx);
    let status = child.as_mut().map(|c| c.wait());
    let code = status
        .and_then(|r| r.ok())
        .and_then(|s| s.code())
        .unwrap_or(-1);

    let stderr_text = err_handle.join().unwrap_or_default();
    let encoder = ffmpeg::parse_encoder(&stderr_text);

    if code == 0 {
        Ok(encoder)
    } else if app.state.lock().unwrap().cancel {
        Err("已取消".into())
    } else {
        Err(ffmpeg::last_error_line(&stderr_text))
    }
}
