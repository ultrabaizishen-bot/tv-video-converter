//! 批次状态机、输出原子预留、并发调度、取消、进度与状态快照。

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use crate::estimate::{self, EstimateItem, FAT32_SAFE_BYTES};
use crate::ffmpeg::{self, Accel, ColorMode, FailureKind, MediaInfo, MediaPlan, Opts};
use crate::presets;
use crate::proc::{run_process, JobGroup, LineCallback, ProcessConfig};

static NEXT_BATCH_ID: AtomicU64 = AtomicU64::new(1);
static WRITE_TEST_ID: AtomicU64 = AtomicU64::new(1);
const MAX_LOGS: usize = 800;
const MAX_BATCH_FILES: usize = 5000;
/// 估算实时吞吐的滑动窗口与数据新鲜度（秒）。
const ETA_WINDOW: Duration = Duration::from_secs(4);
const ETA_STALE: Duration = Duration::from_secs(6);
/// 单文件固定开销估算（秒）：ffmpeg 启动初始化 + 校验/封装/提交尾开销。
const ETA_STARTUP_SEC: f64 = 0.45;
const ETA_TAIL_SEC: f64 = 1.4;

#[derive(Serialize, Clone, Debug)]
pub struct JobState {
    pub index: usize,
    pub file_id: String,
    /// 当前最终输出文件名（前端直接编辑此名称主体）。
    pub name: String,
    pub source_name: String,
    pub percent: f64,
    pub state: String, // probing | queued | running | done | failed | stopped
    pub stage: String,
    pub encoder: Option<String>,
    pub fallback: bool,
    pub color_fallback: bool,
    pub error: Option<String>,
    pub output_path: Option<String>,
    pub custom_name: Option<String>,
    pub duration: f64,
    pub eta_seconds: Option<f64>,
    pub speed_x: Option<f64>,
}

#[derive(Serialize, Clone, Debug)]
pub struct EngineState {
    pub running: bool,
    pub cancel: bool,
    pub phase: String, // idle | probing | running | canceling
    pub batch_id: u64,
    pub index: usize,
    pub total: usize,
    pub percent: f64,
    pub eta_seconds: Option<f64>,
    pub elapsed_sec: Option<f64>,
    pub speed_x: Option<f64>,
    pub status: String,
    pub logs: Vec<String>,
    pub log_total: u64,
    pub jobs: Vec<JobState>,
    pub outputs: Vec<MediaInfo>,
    pub parallel: u8,
    pub parallel_auto: bool,
    pub revision: u64,
}

impl Default for EngineState {
    fn default() -> Self {
        Self {
            running: false,
            cancel: false,
            phase: "idle".into(),
            batch_id: 0,
            index: 0,
            total: 0,
            percent: 0.0,
            eta_seconds: None,
            elapsed_sec: None,
            speed_x: None,
            status: "待开始".into(),
            logs: Vec::new(),
            log_total: 0,
            jobs: Vec::new(),
            outputs: Vec::new(),
            parallel: 2,
            parallel_auto: true,
            revision: 0,
        }
    }
}

#[derive(Clone)]
struct ProbeCacheEntry {
    size: u64,
    modified: Option<SystemTime>,
    info: MediaInfo,
}

struct BatchContext {
    id: u64,
    cancel: Arc<AtomicBool>,
    job: Arc<JobGroup>,
}

impl BatchContext {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct JobProgress {
    /// 首个进度点（用于窗口不足时给出初始速率）
    first: Option<(Instant, f64)>,
    /// 最近窗口内的 (采样墙钟, 已输出内容秒数)
    window: VecDeque<(Instant, f64)>,
    rate_ema: Option<f64>,
    last_out: f64,
    last_wall: Option<Instant>,
}

struct ProgressMetrics {
    batch_id: u64,
    active: bool,
    started_at: Instant,
    jobs: HashMap<usize, JobProgress>,
}

impl ProgressMetrics {
    fn start(batch_id: u64) -> Self {
        Self {
            batch_id,
            active: true,
            started_at: Instant::now(),
            jobs: HashMap::new(),
        }
    }

    fn inactive() -> Self {
        Self {
            batch_id: 0,
            active: false,
            started_at: Instant::now(),
            jobs: HashMap::new(),
        }
    }
}

pub struct App {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    accel: RwLock<Accel>,
    accel_pending: AtomicBool,
    pub features: ffmpeg::Features,
    pub state: Mutex<EngineState>,
    batch: Mutex<Option<Arc<BatchContext>>>,
    reservations: Mutex<Option<Arc<Mutex<ReservationTable>>>>,
    probe_cache: Mutex<HashMap<String, ProbeCacheEntry>>,
    /// 批次进度采样与速率估计（锁顺序固定为 state -> progress）
    progress: Mutex<ProgressMetrics>,
}

pub type Shared = Arc<App>;

impl App {
    pub fn new(ffmpeg: PathBuf, ffprobe: PathBuf, accel: Accel) -> Shared {
        let features = ffmpeg::detect_features(&ffmpeg);
        Self::with_features(ffmpeg, ffprobe, accel, features)
    }

    pub fn with_features(
        ffmpeg: PathBuf,
        ffprobe: PathBuf,
        accel: Accel,
        features: ffmpeg::Features,
    ) -> Shared {
        Arc::new(Self {
            ffmpeg,
            ffprobe,
            accel: RwLock::new(accel),
            accel_pending: AtomicBool::new(false),
            features,
            state: Mutex::new(EngineState::default()),
            batch: Mutex::new(None),
            reservations: Mutex::new(None),
            probe_cache: Mutex::new(HashMap::new()),
            progress: Mutex::new(ProgressMetrics::inactive()),
        })
    }

    fn push_log(st: &mut EngineState, message: impl Into<String>) {
        st.log_total = st.log_total.wrapping_add(1);
        st.logs.push(message.into());
        if st.logs.len() > MAX_LOGS {
            let drop_n = st.logs.len() - MAX_LOGS;
            st.logs.drain(0..drop_n);
        }
        st.revision = st.revision.wrapping_add(1);
    }

    pub fn log(&self, message: impl Into<String>) {
        let mut st = self.state.lock().unwrap();
        Self::push_log(&mut st, message);
    }

    pub fn accel_snapshot(&self) -> Accel {
        self.accel.read().unwrap().clone()
    }

    pub fn set_accel(&self, accel: Accel) {
        *self.accel.write().unwrap() = accel;
        self.accel_pending.store(false, Ordering::SeqCst);
    }

    pub fn mark_accel_pending(&self) {
        self.accel_pending.store(true, Ordering::SeqCst);
    }

    pub fn snapshot(&self) -> Value {
        let mut st = self.state.lock().unwrap();
        if st.running {
            let now = Instant::now();
            let metrics = self.progress.lock().unwrap();
            if metrics.active && metrics.batch_id == st.batch_id {
                apply_eta_to_state(&mut st, &metrics, now);
            }
        }
        serde_json::to_value(&*st).unwrap_or(Value::Null)
    }

    pub fn env(&self) -> Value {
        json!({
            "ok": true,
            "ffmpeg": self.ffmpeg.to_string_lossy(),
            "ffprobe": self.ffprobe.to_string_lossy(),
            "accel": self.accel_snapshot(),
            "accelPending": self.accel_pending.load(Ordering::SeqCst),
            "features": self.features,
            "presets": presets::ui_config(),
            "appVersion": crate::APP_VERSION,
            "fat32SafeBytes": FAT32_SAFE_BYTES,
            "externalOverrideEnv": "TVVIDEOPRO_EXTERNAL_FFMPEG_DIR",
        })
    }

    fn probe_one_cached(
        &self,
        path: &str,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<MediaInfo, String> {
        if let Some(c) = &cancel {
            if c.load(Ordering::SeqCst) {
                return Err("探测已取消".into());
            }
        }
        let p = Path::new(path);
        let md = fs::metadata(p).map_err(|e| format!("文件不存在或无法访问（{path}）：{e}"))?;
        if !md.is_file() {
            return Err(format!("不是本地常规文件：{path}"));
        }
        let canonical_key = fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_lowercase();
        let size = md.len();
        let modified = md.modified().ok();
        if let Some(entry) = self.probe_cache.lock().unwrap().get(&canonical_key) {
            if entry.size == size && entry.modified == modified {
                return Ok(entry.info.clone());
            }
        }
        let info = ffmpeg::probe_with_cancel(&self.ffprobe, path, cancel)?;
        self.probe_cache.lock().unwrap().insert(
            canonical_key,
            ProbeCacheEntry {
                size,
                modified,
                info: info.clone(),
            },
        );
        Ok(info)
    }

    fn probe_batch(
        &self,
        paths: &[String],
        cancel: Option<Arc<AtomicBool>>,
    ) -> Vec<Result<MediaInfo, String>> {
        let n = paths.len();
        if n == 0 {
            return Vec::new();
        }
        let slots: Vec<Mutex<Option<Result<MediaInfo, String>>>> =
            (0..n).map(|_| Mutex::new(None)).collect();
        let next = AtomicUsize::new(0);
        let workers = 4.min(n);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    if cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
                        break;
                    }
                    let idx = next.fetch_add(1, Ordering::SeqCst);
                    if idx >= n {
                        break;
                    }
                    let r = self.probe_one_cached(&paths[idx], cancel.clone());
                    *slots[idx].lock().unwrap() = Some(r);
                });
            }
        });
        let mut out = Vec::with_capacity(n);
        for (i, slot) in slots.into_iter().enumerate() {
            let value = slot.into_inner().unwrap().unwrap_or_else(|| {
                if cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
                    Err("探测已取消".into())
                } else {
                    Err(format!("未完成媒体探测：{}", paths[i]))
                }
            });
            out.push(value);
        }
        out
    }

    pub fn analyze(&self, paths: Vec<String>) -> Value {
        let (files, mut errors) = expand_input_paths(paths);
        let results = self.probe_batch(&files, None);
        let mut items = Vec::new();
        for r in results {
            match r {
                Ok(info) => items.push(info),
                Err(e) => errors.push(e),
            }
        }
        json!({ "items": items, "errors": errors })
    }

    pub fn cancel(&self) {
        let batch = self.batch.lock().unwrap().clone();
        if let Some(b) = batch {
            b.cancel.store(true, Ordering::SeqCst);
        }
        let mut st = self.state.lock().unwrap();
        if st.running {
            st.cancel = true;
            st.phase = "canceling".into();
            st.status = "正在停止…".into();
            st.revision = st.revision.wrapping_add(1);
        }
    }

    fn set_job_encoder_if_running(&self, idx: usize, encoder: String) {
        let mut st = self.state.lock().unwrap();
        if let Some(job) = st.jobs.get_mut(idx) {
            if job.state == "running" {
                job.encoder = Some(encoder);
                st.revision = st.revision.wrapping_add(1);
            }
        }
    }

    fn set_job_stage(&self, idx: usize, stage: &str) {
        let mut st = self.state.lock().unwrap();
        if let Some(job) = st.jobs.get_mut(idx) {
            job.stage = stage.to_string();
            st.revision = st.revision.wrapping_add(1);
        }
    }

    fn update_job_progress(&self, batch_id: u64, idx: usize, seconds: f64, cap: f64) {
        self.observe_progress(batch_id, idx, seconds, Instant::now());
        let mut st = self.state.lock().unwrap();
        let mut changed = false;
        if let Some(job) = st.jobs.get_mut(idx) {
            if job.state == "running" && job.duration > 0.0 {
                let pct = (seconds / job.duration * 100.0).clamp(0.0, cap);
                if pct > job.percent {
                    job.percent = pct;
                    changed = true;
                }
            }
        }
        if changed {
            recompute_progress(&mut st);
            st.revision = st.revision.wrapping_add(1);
        }
    }

    fn observe_progress(&self, batch_id: u64, idx: usize, seconds: f64, now: Instant) {
        let mut m = self.progress.lock().unwrap();
        if !m.active || m.batch_id != batch_id {
            return;
        }
        let jp = m.jobs.entry(idx).or_default();
        jp.last_wall = Some(now);
        if !seconds.is_finite() || seconds < 0.0 {
            return;
        }
        if seconds <= jp.last_out + 0.001 {
            return;
        }
        jp.last_out = seconds;
        if jp.first.is_none() {
            jp.first = Some((now, seconds));
        }
        jp.window.push_back((now, seconds));
        while jp.window.len() > 24 {
            jp.window.pop_front();
        }
        while jp.window.len() > 2
            && jp
                .window
                .front()
                .is_some_and(|(t, _)| now.duration_since(*t) > ETA_WINDOW)
        {
            jp.window.pop_front();
        }
        let (t0, s0) = match jp.window.front().copied() {
            Some((t, s)) if now.duration_since(t) >= Duration::from_millis(800) => (t, s),
            other => {
                if let Some((tf, sf)) = jp.first {
                    (tf, sf)
                } else if let Some((t, s)) = other {
                    (t, s)
                } else {
                    return;
                }
            }
        };
        let dt = now.duration_since(t0).as_secs_f64();
        let ds = seconds - s0;
        if dt >= 0.5 && ds > 0.05 {
            let inst = (ds / dt).clamp(0.05, 25.0);
            jp.rate_ema = Some(match jp.rate_ema {
                Some(prev) => prev * 0.65 + inst * 0.35,
                None => inst,
            });
        }
    }

    fn mark_job_failed(&self, idx: usize, reason: String) {
        let mut st = self.state.lock().unwrap();
        if let Some(job) = st.jobs.get_mut(idx) {
            let source_name = job.source_name.clone();
            job.state = "failed".into();
            job.stage = "失败".into();
            job.error = Some(reason.clone());
            Self::push_log(&mut st, format!("失败：{source_name} — {reason}"));
            recompute_progress(&mut st);
            st.index = terminal_count(&st);
        }
    }

    pub fn rename_output(&self, job_id: &str, raw_name: &str) -> Result<Value, String> {
        let stem = ffmpeg::validate_custom_stem(raw_name)?;
        let mut st = self.state.lock().unwrap();
        let idx = find_job_index(&st, job_id).ok_or("找不到要修改的文件任务")?;
        if st.jobs[idx].state != "probing" && st.jobs[idx].state != "queued" {
            return Err("该任务已开始或已结束，文件名已锁定".into());
        }

        let res_guard = self.reservations.lock().unwrap();
        let name = if let Some(table_arc) = res_guard.as_ref() {
            let mut table = table_arc.lock().unwrap();
            let changed = table.rename(idx, &stem)?;
            let mut result_name = String::new();
            for (j, path) in changed {
                if let Some(job) = st.jobs.get_mut(j) {
                    if j == idx {
                        job.custom_name = Some(stem.clone());
                    }
                    job.name = path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    job.output_path = Some(path.to_string_lossy().into_owned());
                    if j == idx {
                        result_name = job.name.clone();
                    }
                }
            }
            result_name
        } else {
            // 探测阶段尚未建预留表：检查与其它进行中的显式自定义名称不冲突。
            let new_path = planned_target_for_custom(&st.jobs[idx].output_path, &stem);
            let key = path_key(&new_path);
            for (j, other) in st.jobs.iter().enumerate() {
                if j != idx
                    && other.custom_name.is_some()
                    && matches!(other.state.as_str(), "probing" | "queued")
                {
                    let other_path = planned_target_for_custom(
                        &other.output_path,
                        other.custom_name.as_deref().unwrap_or(""),
                    );
                    if path_key(&other_path) == key {
                        return Err(format!("与第 {} 个文件的自定义输出名重复", j + 1));
                    }
                }
            }
            st.jobs[idx].custom_name = Some(stem.clone());
            st.jobs[idx].name = format!("{stem}.mp4");
            st.jobs[idx].output_path = Some(new_path.to_string_lossy().into_owned());
            st.jobs[idx].name.clone()
        };
        st.revision = st.revision.wrapping_add(1);
        Ok(json!({"ok": true, "name": name, "path": st.jobs[idx].output_path}))
    }

    fn finish(&self, batch_id: u64) {
        let mut st = self.state.lock().unwrap();
        if st.batch_id != batch_id {
            return;
        }
        let cancelled = st.cancel;
        for job in &mut st.jobs {
            if matches!(job.state.as_str(), "probing" | "queued" | "running") {
                job.state = if cancelled {
                    "stopped".into()
                } else {
                    "failed".into()
                };
                job.stage = if cancelled {
                    "已停止".into()
                } else {
                    "异常中断".into()
                };
                if job.error.is_none() && !cancelled {
                    job.error = Some("工作线程未正常结束".into());
                }
            }
        }
        st.running = false;
        st.phase = "idle".into();
        let done = st.jobs.iter().filter(|j| j.state == "done").count();
        let failed = st.jobs.iter().filter(|j| j.state == "failed").count();
        st.index = terminal_count(&st);
        if st.cancel {
            st.status = format!(
                "已停止（{done} 个已完成，{} 个未完成）",
                st.total.saturating_sub(done)
            );
        } else if failed > 0 {
            st.status = format!("完成（{done} 个完成，{failed} 个失败）");
        } else {
            st.status = "全部完成".into();
        }
        recompute_progress(&mut st);
        let now = Instant::now();
        {
            let mut m = self.progress.lock().unwrap();
            if m.active && m.batch_id == batch_id {
                let elapsed = now.duration_since(m.started_at).as_secs_f64().max(0.0);
                let mut processed = 0.0_f64;
                for job in &st.jobs {
                    if job.state == "done" {
                        processed += job.duration.max(0.0);
                    } else if let Some(jp) = m.jobs.get(&job.index) {
                        processed += jp.last_out.min(job.duration.max(0.0));
                    }
                }
                st.elapsed_sec = Some(round1(elapsed));
                if elapsed >= 0.3 {
                    st.speed_x = Some(round2(processed / elapsed));
                }
                st.eta_seconds = None;
                for job in &mut st.jobs {
                    job.eta_seconds = None;
                }
                m.active = false;
            }
        }
        st.revision = st.revision.wrapping_add(1);
        drop(st);

        {
            let mut b = self.batch.lock().unwrap();
            if b.as_ref().is_some_and(|ctx| ctx.id == batch_id) {
                *b = None;
            }
        }
        *self.reservations.lock().unwrap() = None;
    }
}

fn find_job_index(st: &EngineState, job_id: &str) -> Option<usize> {
    st.jobs
        .iter()
        .position(|j| j.file_id == job_id)
        .or_else(|| job_id.parse::<usize>().ok().filter(|i| *i < st.jobs.len()))
}

fn planned_target_for_custom(old_output: &Option<String>, stem: &str) -> PathBuf {
    let dir = old_output
        .as_deref()
        .and_then(|p| Path::new(p).parent())
        .unwrap_or_else(|| Path::new("."));
    ffmpeg::filename_from_stem(dir, stem)
}

fn terminal_count(st: &EngineState) -> usize {
    st.jobs
        .iter()
        .filter(|j| matches!(j.state.as_str(), "done" | "failed" | "stopped"))
        .count()
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// 根据当前状态与实测进度速率计算实时 ETA 与总速度：
/// - 运行中任务使用自身 4 秒滑动窗口的平滑速率；排队任务使用当前平均速率；
/// - 按实际并发数做 LPT 调度模拟，支持多文件并发/排队批次；
/// - 探测阶段、取消中或尚无可用速率样本时返回 None，避免给出虚假剩余时间。
fn apply_eta_to_state(st: &mut EngineState, metrics: &ProgressMetrics, now: Instant) {
    if !metrics.active || metrics.batch_id != st.batch_id {
        return;
    }
    let elapsed = now
        .duration_since(metrics.started_at)
        .as_secs_f64()
        .max(0.0);
    st.elapsed_sec = Some(round1(elapsed));

    let mut processed = 0.0_f64;
    for job in &mut st.jobs {
        processed += match job.state.as_str() {
            "done" => job.duration.max(0.0),
            _ => job.duration.max(0.0) * (job.percent / 100.0),
        };
        job.eta_seconds = None;
        job.speed_x = None;
    }
    st.speed_x = if elapsed >= 0.3 {
        Some(round2(processed / elapsed))
    } else {
        None
    };

    if st.cancel || st.phase == "canceling" {
        st.eta_seconds = None;
        return;
    }
    let has_pending = st
        .jobs
        .iter()
        .any(|j| matches!(j.state.as_str(), "probing" | "queued" | "running"));
    if !has_pending || st.phase == "probing" {
        st.eta_seconds = None;
        return;
    }
    if st
        .jobs
        .iter()
        .any(|j| matches!(j.state.as_str(), "probing" | "queued" | "running") && j.duration <= 0.0)
    {
        st.eta_seconds = None;
        return;
    }

    struct Pending {
        idx: usize,
        rem: f64,
        rate: Option<f64>,
        is_running: bool,
    }
    let mut pending = Vec::new();
    let mut rate_sum = 0.0_f64;
    let mut rate_count = 0usize;
    for (i, job) in st.jobs.iter_mut().enumerate() {
        match job.state.as_str() {
            "running" => {
                let jp = metrics.jobs.get(&i);
                let fresh = jp
                    .and_then(|p| p.last_wall)
                    .is_some_and(|w| now.duration_since(w) <= ETA_STALE);
                let rate = if fresh {
                    jp.and_then(|p| {
                        let ema = p.rate_ema?;
                        let (t0, s0) = p.first?;
                        let elapsed_j = now.duration_since(t0).as_secs_f64();
                        if elapsed_j >= 2.0 && p.last_out > s0 + 0.5 {
                            // 短窗口跟踪内容复杂度变化，累计均值抑制短时抖动。
                            let cum = ((p.last_out - s0) / elapsed_j).clamp(0.05, 25.0);
                            Some((ema * 0.5 + cum * 0.5).clamp(0.05, 25.0))
                        } else {
                            Some(ema)
                        }
                    })
                } else {
                    None
                };
                if let Some(r) = rate {
                    rate_sum += r;
                    rate_count += 1;
                    job.speed_x = Some(round2(r));
                }
                let out = jp
                    .map(|p| p.last_out)
                    .unwrap_or(0.0)
                    .clamp(0.0, job.duration.max(0.0));
                // 按当前速率外推到当前墙钟时刻的已处理内容，使两次进度回调之间 ETA 也连续变化。
                let age = jp
                    .and_then(|p| p.last_wall)
                    .map(|w| {
                        now.saturating_duration_since(w)
                            .as_secs_f64()
                            .clamp(0.0, 2.0)
                    })
                    .unwrap_or(0.0);
                let projected_out = (out + rate.unwrap_or(0.0) * age).min(job.duration.max(0.0));
                pending.push(Pending {
                    idx: i,
                    rem: (job.duration - projected_out).max(0.0),
                    rate,
                    is_running: true,
                });
            }
            "queued" => pending.push(Pending {
                idx: i,
                rem: job.duration.max(0.0),
                rate: None,
                is_running: false,
            }),
            _ => {}
        }
    }
    if pending.is_empty() || rate_count == 0 {
        st.eta_seconds = None;
        return;
    }
    let avg_rate = rate_sum / rate_count as f64;
    let workers = st.parallel.max(1) as usize;
    let mut worker_free = vec![0.0_f64; workers];
    pending.sort_by(|a, b| {
        b.rem
            .partial_cmp(&a.rem)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut job_etas: HashMap<usize, f64> = HashMap::new();
    for p in &pending {
        let rate = p.rate.unwrap_or(avg_rate).max(0.05);
        let w = worker_free
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let startup = if p.is_running { 0.0 } else { ETA_STARTUP_SEC };
        worker_free[w] += startup + p.rem / rate + ETA_TAIL_SEC;
        job_etas.insert(p.idx, worker_free[w]);
    }
    let batch_eta = worker_free.iter().copied().fold(0.0_f64, f64::max).max(0.0);
    st.eta_seconds = Some(round1(batch_eta));
    for (i, job) in st.jobs.iter_mut().enumerate() {
        if let Some(eta) = job_etas.get(&i) {
            job.eta_seconds = Some(round1(*eta));
        }
    }
}

fn recompute_progress(st: &mut EngineState) {
    let mut sum = 0.0;
    let mut weight_sum = 0.0;
    for j in &st.jobs {
        let w = if j.duration.is_finite() && j.duration > 0.0 {
            j.duration
        } else {
            0.0
        };
        sum += j.percent.clamp(0.0, 100.0) * w;
        weight_sum += w;
    }
    st.percent = if weight_sum > 0.0 {
        sum / weight_sum
    } else if !st.jobs.is_empty() {
        st.jobs
            .iter()
            .map(|j| j.percent.clamp(0.0, 100.0))
            .sum::<f64>()
            / st.jobs.len() as f64
    } else {
        0.0
    };
}

fn has_video_ext(path: &Path) -> bool {
    const EXTS: &[&str] = &[
        "mp4", "mkv", "avi", "mov", "ts", "m2ts", "m4v", "wmv", "flv", "rmvb", "webm", "mpg",
        "mpeg", "mts", "vob", "3gp", "asf", "rm", "m2v", "divx", "ogv",
    ];
    path.extension()
        .map(|e| EXTS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

fn canonical_key(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}

fn expand_input_paths(paths: Vec<String>) -> (Vec<String>, Vec<String>) {
    let mut files = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    for raw in paths {
        let p = PathBuf::from(&raw);
        if p.is_dir() {
            match fs::read_dir(&p) {
                Ok(entries) => {
                    let mut children: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|c| c.is_file() && has_video_ext(c))
                        .collect();
                    children.sort();
                    for f in children {
                        if seen.insert(canonical_key(&f)) {
                            files.push(f.to_string_lossy().into_owned());
                        }
                    }
                }
                Err(e) => errors.push(format!("无法读取文件夹 {raw}：{e}")),
            }
        } else if p.is_file() {
            if seen.insert(canonical_key(&p)) {
                files.push(p.to_string_lossy().into_owned());
            }
        } else {
            errors.push(format!("路径不存在或不是常规文件：{raw}"));
        }
    }
    (files, errors)
}

#[derive(Clone, Debug)]
struct InputSpec {
    file_id: String,
    path: String,
    custom_stem: Option<String>,
}

fn parse_inputs(payload: &Value) -> Result<Vec<InputSpec>, String> {
    let mut out = Vec::new();
    let mut ids = HashSet::new();
    if let Some(items) = payload["items"].as_array() {
        for (i, item) in items.iter().enumerate() {
            let path = item["path"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("第 {} 项缺少文件路径", i + 1))?;
            let file_id = item["id"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| i.to_string());
            if !ids.insert(file_id.clone()) {
                return Err(format!("输入项标识重复：{file_id}"));
            }
            let custom_stem = match item.get("customName") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let s = v.as_str().ok_or("customName 必须是字符串或 null")?;
                    Some(
                        ffmpeg::validate_custom_stem(s)
                            .map_err(|e| format!("文件 {} 的名称无效：{e}", i + 1))?,
                    )
                }
            };
            out.push(InputSpec {
                file_id,
                path: path.to_string(),
                custom_stem,
            });
        }
    } else if let Some(files) = payload["files"].as_array() {
        for (i, item) in files.iter().enumerate() {
            let path = item
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("files 中必须全部是文件路径字符串")?;
            out.push(InputSpec {
                file_id: i.to_string(),
                path: path.to_string(),
                custom_stem: None,
            });
        }
    } else {
        return Err("缺少文件列表".into());
    }
    if out.is_empty() {
        return Err("请先添加文件".into());
    }
    if out.len() > MAX_BATCH_FILES {
        return Err(format!("单批文件数不能超过 {MAX_BATCH_FILES}"));
    }
    Ok(out)
}

fn absolute_dir(dir: PathBuf) -> PathBuf {
    if dir.is_absolute() {
        dir
    } else {
        std::env::current_dir().map(|c| c.join(&dir)).unwrap_or(dir)
    }
}

fn output_dir_for_source(source: &str, opts: &Opts) -> PathBuf {
    absolute_dir(ffmpeg::output_dir_for(source, opts))
}

fn clean_verbatim_prefix(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn ensure_dir_writable(dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("无法创建输出目录 {}：{e}", dir.display()))?;
    let seq = WRITE_TEST_ID.fetch_add(1, Ordering::Relaxed);
    let probe_file = dir.join(format!(".tvp-write-test-{}-{seq}.tmp", std::process::id()));
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe_file)
            .map_err(|e| format!("输出目录不可写 {}：{e}", dir.display()))?;
        f.write_all(b"ok")
            .map_err(|e| format!("输出目录写入测试失败 {}：{e}", dir.display()))?;
    }
    fs::remove_file(&probe_file).map_err(|e| format!("无法清理写入测试文件：{e}"))?;
    Ok(clean_verbatim_prefix(
        fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()),
    ))
}

struct ReservationEntry {
    target: PathBuf,
    custom: bool,
    base_stem: String,
    dir: PathBuf,
}

struct ReservationTable {
    entries: BTreeMap<usize, ReservationEntry>,
}

impl ReservationTable {
    fn allocate(items: Vec<(usize, PathBuf, String, Option<String>)>) -> Self {
        let mut entries = BTreeMap::new();
        let mut used = HashSet::new();
        // 先为显式自定义名称预留（自定义优先于自动名）。
        for (idx, dir, _, custom) in &items {
            if let Some(stem) = custom {
                let path = unique_target(dir, stem, &used, true);
                used.insert(path_key(&path));
                entries.insert(
                    *idx,
                    ReservationEntry {
                        target: path,
                        custom: true,
                        base_stem: stem.clone(),
                        dir: dir.clone(),
                    },
                );
            }
        }
        for (idx, dir, base, custom) in items {
            if custom.is_some() {
                continue;
            }
            let path = unique_target(&dir, &base, &used, true);
            used.insert(path_key(&path));
            entries.insert(
                idx,
                ReservationEntry {
                    target: path,
                    custom: false,
                    base_stem: base,
                    dir,
                },
            );
        }
        Self { entries }
    }

    /// 自定义改名原子迁移：显式自定义名优先，冲突的自动名重新分配序号；显式名之间冲突则报错不修改。
    fn rename(&mut self, idx: usize, new_stem: &str) -> Result<Vec<(usize, PathBuf)>, String> {
        let entry = self.entries.get(&idx).ok_or("该任务没有可用的输出预留")?;
        let dir = entry.dir.clone();
        let raw_desired = ffmpeg::filename_from_stem(&dir, new_stem);
        let raw_key = path_key(&raw_desired);

        for (other_i, other) in &self.entries {
            if *other_i != idx && other.custom && path_key(&other.target) == raw_key {
                return Err(format!(
                    "与另一个自定义文件名冲突（任务序号 {}），请修改或换一个名字",
                    other_i + 1
                ));
            }
        }

        // 只有当前占用了该精确名字的自动任务需要让位；其余名称交给 unique_target 避让。
        let mut moving: HashSet<usize> = [idx].into_iter().collect();
        for (other_i, other) in &self.entries {
            if *other_i != idx && !other.custom && path_key(&other.target) == raw_key {
                moving.insert(*other_i);
            }
        }
        let reserved: HashSet<String> = self
            .entries
            .iter()
            .filter(|(i, _)| !moving.contains(i))
            .map(|(_, e)| path_key(&e.target))
            .collect();
        let desired = unique_target(&dir, new_stem, &reserved, true);

        let mut changes = vec![(idx, desired.clone())];
        let mut reserved: HashSet<String> = self
            .entries
            .iter()
            .filter(|(i, _)| !moving.contains(i))
            .map(|(_, e)| path_key(&e.target))
            .chain(std::iter::once(path_key(&desired)))
            .collect();
        let mut auto_to_move: Vec<usize> = moving.into_iter().filter(|i| *i != idx).collect();
        auto_to_move.sort_unstable();
        for other_i in auto_to_move {
            let e = &self.entries[&other_i];
            let path = unique_target(&e.dir, &e.base_stem, &reserved, true);
            reserved.insert(path_key(&path));
            changes.push((other_i, path));
        }
        for (i, path) in &changes {
            if let Some(e) = self.entries.get_mut(i) {
                e.target = path.clone();
                if *i == idx {
                    e.custom = true;
                    e.base_stem = new_stem.to_string();
                }
            }
        }
        changes.sort_by_key(|(i, _)| *i);
        Ok(changes)
    }
}

fn path_key(path: &Path) -> String {
    let normalized = match path.parent() {
        Some(parent) if parent.exists() => fs::canonicalize(parent)
            .ok()
            .map(|p| p.join(path.file_name().unwrap_or_default()))
            .unwrap_or_else(|| path.to_path_buf()),
        _ => path.to_path_buf(),
    };
    normalized
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase()
}

fn unique_target(dir: &Path, stem: &str, reserved: &HashSet<String>, check_disk: bool) -> PathBuf {
    let mut n = 0u32;
    loop {
        let candidate_stem = if n == 0 {
            stem.to_string()
        } else {
            format!("{stem}_{n}")
        };
        let path = ffmpeg::filename_from_stem(dir, &candidate_stem);
        let blocked = reserved.contains(&path_key(&path)) || (check_disk && path.exists());
        if !blocked {
            return path;
        }
        n = n.saturating_add(1);
    }
}

pub fn start(app: &Shared, payload: &Value) -> Value {
    match start_inner(app, payload) {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "error": e}),
    }
}

fn start_inner(app: &Shared, payload: &Value) -> Result<Value, String> {
    let inputs = parse_inputs(payload)?;
    let accel_now = app.accel_snapshot();
    if app.accel_pending.load(Ordering::SeqCst) && payload["accel"].as_str() == Some("gpu") {
        return Err("正在检测硬件编码器，请稍候再选 GPU，或先使用 CPU 编码".into());
    }
    let mut opts = Opts::from_payload(payload, &app.features, accel_now.gpu)?;
    if !opts.outdir.is_empty() {
        let canonical = ensure_dir_writable(Path::new(&opts.outdir))?;
        opts.outdir = canonical.to_string_lossy().into_owned();
    }

    // 预检所有显式自定义目标（按完整目录路径判断，不混淆不同源目录下的同名文件）。
    let mut explicit_seen: HashMap<String, usize> = HashMap::new();
    for (i, input) in inputs.iter().enumerate() {
        let Some(stem) = &input.custom_stem else {
            continue;
        };
        let dir = output_dir_for_source(&input.path, &opts);
        let target = ffmpeg::filename_from_stem(&dir, stem);
        if target.to_string_lossy().encode_utf16().count() > 240 {
            return Err(format!(
                "第 {} 个文件的完整输出路径过长，请缩短目录或文件名",
                i + 1
            ));
        }
        let key = path_key(&target);
        if let Some(other) = explicit_seen.insert(key, i) {
            return Err(format!(
                "第 {} 个与第 {} 个文件的自定义输出路径相同：{}",
                other + 1,
                i + 1,
                target.display()
            ));
        }
    }

    let batch_id = NEXT_BATCH_ID.fetch_add(1, Ordering::Relaxed);
    let batch = Arc::new(BatchContext {
        id: batch_id,
        cancel: Arc::new(AtomicBool::new(false)),
        job: Arc::new(JobGroup::new().map_err(|e| format!("无法创建进程回收 Job：{e}"))?),
    });

    let jobs: Vec<JobState> = inputs
        .iter()
        .enumerate()
        .map(|(i, input)| {
            let provisional_stem = input.custom_stem.clone().unwrap_or_else(|| {
                format!(
                    "{}_TV",
                    ffmpeg::sanitize_auto_stem(
                        Path::new(&input.path)
                            .file_stem()
                            .map(|s| s.to_string_lossy())
                            .as_deref()
                            .unwrap_or("video")
                    )
                )
            });
            let target = ffmpeg::filename_from_stem(
                &output_dir_for_source(&input.path, &opts),
                &provisional_stem,
            );
            JobState {
                index: i,
                file_id: input.file_id.clone(),
                name: target
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{provisional_stem}.mp4")),
                source_name: Path::new(&input.path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| input.path.clone()),
                percent: 0.0,
                state: "probing".into(),
                stage: "读取媒体信息".into(),
                encoder: None,
                fallback: false,
                color_fallback: false,
                error: None,
                output_path: Some(target.to_string_lossy().into_owned()),
                custom_name: input.custom_stem.clone(),
                duration: 0.0,
                eta_seconds: None,
                speed_x: None,
            }
        })
        .collect();

    // 批次锁 -> 状态锁（与 cancel 的“先克隆 batch、释放后再锁 state”不构成反向嵌套）。
    let mut batch_slot = app.batch.lock().unwrap();
    {
        let mut st = app.state.lock().unwrap();
        if st.running {
            return Err("已有任务正在运行或停止中".into());
        }
        *st = EngineState {
            running: true,
            cancel: false,
            phase: "probing".into(),
            batch_id,
            index: 0,
            total: jobs.len(),
            percent: 0.0,
            eta_seconds: None,
            elapsed_sec: None,
            speed_x: None,
            status: "正在检查输入文件…".into(),
            logs: Vec::new(),
            log_total: 0,
            jobs,
            outputs: Vec::new(),
            parallel: opts.parallel,
            parallel_auto: opts.parallel_auto,
            revision: 1,
        };
        *app.progress.lock().unwrap() = ProgressMetrics::start(batch_id);
        *app.reservations.lock().unwrap() = None;
        *batch_slot = Some(batch.clone());
    }
    drop(batch_slot);

    let response_total = inputs.len();
    let response_parallel = opts.parallel;
    let response_auto = opts.parallel_auto;
    let response_accel = opts.accel.clone();
    let app_clone = app.clone();
    let spawn_result = std::thread::Builder::new()
        .name(format!("tvp-batch-{batch_id}"))
        .spawn(move || run_batch(&app_clone, batch, inputs, opts));
    if let Err(e) = spawn_result {
        {
            let mut st = app.state.lock().unwrap();
            st.running = false;
            st.phase = "idle".into();
            st.status = format!("无法启动调度线程：{e}");
        }
        *app.batch.lock().unwrap() = None;
        return Err(format!("无法启动调度线程：{e}"));
    }

    Ok(
        json!({"ok": true, "batch_id": batch_id, "total": response_total, "parallel": response_parallel, "parallelAuto": response_auto, "accel": response_accel}),
    )
}

struct VolumeInfo {
    fs_name: String,
    free_bytes: u64,
    removable: bool,
}

#[cfg(windows)]
fn wide_null(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn volume_info(dir: &Path) -> Option<VolumeInfo> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
    };
    let abs = absolute_dir(dir.to_path_buf());
    let path_w = wide_null(abs.as_os_str());
    unsafe {
        let mut root = [0u16; 260];
        if GetVolumePathNameW(path_w.as_ptr(), root.as_mut_ptr(), root.len() as u32) == 0 {
            return None;
        }
        let mut fs_buf = [0u16; 64];
        if GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_buf.as_mut_ptr(),
            fs_buf.len() as u32,
        ) == 0
        {
            return None;
        }
        let fs_len = fs_buf.iter().position(|c| *c == 0).unwrap_or(fs_buf.len());
        let fs_name = String::from_utf16_lossy(&fs_buf[..fs_len]);
        let mut free = 0u64;
        if GetDiskFreeSpaceExW(
            root.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ) == 0
        {
            return None;
        }
        let drive_type = GetDriveTypeW(root.as_ptr());
        Some(VolumeInfo {
            fs_name,
            free_bytes: free,
            removable: drive_type == 2,
        })
    }
}

#[cfg(not(windows))]
fn volume_info(_dir: &Path) -> Option<VolumeInfo> {
    let _ = std::mem::size_of::<VolumeInfo>();
    None
}

fn format_bytes_short(bytes: u64) -> String {
    format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
}

fn run_batch(app: &Shared, batch: Arc<BatchContext>, inputs: Vec<InputSpec>, opts: Opts) {
    let paths: Vec<String> = inputs.iter().map(|i| i.path.clone()).collect();
    let results = app.probe_batch(&paths, Some(batch.cancel.clone()));
    let mut infos: Vec<Option<MediaInfo>> = vec![None; inputs.len()];
    let mut messages = Vec::new();

    {
        let mut st = app.state.lock().unwrap();
        for (i, r) in results.into_iter().enumerate() {
            match r {
                Ok(info) => {
                    if !batch.cancelled() {
                        st.jobs[i].duration = info.duration;
                        st.jobs[i].stage = "已读取信息".into();
                        infos[i] = Some(info);
                    } else {
                        st.jobs[i].state = "stopped".into();
                        st.jobs[i].stage = "已停止".into();
                    }
                }
                Err(e) if batch.cancelled() || e == "探测已取消" || e == "媒体探测已取消" =>
                {
                    st.jobs[i].state = "stopped".into();
                    st.jobs[i].stage = "已停止".into();
                }
                Err(e) => {
                    st.jobs[i].state = "failed".into();
                    st.jobs[i].stage = "探测失败".into();
                    st.jobs[i].error = Some(e.clone());
                    messages.push(format!("跳过 {}：{e}", inputs[i].path));
                }
            }
        }
        st.index = terminal_count(&st);
        recompute_progress(&mut st);
        st.revision = st.revision.wrapping_add(1);
    }
    for m in messages {
        app.log(m);
    }

    if batch.cancelled() {
        app.finish(batch.id);
        return;
    }

    let mut plans: Vec<Option<MediaPlan>> = vec![None; inputs.len()];
    for i in 0..inputs.len() {
        let Some(info) = &infos[i] else { continue };
        if st_job_state(app, i) != "queued" && st_job_state(app, i) != "probing" {
            continue;
        }
        if info.hdr && !(opts.libplacebo || (opts.zscale && opts.tonemap)) {
            app.mark_job_failed(
                i,
                "当前 ffmpeg 缺少 HDR 色调映射所需的 libplacebo 或 zscale+tonemap".into(),
            );
            continue;
        }
        match ffmpeg::build_plan(info, &opts) {
            Ok(plan) => plans[i] = Some(plan),
            Err(e) => app.mark_job_failed(i, e),
        }
    }

    // 磁盘空间、FAT32 和输出目录可写性预检，并按可移动盘决定本地暂存。
    let mut groups: BTreeMap<String, (PathBuf, Vec<usize>)> = BTreeMap::new();
    for i in 0..inputs.len() {
        if infos[i].is_some() && plans[i].is_some() && st_job_state(app, i) == "probing" {
            let dir = output_dir_for_source(&inputs[i].path, &opts);
            let key = path_key(&dir);
            groups
                .entry(key)
                .or_insert_with(|| (dir, Vec::new()))
                .1
                .push(i);
        }
    }

    let mut storage_ok: HashSet<usize> = HashSet::new();
    let mut staged_jobs: HashSet<usize> = HashSet::new();
    for (_, (dir, indices)) in groups {
        let canonical_dir = match ensure_dir_writable(&dir) {
            Ok(d) => d,
            Err(e) => {
                for i in indices {
                    app.mark_job_failed(i, e.clone());
                }
                continue;
            }
        };
        let est_items: Vec<EstimateItem> = indices
            .iter()
            .map(|&i| infos[i].as_ref().unwrap().to_estimate_item())
            .collect();
        let est = match estimate::estimate_files(&est_items, &opts.to_estimate_options()) {
            Ok(e) => e,
            Err(e) => {
                for i in indices {
                    app.mark_job_failed(i, e.clone());
                }
                continue;
            }
        };
        let mut group_ok: Vec<usize> = Vec::new();
        let vol = volume_info(&canonical_dir);
        let is_fat32 = vol.as_ref().is_some_and(|v| {
            v.fs_name.to_ascii_uppercase().starts_with("FAT32")
                || v.fs_name.eq_ignore_ascii_case("FAT")
        });
        for (pos, &i) in indices.iter().enumerate() {
            let fe = &est.files[pos];
            if is_fat32 {
                if opts.target_size_mb.is_some() || opts.bitrate != "auto" {
                    if fe.estimated_bytes > FAT32_SAFE_BYTES {
                        app.mark_job_failed(i, format!("目标盘为 FAT32，预计单文件 {} 超过安全上限（约 3.8 GB）。请降低码率或使用目标大小上限模式。", format_bytes_short(fe.estimated_bytes)));
                        continue;
                    }
                } else if fe.high_bytes > FAT32_SAFE_BYTES {
                    app.log(format!("FAT32 提示：{} 的质量模式体积区间上界超过 4 GiB，建议改用固定码率或目标容量模式。", info_name(&infos[i])));
                }
            }
            if !fe.feasible {
                app.mark_job_failed(
                    i,
                    "目标大小过小，反算视频码率低于 300 kbps 下限，无法保证基本画质".into(),
                );
                continue;
            }
            group_ok.push(i);
        }
        if let Some(v) = &vol {
            let needed: u64 = group_ok
                .iter()
                .map(|&i| {
                    let e =
                        est.files[indices.iter().position(|x| x == &i).unwrap()].estimated_bytes;
                    if e > 0 {
                        e
                    } else {
                        infos[i]
                            .as_ref()
                            .map(|m| m.size.max(1.0) as u64)
                            .unwrap_or(1)
                    }
                })
                .sum();
            if v.free_bytes < needed {
                for i in group_ok {
                    app.mark_job_failed(
                        i,
                        format!(
                            "目标盘剩余空间不足（预计需约 {}，可用 {}）",
                            format_bytes_short(needed),
                            format_bytes_short(v.free_bytes)
                        ),
                    );
                }
                continue;
            }
            if v.removable {
                let local_tmp = std::env::temp_dir();
                let local_free = volume_info(&local_tmp).map(|v| v.free_bytes).unwrap_or(0);
                if local_free > needed.saturating_mul(2) {
                    for &i in &group_ok {
                        staged_jobs.insert(i);
                    }
                    app.log("检测到可移动存储目标：先写入本地高速暂存，再分块拷入目标盘，减少 U 盘二次搬移 I/O");
                }
            }
        }
        for i in group_ok {
            storage_ok.insert(i);
        }
    }

    let valid_indices: Vec<usize> = (0..inputs.len())
        .filter(|&i| {
            storage_ok.contains(&i)
                && infos[i].is_some()
                && plans[i].is_some()
                && st_job_state(app, i) == "probing"
        })
        .collect();

    if valid_indices.is_empty() || batch.cancelled() {
        app.finish(batch.id);
        return;
    }

    let hdr_count = valid_indices
        .iter()
        .filter(|&&i| infos[i].as_ref().unwrap().hdr)
        .count();
    let sdr_count = valid_indices.len() - hdr_count;
    let accel_now = app.accel_snapshot();
    let gpu_mode = opts.use_gpu() && accel_now.gpu;
    let effective_parallel = if opts.parallel_auto {
        ffmpeg::adaptive_parallel(hdr_count, sdr_count, gpu_mode, accel_now.cpu_logical)
    } else {
        opts.parallel as usize
    }
    .min(valid_indices.len())
    .max(1);

    let local_stage_root = if staged_jobs.is_empty() {
        PathBuf::new()
    } else {
        dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("TVVideoPro")
            .join("staging")
            .join(format!("batch-{}", batch.id))
    };

    // 在同一把状态锁下建预留表并转为 queued，消除“排队改名”与“预留建立”之间的窗口。
    {
        let mut st = app.state.lock().unwrap();
        if st.cancel || batch.cancelled() {
            drop(st);
            app.finish(batch.id);
            return;
        }
        let alloc_items: Vec<_> = valid_indices
            .iter()
            .map(|&i| {
                let info = infos[i].as_ref().unwrap();
                let plan = plans[i].as_ref().unwrap();
                let dir = output_dir_for_source(&inputs[i].path, &opts);
                (
                    i,
                    dir,
                    ffmpeg::default_auto_stem(info, plan, &opts),
                    st.jobs[i].custom_name.clone(),
                )
            })
            .collect();
        let table = Arc::new(Mutex::new(ReservationTable::allocate(alloc_items)));
        {
            let t = table.lock().unwrap();
            for &i in &valid_indices {
                let e = &t.entries[&i];
                st.jobs[i].name = e
                    .target
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                st.jobs[i].output_path = Some(e.target.to_string_lossy().into_owned());
                st.jobs[i].state = "queued".into();
                st.jobs[i].stage = "排队中".into();
            }
        }
        *app.reservations.lock().unwrap() = Some(table.clone());
        st.parallel = effective_parallel as u8;
        st.phase = "running".into();
        st.status = format!("并发 {effective_parallel} 开始转换");
        st.revision = st.revision.wrapping_add(1);
    }

    let queue = Arc::new(Mutex::new(
        valid_indices.iter().copied().collect::<VecDeque<_>>(),
    ));
    let cpu_threads = (accel_now.cpu_logical / effective_parallel.max(1)).max(2);
    let run_cfg = JobRunContext {
        app,
        batch: &batch,
        opts: &opts,
        cpu_threads,
        local_stage_root: &local_stage_root,
    };

    std::thread::scope(|scope| {
        for _ in 0..effective_parallel {
            scope.spawn(|| loop {
                let idx = {
                    let mut q = queue.lock().unwrap();
                    q.pop_front()
                };
                let Some(i) = idx else { break };
                let target = {
                    let mut st = app.state.lock().unwrap();
                    if st.cancel || batch.cancelled() {
                        break;
                    }
                    let res_guard = app.reservations.lock().unwrap();
                    let Some(table_arc) = res_guard.as_ref() else {
                        break;
                    };
                    let t = table_arc.lock().unwrap();
                    let target = t.entries[&i].target.clone();
                    drop(t);
                    drop(res_guard);
                    if st.jobs[i].state != "queued" {
                        continue;
                    }
                    st.jobs[i].state = "running".into();
                    st.jobs[i].stage = "转码中".into();
                    let name = st.jobs[i].name.clone();
                    st.status = format!("正在转换 {name}");
                    st.revision = st.revision.wrapping_add(1);
                    target
                };
                let info = infos[i].as_ref().unwrap();
                let plan = plans[i].as_ref().unwrap();
                let use_local =
                    staged_jobs.contains(&i) && !local_stage_root.as_os_str().is_empty();
                run_job(&run_cfg, i, info, plan, target, use_local);
            });
        }
    });

    if !local_stage_root.as_os_str().is_empty() {
        let _ = fs::remove_dir_all(&local_stage_root);
    }
    app.finish(batch.id);
}

fn st_job_state(app: &App, idx: usize) -> String {
    app.state
        .lock()
        .unwrap()
        .jobs
        .get(idx)
        .map(|j| j.state.clone())
        .unwrap_or_default()
}

fn info_name(info: &Option<MediaInfo>) -> String {
    info.as_ref()
        .map(|i| i.name.clone())
        .unwrap_or_else(|| "文件".into())
}

struct PartFilesGuard {
    paths: Vec<PathBuf>,
    armed: bool,
}

impl Drop for PartFilesGuard {
    fn drop(&mut self) {
        if self.armed {
            for p in &self.paths {
                let _ = fs::remove_file(p);
            }
        }
    }
}

struct JobRunContext<'a> {
    app: &'a Shared,
    batch: &'a Arc<BatchContext>,
    opts: &'a Opts,
    cpu_threads: usize,
    local_stage_root: &'a Path,
}

fn run_job(
    ctx: &JobRunContext<'_>,
    idx: usize,
    info: &MediaInfo,
    plan: &MediaPlan,
    target: PathBuf,
    use_local: bool,
) {
    let app = ctx.app;
    let batch = ctx.batch;
    let opts = ctx.opts;
    let cpu_threads = ctx.cpu_threads;
    let local_stage_root = ctx.local_stage_root;
    if use_local {
        if let Err(e) = fs::create_dir_all(local_stage_root) {
            app.mark_job_failed(idx, format!("无法创建本地暂存目录：{e}"));
            return;
        }
    }
    let part = if use_local {
        local_stage_root.join(format!("job-{idx}-{}.part.mp4", batch.id))
    } else {
        let dir = target.parent().unwrap_or(Path::new("."));
        dir.join(format!(
            ".{}.part-{}-{}.mp4",
            target
                .file_stem()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default(),
            batch.id,
            idx
        ))
    };
    let copy_part = copy_part_path(&target, batch.id, idx);
    let mut guard = PartFilesGuard {
        paths: vec![part.clone(), copy_part.clone()],
        armed: true,
    };

    app.log(format!(
        "开始：{} → {}",
        info.name,
        target
            .file_name()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default()
    ));

    {
        let mut st = app.state.lock().unwrap();
        if plan.expected_duration > 0.0 {
            st.jobs[idx].duration = plan.expected_duration;
            recompute_progress(&mut st);
        }
    }
    let mut spec = ffmpeg::initial_attempt(info, opts);
    let mut attempted = Vec::new();
    let mut gpu_failed = false;
    let mut last_error = String::new();

    loop {
        if batch.cancelled() {
            break;
        }
        attempted.push(spec);
        let accel_now = app.accel_snapshot();
        let cmd = ffmpeg::build_candidate(
            &app.ffmpeg,
            info,
            opts,
            &accel_now,
            plan,
            spec,
            ffmpeg::RenderTarget {
                cpu_threads,
                path: &part,
            },
        );
        if attempted.len() == 1 {
            let mode = if spec.gpu {
                format!("GPU {}", accel_now.label)
            } else {
                "CPU libx264".into()
            };
            let color_note = match spec.color {
                ColorMode::Placebo => "libplacebo BT.2390（合并缩放）",
                ColorMode::Software => "软件兼容色调映射",
                ColorMode::Sdr => "SDR",
            };
            app.log(format!(
                "编码配置：{mode}；{color_note}；Level {}",
                plan.level
            ));
        }

        let encode_cap = if use_local { 90.0 } else { 99.0 };
        let progress_app = app.clone();
        let batch_id = batch.id;
        let duration = info.duration;
        let on_stdout: LineCallback = Arc::new(move |line: &str| {
            if let Some(sec) = ffmpeg::parse_out_time(line) {
                progress_app.update_job_progress(batch_id, idx, sec, encode_cap);
            }
        });
        let _ = duration;
        let encoder_app = app.clone();
        let on_stderr: LineCallback = Arc::new(move |line: &str| {
            if let Some(enc) = ffmpeg::parse_encoder_line(line) {
                encoder_app.set_job_encoder_if_running(idx, enc);
            }
        });

        let outcome = run_process(
            &app.ffmpeg,
            &cmd[1..],
            ProcessConfig {
                timeout: Duration::from_secs(6 * 3600),
                activity_timeout: Some(Duration::from_secs(600)),
                cancel: Some(batch.cancel.clone()),
                stdout_limit: 0,
                stderr_limit: 256 * 1024,
                keep_stdout: false,
                job: Some(batch.job.clone()),
                on_stdout_line: Some(on_stdout),
                on_stderr_line: Some(on_stderr),
            },
        );

        let kind = match outcome {
            Err(e) => {
                last_error = e.clone();
                app.log(format!("启动或运行错误：{e}"));
                if batch.cancelled() {
                    break;
                }
                FailureKind::Verify
            }
            Ok(o) if o.cancelled || batch.cancelled() => {
                last_error = "已取消".into();
                break;
            }
            Ok(o) if !o.success() => {
                let stderr = o.stderr_text();
                let summary = ffmpeg::summarize_stderr(&stderr);
                last_error = format!("退出码 {}：{summary}", o.code);
                app.log(format!("编码尝试失败：{last_error}"));
                ffmpeg::classify_failure(&stderr, o.code, o.timed_out)
            }
            Ok(_) => {
                app.set_job_stage(idx, "校验输出");
                match ffmpeg::verify_output(&app.ffprobe, &part, info, plan) {
                    Ok(mut out_info) => {
                        app.set_job_stage(idx, "提交输出");
                        match commit_verified(
                            &part, &target, use_local, batch, app, idx, &copy_part,
                        ) {
                            Ok(()) => {
                                let encoder = app.state.lock().unwrap().jobs[idx]
                                    .encoder
                                    .clone()
                                    .unwrap_or_else(|| out_info.vcodec.clone());
                                let mut st = app.state.lock().unwrap();
                                st.jobs[idx].state = "done".into();
                                st.jobs[idx].stage = "完成".into();
                                st.jobs[idx].percent = 100.0;
                                st.jobs[idx].fallback = gpu_failed;
                                st.jobs[idx].color_fallback =
                                    spec.color == ColorMode::Software && info.hdr;
                                st.jobs[idx].encoder = Some(encoder.clone());
                                st.jobs[idx].error = None;
                                st.jobs[idx].output_path =
                                    Some(target.to_string_lossy().into_owned());
                                out_info.path = target.to_string_lossy().into_owned();
                                out_info.name = target
                                    .file_name()
                                    .map(|s| s.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                st.outputs.push(out_info.clone());
                                let size_mb = out_info.size / 1_048_576.0;
                                let label = format!(
                                    "完成：{}  {}×{}  {}  {:.1}fps  {:.1}MB  编码器 {}",
                                    target
                                        .file_name()
                                        .map(|s| s.to_string_lossy())
                                        .unwrap_or_default(),
                                    out_info.width,
                                    out_info.height,
                                    out_info.vcodec,
                                    out_info.fps,
                                    size_mb,
                                    encoder
                                );
                                App::push_log(&mut st, label);
                                st.index = terminal_count(&st);
                                recompute_progress(&mut st);
                                guard.armed = false;
                                return;
                            }
                            Err(e) => {
                                last_error = e;
                                if batch.cancelled() {
                                    break;
                                }
                                if last_error.starts_with("写入")
                                    || last_error.contains("空间")
                                    || last_error.contains("拒绝")
                                {
                                    break;
                                }
                                FailureKind::Verify
                            }
                        }
                    }
                    Err(e) => {
                        last_error = e.clone();
                        app.log(format!("输出校验未通过：{e}"));
                        FailureKind::Verify
                    }
                }
            }
        };

        if let Some(next) = ffmpeg::next_attempt(spec, kind, opts, &attempted) {
            if spec.gpu && !next.gpu {
                gpu_failed = true;
                {
                    let mut st = app.state.lock().unwrap();
                    st.jobs[idx].fallback = true;
                    st.jobs[idx].stage = "CPU 回退中".into();
                    st.revision = st.revision.wrapping_add(1);
                }
                app.log(format!("GPU 编码失败，回退 CPU：{}", info.name));
            } else if spec.color != ColorMode::Software && next.color == ColorMode::Software {
                {
                    let mut st = app.state.lock().unwrap();
                    st.jobs[idx].color_fallback = true;
                    st.jobs[idx].stage = "兼容色调映射".into();
                    st.revision = st.revision.wrapping_add(1);
                }
                app.log(format!(
                    "色调映射初始化失败，改用软件兼容模式：{}",
                    info.name
                ));
            }
            let _ = fs::remove_file(&part);
            spec = next;
            continue;
        }
        break;
    }

    let mut st = app.state.lock().unwrap();
    let cancelled = batch.cancelled() || st.cancel;
    st.jobs[idx].state = if cancelled {
        "stopped".into()
    } else {
        "failed".into()
    };
    st.jobs[idx].stage = if cancelled {
        "已停止".into()
    } else {
        "失败".into()
    };
    st.jobs[idx].error = if cancelled {
        None
    } else {
        Some(last_error.clone())
    };
    if !cancelled {
        App::push_log(&mut st, format!("失败：{} — {}", info.name, last_error));
    }
    st.index = terminal_count(&st);
    recompute_progress(&mut st);
    st.revision = st.revision.wrapping_add(1);
}

fn copy_part_path(target: &Path, batch_id: u64, idx: usize) -> PathBuf {
    let dir = target.parent().unwrap_or(Path::new("."));
    dir.join(format!(
        ".{}.copy-{}-{}.part",
        target
            .file_stem()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default(),
        batch_id,
        idx
    ))
}

fn commit_verified(
    part: &Path,
    target: &Path,
    use_local: bool,
    batch: &BatchContext,
    app: &App,
    idx: usize,
    copy_part: &Path,
) -> Result<(), String> {
    if batch.cancelled() {
        return Err("任务已取消".into());
    }
    if !use_local {
        fs::rename(part, target)
            .map_err(|e| format!("提交输出文件失败（目标可能已被外部占用）：{e}"))?;
        return Ok(());
    }

    app.set_job_stage(idx, "写入目标存储");
    let result = (|| {
        let mut src = fs::File::open(part).map_err(|e| format!("读取本地暂存文件失败：{e}"))?;
        let total = src.metadata().map_err(|e| e.to_string())?.len();
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(copy_part)
            .map_err(|e| format!("写入目标目录失败（权限/空间）：{e}"))?;
        let mut buf = vec![0u8; 4 * 1024 * 1024];
        let mut copied = 0u64;
        loop {
            if batch.cancelled() {
                return Err("拷贝已取消".into());
            }
            let n = src
                .read(&mut buf)
                .map_err(|e| format!("读取暂存文件失败：{e}"))?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])
                .map_err(|e| format!("写入目标盘失败：{e}"))?;
            copied += n as u64;
            let mut st = app.state.lock().unwrap();
            st.jobs[idx].percent = if total > 0 {
                90.0 + 9.9 * (copied as f64 / total as f64)
            } else {
                99.0
            };
            recompute_progress(&mut st);
            st.revision = st.revision.wrapping_add(1);
        }
        dst.flush().map_err(|e| format!("刷新目标文件失败：{e}"))?;
        drop(dst);
        fs::rename(copy_part, target).map_err(|e| format!("提交目标文件失败：{e}"))?;
        let _ = fs::remove_file(part);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(copy_part);
    }
    result
}

/// 纯预览：返回与当前参数一致、考虑了磁盘同名后缀的最终文件名。
pub fn preview_plan(app: &Shared, payload: &Value) -> Value {
    let inputs = match parse_inputs(payload) {
        Ok(v) => v,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let opts = match Opts::from_payload(payload, &app.features, app.accel_snapshot().gpu) {
        Ok(v) => v,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let raw_items = payload["items"].as_array().cloned().unwrap_or_default();
    let mut alloc = Vec::new();
    let mut infos_out = Vec::new();
    for (i, input) in inputs.iter().enumerate() {
        let media: MediaInfo = match raw_items.get(i) {
            Some(v) if v.get("width").and_then(Value::as_u64).unwrap_or(0) > 0 => {
                match serde_json::from_value::<MediaInfo>(v.clone()) {
                    Ok(m) => m,
                    Err(e) => {
                        return json!({"ok": false, "error": format!("预览媒体信息格式错误：{e}")})
                    }
                }
            }
            _ => match app.probe_one_cached(&input.path, None) {
                Ok(m) => m,
                Err(e) => return json!({"ok": false, "error": e}),
            },
        };
        let plan = match ffmpeg::build_plan(&media, &opts) {
            Ok(p) => p,
            Err(e) => return json!({"ok": false, "error": e}),
        };
        let dir = output_dir_for_source(&input.path, &opts);
        let base = ffmpeg::default_auto_stem(&media, &plan, &opts);
        alloc.push((i, dir, base, input.custom_stem.clone()));
        infos_out.push(input.custom_stem.is_some());
    }
    let table = ReservationTable::allocate(alloc);
    let items: Vec<Value> = (0..inputs.len()).map(|i| {
        let e = &table.entries[&i];
        json!({
            "file_id": inputs[i].file_id,
            "name": e.target.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            "path": e.target.to_string_lossy(),
            "custom": infos_out[i],
        })
    }).collect();
    json!({"ok": true, "items": items})
}

pub fn estimate(app: &Shared, payload: &Value) -> Value {
    let opts = match Opts::from_payload(payload, &app.features, true) {
        Ok(o) => o,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let mut items = Vec::new();
    if let Some(arr) = payload["estimateItems"].as_array() {
        for v in arr {
            match serde_json::from_value::<EstimateItem>(v.clone()) {
                Ok(item) => items.push(item),
                Err(e) => return json!({"ok": false, "error": format!("估算项格式错误：{e}")}),
            }
        }
    } else if let Some(arr) = payload["items"].as_array() {
        for (i, v) in arr.iter().enumerate() {
            if let Ok(m) = serde_json::from_value::<MediaInfo>(v.clone()) {
                items.push(m.to_estimate_item());
                continue;
            }
            if let Some(path) = v["path"].as_str().filter(|s| !s.trim().is_empty()) {
                match app.probe_one_cached(path, None) {
                    Ok(m) => {
                        items.push(m.to_estimate_item());
                        continue;
                    }
                    Err(e) => {
                        return json!({"ok": false, "error": format!("第 {} 个文件探测失败：{e}", i + 1)})
                    }
                }
            }
            return json!({"ok": false, "error": format!("第 {} 个估算项缺少有效的媒体参数或文件路径", i + 1)});
        }
    }
    match estimate::estimate_files(&items, &opts.to_estimate_options()) {
        Ok(summary) => {
            let mut v = serde_json::to_value(summary).unwrap_or(Value::Null);
            v["ok"] = json!(true);
            v
        }
        Err(e) => json!({"ok": false, "error": e}),
    }
}

/// 选择聚合吞吐最高的并发数；在最高吞吐 3% 以内优先选更少的并发以节省内存。
pub fn choose_best_parallel(results: &[(usize, f64)]) -> Option<usize> {
    let best = results.iter().map(|r| r.1).fold(0.0_f64, f64::max);
    if best <= 0.0 {
        return None;
    }
    results
        .iter()
        .filter(|r| r.1 >= best * 0.97)
        .map(|r| r.0)
        .min()
}

/// 把完整编码命令改写为输出到 null 的纯测速参数：
/// 成对移除 -movflags / -progress / -t 及其参数值，避免残留孤立标志吞掉后续参数或产生重复输出目标。
fn null_bench_args(full_cmd: &[String], sample_sec: f64) -> Vec<String> {
    let mut out = Vec::with_capacity(full_cmd.len());
    let mut skip_next = false;
    for arg in full_cmd
        .iter()
        .skip(1)
        .take(full_cmd.len().saturating_sub(2))
    {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(arg.as_str(), "-movflags" | "-progress" | "-t") {
            skip_next = true;
            continue;
        }
        out.push(arg.clone());
    }
    out.extend([
        "-t".into(),
        format!("{sample_sec:.3}"),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]);
    out
}

#[derive(Default)]
struct RateProbe {
    samples: Vec<(Instant, f64)>,
}

impl RateProbe {
    fn observe(&mut self, sec: f64, now: Instant) {
        if !sec.is_finite() || sec < 0.0 {
            return;
        }
        if let Some(&(_, last_sec)) = self.samples.last() {
            if sec <= last_sec {
                return;
            }
        }
        self.samples.push((now, sec));
        if self.samples.len() > 64 {
            self.samples.remove(0);
        }
    }

    /// 返回持续实时倍速（输出内容秒 / 墙钟秒）。
    /// 丢弃开头约 1 秒（进程启动与编码器预热），只用其后的进度斜率，避免短片段测速被启动开销明显拉低。
    fn sustained_x(&self) -> Option<f64> {
        let &(t_first, _) = self.samples.first()?;
        let &(t_last, s_last) = self.samples.last()?;
        let start_idx = self
            .samples
            .iter()
            .position(|(t, _)| t.duration_since(t_first) >= Duration::from_secs(1))?;
        if self.samples.len() - start_idx < 2 {
            return None;
        }
        let (t0, s0) = self.samples[start_idx];
        let dt = t_last.duration_since(t0).as_secs_f64();
        let ds = s_last - s0;
        if dt >= 0.4 && ds > 0.1 {
            Some((ds / dt).clamp(0.05, 20.0))
        } else {
            None
        }
    }
}

pub fn recommend_parallel(app: &Shared, payload: &Value) -> Value {
    let Some(first_path) = payload["path"].as_str() else {
        return json!({"ok": false, "error": "缺少用于测速的样本文件"});
    };
    let accel_now = app.accel_snapshot();
    let opts = match Opts::from_payload(payload, &app.features, accel_now.gpu) {
        Ok(o) => o,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let info = match app.probe_one_cached(first_path, None) {
        Ok(i) => i,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let plan = match ffmpeg::build_plan(&info, &opts) {
        Ok(p) => p,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let sample_sec = if info.duration.is_finite() && info.duration > 0.0 {
        info.duration.clamp(2.0, 4.0)
    } else {
        4.0
    };

    let candidates = [1usize, 2, 3];
    let mut results = Vec::new();
    for n in candidates {
        let started = std::time::Instant::now();
        let mut threads = Vec::new();
        let mut probes: Vec<Arc<Mutex<RateProbe>>> = Vec::new();
        for _ in 0..n {
            let threads_per = (accel_now.cpu_logical / n).max(2);
            let mut opts_n = opts.clone();
            opts_n.parallel = n as u8;
            let plan_n = ffmpeg::build_plan(&info, &opts_n).unwrap_or_else(|_| plan.clone());
            let cmd = ffmpeg::build_candidate(
                &app.ffmpeg,
                &info,
                &opts_n,
                &accel_now,
                &plan_n,
                ffmpeg::initial_attempt(&info, &opts_n),
                ffmpeg::RenderTarget {
                    cpu_threads: threads_per,
                    path: Path::new("null-out"),
                },
            );
            let args = null_bench_args(&cmd, sample_sec);
            let ffmpeg_exe = app.ffmpeg.clone();
            let probe = Arc::new(Mutex::new(RateProbe::default()));
            let probe_cb = probe.clone();
            let on_stdout: LineCallback = Arc::new(move |line: &str| {
                if let Some(sec) = ffmpeg::parse_out_time(line) {
                    probe_cb.lock().unwrap().observe(sec, Instant::now());
                }
            });
            threads.push(std::thread::spawn(move || {
                run_process(
                    &ffmpeg_exe,
                    &args,
                    ProcessConfig {
                        timeout: Duration::from_secs(90),
                        on_stdout_line: Some(on_stdout),
                        ..Default::default()
                    },
                )
            }));
            probes.push(probe);
        }
        let ok = threads.into_iter().all(|h| {
            h.join()
                .ok()
                .and_then(Result::ok)
                .is_some_and(|o| o.success())
        });
        if ok {
            // 用 ffmpeg 进度时间戳的首末差值计算持续吞吐，剔除进程启动/初始化开销。
            let sustained: Vec<f64> = probes
                .iter()
                .filter_map(|p| p.lock().unwrap().sustained_x())
                .collect();
            let speed_x = if sustained.len() == n {
                sustained.iter().sum()
            } else {
                (n as f64 * sample_sec) / started.elapsed().as_secs_f64().max(0.001)
            };
            results.push((n, speed_x));
        }
    }
    match choose_best_parallel(&results) {
        Some(best) => json!({
            "ok": true,
            "parallel": best,
            "results": results.iter().map(|(n, speed_x)| json!({
                "parallel": n,
                "speed_x": (speed_x * 100.0).round() / 100.0,
                "fps": (plan.out_fps * speed_x * 10.0).round() / 10.0,
            })).collect::<Vec<_>>(),
        }),
        None => json!({"ok": false, "error": "测速样本未能完成转码，保持当前并发设置"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservation_prevents_collision_and_custom_wins_over_auto() {
        let dir = PathBuf::from("D:/nonexistent-reservation-test");
        let items = vec![
            (0, dir.clone(), "same".into(), None),
            (1, dir.clone(), "same".into(), None),
            (2, dir.clone(), "explicit".into(), Some("explicit".into())),
        ];
        let mut table = ReservationTable::allocate(items);
        assert_ne!(
            path_key(&table.entries[&0].target),
            path_key(&table.entries[&1].target)
        );
        assert!(table.rename(1, "explicit").is_err());
        let changes = table.rename(1, "same").unwrap();
        let paths: HashSet<_> = changes.iter().map(|(_, p)| path_key(p)).collect();
        assert_eq!(changes.len(), 2, "auto collision should also be reassigned");
        assert!(paths.len() >= 2);
    }

    #[test]
    fn choose_best_parallel_prefers_memory_efficient_ties() {
        let results = [(1, 50.0), (2, 98.0), (3, 99.0)];
        assert_eq!(choose_best_parallel(&results), Some(2));
        assert_eq!(choose_best_parallel(&[]), None);
    }

    fn mk_job(i: usize, state: &str, percent: f64, duration: f64) -> JobState {
        JobState {
            index: i,
            file_id: format!("f{i}"),
            name: format!("out{i}.mp4"),
            source_name: format!("in{i}.mp4"),
            percent,
            state: state.into(),
            stage: String::new(),
            encoder: None,
            fallback: false,
            color_fallback: false,
            error: None,
            output_path: None,
            custom_name: None,
            duration,
            eta_seconds: None,
            speed_x: None,
        }
    }

    fn mk_metrics(
        now: Instant,
        elapsed_sec: u64,
        entries: Vec<(usize, f64, Option<f64>, bool)>,
    ) -> ProgressMetrics {
        let mut jobs = HashMap::new();
        for (idx, out, rate, fresh) in entries {
            // 让首点到当前点的累计速率与给定 EMA 速率一致，避免合成数据内部矛盾。
            let start_out = rate
                .map(|r| (out - r * elapsed_sec as f64).max(0.0))
                .unwrap_or(0.0);
            jobs.insert(
                idx,
                JobProgress {
                    first: Some((now - Duration::from_secs(elapsed_sec), start_out)),
                    window: VecDeque::new(),
                    rate_ema: rate,
                    last_out: out,
                    last_wall: fresh.then_some(now),
                },
            );
        }
        ProgressMetrics {
            batch_id: 1,
            active: true,
            started_at: now - Duration::from_secs(elapsed_sec),
            jobs,
        }
    }

    #[test]
    fn eta_single_running_job_and_speed() {
        let now = Instant::now();
        let mut st = EngineState {
            running: true,
            phase: "running".into(),
            batch_id: 1,
            total: 1,
            parallel: 1,
            jobs: vec![mk_job(0, "running", 20.0, 100.0)],
            ..Default::default()
        };
        let m = mk_metrics(now, 10, vec![(0, 20.0, Some(2.0), true)]);
        apply_eta_to_state(&mut st, &m, now);
        assert_eq!(st.elapsed_sec, Some(10.0));
        assert!(
            (st.eta_seconds.unwrap() - 41.4).abs() < 0.05,
            "{:?}",
            st.eta_seconds
        );
        assert!((st.jobs[0].eta_seconds.unwrap() - 41.4).abs() < 0.05);
        assert_eq!(st.jobs[0].speed_x, Some(2.0));
        assert_eq!(st.speed_x, Some(2.0));
    }

    #[test]
    fn eta_parallel_running_jobs_takes_worker_max() {
        let now = Instant::now();
        let mut st = EngineState {
            running: true,
            phase: "running".into(),
            batch_id: 1,
            total: 2,
            parallel: 2,
            jobs: vec![
                mk_job(0, "running", 40.0, 100.0),
                mk_job(1, "running", 80.0, 100.0),
            ],
            ..Default::default()
        };
        let m = mk_metrics(
            now,
            10,
            vec![(0, 40.0, Some(1.0), true), (1, 80.0, Some(2.0), true)],
        );
        apply_eta_to_state(&mut st, &m, now);
        assert!(
            (st.eta_seconds.unwrap() - 61.4).abs() < 0.05,
            "{:?}",
            st.eta_seconds
        );
        assert!(st.jobs[0].eta_seconds.unwrap() > st.jobs[1].eta_seconds.unwrap());
        assert_eq!(st.speed_x, Some(12.0));
    }

    #[test]
    fn eta_simulates_queued_jobs_and_rejects_unknown() {
        let now = Instant::now();
        let mut st = EngineState {
            running: true,
            phase: "running".into(),
            batch_id: 1,
            total: 3,
            parallel: 2,
            jobs: vec![
                mk_job(0, "running", 40.0, 100.0),
                mk_job(1, "queued", 0.0, 50.0),
                mk_job(2, "queued", 0.0, 50.0),
            ],
            ..Default::default()
        };
        let m = mk_metrics(now, 10, vec![(0, 40.0, Some(2.0), true)]);
        apply_eta_to_state(&mut st, &m, now);
        assert!(
            (st.eta_seconds.unwrap() - 53.7).abs() < 0.15,
            "{:?}",
            st.eta_seconds
        );
        assert!(st.jobs[1].eta_seconds.is_some());
        assert!(st.jobs[2].eta_seconds.is_some());

        // 取消中 / 速率过期 / 仍在探测都应明确返回 None，而不是给错误数值。
        st.cancel = true;
        apply_eta_to_state(&mut st, &m, now);
        assert!(st.eta_seconds.is_none());
        st.cancel = false;
        let stale = mk_metrics(now, 10, vec![(0, 40.0, Some(2.0), false)]);
        apply_eta_to_state(&mut st, &stale, now);
        assert!(st.eta_seconds.is_none());
        st.phase = "probing".into();
        apply_eta_to_state(&mut st, &m, now);
        assert!(st.eta_seconds.is_none());
    }

    #[test]
    fn rate_probe_uses_sustained_progress_slope() {
        let t0 = Instant::now();
        let mut p = RateProbe::default();
        p.observe(0.0, t0);
        // 前 1 秒内的慢启动样本应被丢弃（0.4s 内容 / 0.5s 墙钟）。
        p.observe(0.4, t0 + Duration::from_millis(500));
        p.observe(1.0, t0 + Duration::from_secs(1));
        p.observe(3.0, t0 + Duration::from_secs(2));
        p.observe(5.0, t0 + Duration::from_secs(3));
        // 丢弃前 1 秒后：4 秒内容 / 2 秒墙钟 = 2.0× 持续速度。
        assert!((p.sustained_x().unwrap() - 2.0).abs() < 0.01);
        let mut single = RateProbe::default();
        single.observe(0.0, t0);
        assert!(single.sustained_x().is_none());
    }

    #[test]
    fn null_bench_args_strip_pairs_and_leave_single_output() {
        let full = vec![
            "ffmpeg".into(),
            "-i".into(),
            "in.mp4".into(),
            "-movflags".into(),
            "+faststart".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-nostats".into(),
            "-t".into(),
            "10.000".into(),
            "-c:v".into(),
            "h264_amf".into(),
            "out.mp4".into(),
        ];
        let args = null_bench_args(&full, 2.0);
        assert_eq!(args.iter().filter(|a| *a == "-t").count(), 1);
        assert!(!args.iter().any(|a| a == "-movflags"
            || a == "+faststart"
            || a == "-progress"
            || a == "pipe:1"
            || a == "out.mp4"
            || a == "10.000"));
        let expected_tail = vec![
            "-t".to_string(),
            "2.000".to_string(),
            "-f".to_string(),
            "null".to_string(),
            "-".to_string(),
        ];
        assert_eq!(&args[args.len() - 5..], expected_tail.as_slice());
    }
}
