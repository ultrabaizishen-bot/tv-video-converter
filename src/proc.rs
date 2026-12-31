//! 统一的子进程执行器：超时、取消、有界输出、行回调与 Windows Job Object 兜底回收。

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub type LineCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub struct JobGroup {
    #[cfg(windows)]
    handle: isize,
}

unsafe impl Send for JobGroup {}
unsafe impl Sync for JobGroup {}

impl JobGroup {
    pub fn new() -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::{
                CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            };
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &mut info as *mut _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 {
                    let err = std::io::Error::last_os_error();
                    windows_sys::Win32::Foundation::CloseHandle(handle);
                    return Err(err);
                }
                Ok(Self {
                    handle: handle as isize,
                })
            }
        }
        #[cfg(not(windows))]
        {
            Ok(Self {})
        }
    }

    /// 父进程可能已处于其他 Job（如 CI/沙箱）；分配失败时不阻断业务，由显式 kill 兜底。
    pub fn assign(&self, child: &Child) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            unsafe {
                windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(
                    self.handle as _,
                    child.as_raw_handle() as _,
                ) != 0
            }
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            true
        }
    }
}

impl Drop for JobGroup {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            if self.handle != 0 {
                windows_sys::Win32::Foundation::CloseHandle(self.handle as _);
                self.handle = 0;
            }
        }
    }
}

#[derive(Clone)]
pub struct ProcessConfig {
    pub timeout: Duration,
    pub activity_timeout: Option<Duration>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub stdout_limit: usize,
    pub stderr_limit: usize,
    pub keep_stdout: bool,
    pub job: Option<Arc<JobGroup>>,
    pub on_stdout_line: Option<LineCallback>,
    pub on_stderr_line: Option<LineCallback>,
}

impl Default for ProcessConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            activity_timeout: None,
            cancel: None,
            stdout_limit: 32 * 1024 * 1024,
            stderr_limit: 256 * 1024,
            keep_stdout: true,
            job: None,
            on_stdout_line: None,
            on_stderr_line: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct ProcessOutcome {
    pub code: i32,
    pub timed_out: bool,
    pub cancelled: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

impl ProcessOutcome {
    pub fn success(&self) -> bool {
        self.code == 0 && !self.timed_out && !self.cancelled
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

#[derive(Clone, Copy)]
enum KeepMode {
    Discard,
    Prefix,
    Tail,
}

fn push_bounded_tail(buf: &mut VecDeque<u8>, bytes: &[u8], limit: usize) -> bool {
    if limit == 0 {
        return !bytes.is_empty();
    }
    let mut truncated = false;
    for &b in bytes {
        if buf.len() == limit {
            buf.pop_front();
            truncated = true;
        }
        buf.push_back(b);
    }
    truncated
}

fn spawn_reader<R: Read + Send + 'static>(
    reader: R,
    limit: usize,
    keep: KeepMode,
    callback: Option<LineCallback>,
) -> JoinHandle<(Vec<u8>, bool)> {
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = Vec::with_capacity(1024);
        let mut prefix = Vec::new();
        let mut tail = VecDeque::new();
        let mut truncated = false;
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let text_bytes = if line.last() == Some(&b'\n') {
                        let mut end = n - 1;
                        if end > 0 && line[end - 1] == b'\r' {
                            end -= 1;
                        }
                        &line[..end]
                    } else {
                        &line[..n]
                    };
                    match keep {
                        KeepMode::Discard => {}
                        KeepMode::Prefix => {
                            if prefix.len() < limit {
                                let room = limit - prefix.len();
                                let take = room.min(n);
                                prefix.extend_from_slice(&line[..take]);
                                if take < n {
                                    truncated = true;
                                }
                            } else {
                                truncated = true;
                            }
                        }
                        KeepMode::Tail => {
                            truncated |= push_bounded_tail(&mut tail, &line[..n], limit);
                        }
                    }
                    if let Some(cb) = &callback {
                        cb(&String::from_utf8_lossy(text_bytes));
                    }
                }
            }
        }
        let out = match keep {
            KeepMode::Discard => Vec::new(),
            KeepMode::Prefix => prefix,
            KeepMode::Tail => tail.into_iter().collect(),
        };
        (out, truncated)
    })
}

pub fn run_process(
    exe: &std::path::Path,
    args: &[String],
    config: ProcessConfig,
) -> Result<ProcessOutcome, String> {
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("无法启动进程 {}：{e}", exe.display()))?;

    if let Some(job) = &config.job {
        job.assign(&child);
    }

    let stdout = child.stdout.take().ok_or("无法接管子进程 stdout")?;
    let stderr = child.stderr.take().ok_or("无法接管子进程 stderr")?;
    let last_activity = Arc::new(Mutex::new(Instant::now()));
    let wrap_hook = |user: Option<LineCallback>| -> LineCallback {
        let activity = last_activity.clone();
        Arc::new(move |line: &str| {
            if let Ok(mut t) = activity.lock() {
                *t = Instant::now();
            }
            if let Some(cb) = &user {
                cb(line);
            }
        })
    };
    let stdout_handle = spawn_reader(
        stdout,
        config.stdout_limit,
        if config.keep_stdout {
            KeepMode::Prefix
        } else {
            KeepMode::Discard
        },
        if config.activity_timeout.is_some() {
            Some(wrap_hook(config.on_stdout_line.clone()))
        } else {
            config.on_stdout_line.clone()
        },
    );
    let stderr_handle = spawn_reader(
        stderr,
        config.stderr_limit,
        KeepMode::Tail,
        if config.activity_timeout.is_some() {
            Some(wrap_hook(config.on_stderr_line.clone()))
        } else {
            config.on_stderr_line.clone()
        },
    );

    let started = Instant::now();
    let mut timed_out = false;
    let mut cancelled = false;
    let mut io_error: Option<String> = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(e) => {
                io_error = Some(e.to_string());
                let _ = child.kill();
                break child.wait().ok();
            }
        }
        if config
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::SeqCst))
        {
            cancelled = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        if started.elapsed() >= config.timeout {
            timed_out = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        if let Some(limit) = config.activity_timeout {
            let idle = last_activity
                .lock()
                .map(|t| t.elapsed())
                .unwrap_or_default();
            if idle >= limit {
                timed_out = true;
                let _ = child.kill();
                break child.wait().ok();
            }
        }
        thread::sleep(Duration::from_millis(30));
    };

    let code = status.and_then(|s| s.code()).unwrap_or(-1);
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.wait();
    }

    let (stdout_bytes, stdout_truncated) = stdout_handle.join().unwrap_or_default();
    let (stderr_bytes, stderr_truncated) = stderr_handle.join().unwrap_or_default();
    if let Some(err) = io_error {
        return Err(format!("查询子进程状态失败：{err}"));
    }
    let cancelled_now = cancelled
        || config
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::SeqCst));
    Ok(ProcessOutcome {
        code,
        timed_out,
        cancelled: cancelled_now && !timed_out,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
        stdout_truncated,
        stderr_truncated,
    })
}
