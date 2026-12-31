//! 内嵌 FFmpeg 运行时：互斥锁保护、安全流式解压、SHA-256 清单验证、原子安装与路径回退。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use crate::proc::{run_process, ProcessConfig};

static FFMPEG_ZIP: &[u8] = include_bytes!("../assets/ffmpeg.zip");
static INSTALL_COUNTER: AtomicU64 = AtomicU64::new(1);

pub const FFMPEG_ZIP_SHA256: &str =
    "456480c93c09a14de3c9a86667347eed992e5bb795bf40325f0b5555edf0e248";
pub const FFMPEG_VERSION: &str = "N-130976-g4bb3912254";
pub const FFMPEG_RELEASE_TAG: &str = "autobuild-2026-12-27-12-42";
pub const FFMPEG_BUILD_SCRIPT_COMMIT: &str = "a205323295fe2ab7b3b7c459c73cd5b025fdce48";
pub const FFMPEG_SOURCE_COMMIT: &str = "4bb39122545d627f11db62ff3fb503c1d27218aa";

const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub source: &'static str,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ManifestFile {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RuntimeManifest {
    app_version: String,
    zip_sha256: String,
    files: Vec<ManifestFile>,
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

fn sha256_reader<R: Read>(reader: &mut R, limit: u64) -> io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "解压条目超过大小上限",
            ));
        }
        hasher.update(&buf[..n]);
    }
    Ok((total, format!("{:x}", hasher.finalize())))
}

pub fn embedded_zip_bytes() -> &'static [u8] {
    FFMPEG_ZIP
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    sha256_reader(&mut f, MAX_TOTAL_BYTES)
        .map(|(_, h)| h)
        .map_err(|e| format!("计算 {} 哈希失败：{e}", path.display()))
}

fn digest_text(text: &str) -> String {
    hex_digest(text.as_bytes())
}

fn safe_base_name(p: &Path) -> Option<String> {
    let name = p.file_name()?.to_str()?;
    if name.is_empty()
        || name.len() > 120
        || name.starts_with('.')
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        None
    } else {
        Some(name.to_string())
    }
}

fn target_file_name(raw_name: &str, enclosed: &Path) -> Result<Option<String>, String> {
    if raw_name.contains('\\') || raw_name.starts_with('/') || raw_name.contains(':') {
        return Err(format!("压缩包包含非法路径：{raw_name}"));
    }
    let base = safe_base_name(enclosed).ok_or_else(|| format!("压缩包文件名不安全：{raw_name}"))?;
    let lower = base.to_ascii_lowercase();
    let parent = enclosed
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if parent.eq_ignore_ascii_case("bin") {
        if lower == "ffmpeg.exe" || lower == "ffprobe.exe" || lower.ends_with(".dll") {
            return Ok(Some(base));
        }
        return Ok(None);
    }
    // 压缩包顶层目录中的 LICENSE.txt（形如 ffmpeg-.../LICENSE.txt）。
    if lower == "license.txt" && enclosed.components().count() <= 2 {
        return Ok(Some("LICENSE.txt".into()));
    }
    Ok(None)
}

struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

struct InstallLock {
    #[cfg(windows)]
    handle: isize,
}

impl InstallLock {
    fn acquire(key: &str) -> Result<Self, String> {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
            let name = format!(
                "Local\\TVVideoPro.Runtime.Install.{}",
                &digest_text(key)[..24]
            );
            let wide: Vec<u16> = std::ffi::OsStr::new(&name)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                let handle = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
                if handle.is_null() {
                    return Err(format!(
                        "无法创建运行时安装锁：{}",
                        io::Error::last_os_error()
                    ));
                }
                let rc = WaitForSingleObject(handle, 60_000);
                // WAIT_OBJECT_0 = 0，WAIT_ABANDONED = 0x80（前持有者退出，仍可安全取得锁）。
                if rc != 0 && rc != 0x80 {
                    windows_sys::Win32::Foundation::CloseHandle(handle);
                    return Err(format!("等待其他实例完成运行时安装超时（状态码 {rc:#x}）"));
                }
                Ok(Self {
                    handle: handle as isize,
                })
            }
        }
        #[cfg(not(windows))]
        {
            let _ = key;
            Ok(Self {})
        }
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            if self.handle != 0 {
                windows_sys::Win32::System::Threading::ReleaseMutex(self.handle as _);
                windows_sys::Win32::Foundation::CloseHandle(self.handle as _);
                self.handle = 0;
            }
        }
    }
}

fn extract_archive<R: Read + Seek>(
    reader: R,
    staging: &Path,
    version: &str,
    zip_sha256: &str,
) -> Result<RuntimeManifest, String> {
    fs::create_dir_all(staging).map_err(|e| format!("创建暂存目录失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|e| format!("FFmpeg 压缩包损坏或无法解析：{e}"))?;
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    let mut declared_total = 0u64;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包第 {i} 项失败：{e}"))?;
        if entry.is_dir() {
            continue;
        }
        let enclosed = entry
            .enclosed_name()
            .ok_or_else(|| "压缩包包含越界路径条目".to_string())?;
        let raw_name = entry
            .name()
            .map_err(|e| format!("压缩包条目文件名编码无效：{e}"))?
            .into_owned();
        let Some(target_name) = target_file_name(&raw_name, &enclosed)? else {
            continue;
        };
        if !seen.insert(target_name.to_ascii_lowercase()) {
            return Err(format!("压缩包内目标文件名重复：{target_name}"));
        }
        let declared = entry.size();
        declared_total = declared_total.saturating_add(declared);
        if declared > MAX_ENTRY_BYTES || declared_total > MAX_TOTAL_BYTES {
            return Err("压缩包解压体积超过安全上限".into());
        }
        let dest = staging.join(&target_name);
        let mut out =
            File::create(&dest).map_err(|e| format!("创建 {} 失败：{e}", dest.display()))?;
        let mut hasher = Sha256::new();
        let mut written = 0u64;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = entry
                .read(&mut buf)
                .map_err(|e| format!("读取压缩条目 {target_name} 失败：{e}"))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > MAX_ENTRY_BYTES {
                return Err(format!("{target_name} 解压大小超过上限"));
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("写入 {target_name} 失败：{e}"))?;
            hasher.update(&buf[..n]);
        }
        let hash = format!("{:x}", hasher.finalize());
        out.flush()
            .map_err(|e| format!("写入 {target_name} 失败：{e}"))?;
        if written != declared {
            return Err(format!(
                "{target_name} 解压大小与声明不符（{written} != {declared}）"
            ));
        }
        files.push(ManifestFile {
            name: target_name,
            size: written,
            sha256: hash,
        });
    }

    files.sort_by(|a, b| a.name.cmp(&b.name));
    for required in ["ffmpeg.exe", "ffprobe.exe", "LICENSE.txt"] {
        if !files.iter().any(|f| f.name == required) {
            return Err(format!("内嵌压缩包缺少必需文件 {required}"));
        }
    }
    if !files
        .iter()
        .any(|f| f.name.to_ascii_lowercase().ends_with(".dll"))
    {
        return Err("内嵌压缩包缺少运行所需 DLL".into());
    }
    Ok(RuntimeManifest {
        app_version: version.to_string(),
        zip_sha256: zip_sha256.to_string(),
        files,
    })
}

fn verify_install_dir(dir: &Path, version: &str, zip_sha256: &str) -> bool {
    let manifest_path = dir.join(".manifest.json");
    let Ok(text) = fs::read_to_string(manifest_path) else {
        return false;
    };
    let Ok(m) = serde_json::from_str::<RuntimeManifest>(&text) else {
        return false;
    };
    if m.app_version != version || m.zip_sha256 != zip_sha256 || m.files.is_empty() {
        return false;
    }
    for f in &m.files {
        let p = dir.join(&f.name);
        if !p.is_file() {
            return false;
        }
        if fs::metadata(&p).map(|md| md.len()).unwrap_or(0) != f.size {
            return false;
        }
        if sha256_file(&p).ok().as_deref() != Some(f.sha256.as_str()) {
            return false;
        }
    }
    true
}

fn tools_from(dir: &Path, source: &'static str) -> Tools {
    Tools {
        ffmpeg: dir.join("ffmpeg.exe"),
        ffprobe: dir.join("ffprobe.exe"),
        source,
    }
}

fn cleanup_old_runtimes(root: &Path, current: &Path, max_age: Duration) {
    let now = SystemTime::now();
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == current || !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('v') || !name[1..].chars().all(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > max_age);
        if old {
            // 正在运行的旧实例会锁定 exe/DLL，删除失败直接忽略，不影响当前安装。
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// 把 zip 安装到指定 runtime 根目录。供正式运行与隔离测试共同调用。
pub fn install_from_zip<R: Read + Seek>(
    reader: R,
    zip_sha256: &str,
    runtime_root: &Path,
    version: &str,
    verify_executable: bool,
) -> Result<Tools, String> {
    fs::create_dir_all(runtime_root)
        .map_err(|e| format!("创建运行时目录 {} 失败：{e}", runtime_root.display()))?;
    let _lock = InstallLock::acquire(&runtime_root.to_string_lossy().to_lowercase())?;
    let target = runtime_root.join(format!("v{version}"));
    if verify_install_dir(&target, version, zip_sha256) {
        return Ok(tools_from(&target, "embedded"));
    }

    let seq = INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staging = runtime_root.join(format!(".staging-v{version}-{}-{seq}", std::process::id()));
    let mut guard = StagingGuard {
        path: staging.clone(),
        armed: true,
    };
    let mut manifest = extract_archive(reader, &staging, version, zip_sha256)?;
    if manifest.zip_sha256 != zip_sha256 {
        return Err("压缩包 SHA-256 与预期不符".into());
    }
    if verify_executable {
        let cfg = ProcessConfig {
            timeout: Duration::from_secs(15),
            ..Default::default()
        };
        let out = run_process(&staging.join("ffmpeg.exe"), &["-version".into()], cfg)
            .map_err(|e| format!("解压后的 ffmpeg 无法运行：{e}"))?;
        if !out.success() {
            return Err(format!("解压后的 ffmpeg 自检失败（退出码 {}）", out.code));
        }
    }
    manifest.app_version = version.to_string();
    let manifest_json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(staging.join(".manifest.json"), manifest_json)
        .map_err(|e| format!("写入运行时校验清单失败：{e}"))?;
    fs::write(staging.join(".ready"), b"ok").map_err(|e| format!("写入运行时完成标记失败：{e}"))?;

    if target.exists() {
        let quarantine = runtime_root.join(format!(
            ".quarantine-v{version}-{}-{seq}",
            std::process::id()
        ));
        fs::rename(&target, &quarantine)
            .map_err(|e| format!("旧运行时正在被占用或无法隔离，未执行覆盖：{e}"))?;
    }
    if let Err(e) = fs::rename(&staging, &target) {
        return Err(format!("原子启用新运行时失败：{e}"));
    }
    guard.armed = false;
    cleanup_old_runtimes(runtime_root, &target, Duration::from_secs(30 * 24 * 3600));
    Ok(tools_from(&target, "embedded"))
}

fn extract_embedded() -> Result<Tools, String> {
    if FFMPEG_ZIP.is_empty() {
        return Err("程序未内嵌 ffmpeg.zip".into());
    }
    let root = dirs::data_local_dir()
        .ok_or("无法确定 %LOCALAPPDATA% 路径")?
        .join("TVVideoPro")
        .join("runtime");
    install_from_zip(
        Cursor::new(FFMPEG_ZIP),
        FFMPEG_ZIP_SHA256,
        &root,
        crate::APP_VERSION,
        true,
    )
}

pub fn verify_tools(tools: &Tools) -> Result<(), String> {
    if !tools.ffmpeg.is_file() || !tools.ffprobe.is_file() {
        return Err("ffmpeg.exe 与 ffprobe.exe 必须成对存在于同一目录".into());
    }
    let cfg = ProcessConfig {
        timeout: Duration::from_secs(10),
        ..Default::default()
    };
    let probe = run_process(&tools.ffprobe, &["-version".into()], cfg.clone())
        .map_err(|e| format!("ffprobe 无法运行：{e}"))?;
    if !probe.success() {
        return Err(format!("ffprobe -version 失败（退出码 {}）", probe.code));
    }
    let encoders = run_process(
        &tools.ffmpeg,
        &["-hide_banner".into(), "-encoders".into()],
        ProcessConfig {
            timeout: Duration::from_secs(15),
            ..cfg
        },
    )
    .map_err(|e| format!("ffmpeg -encoders 执行失败：{e}"))?;
    if !encoders.success() {
        return Err(format!("ffmpeg -encoders 失败（退出码 {}）", encoders.code));
    }
    let text = encoders.stdout_text();
    if !text.contains("libx264") || !text.contains("aac") {
        return Err("所选 ffmpeg 缺少必需编码器（需要 libx264 与原生 aac）".into());
    }
    Ok(())
}

fn external_override_dir() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--external-ffmpeg-dir") {
        if let Some(dir) = args.get(pos + 1) {
            return Some(PathBuf::from(dir));
        }
    }
    std::env::var_os("TVVIDEOPRO_EXTERNAL_FFMPEG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn from_explicit_dir(dir: &Path) -> Result<Tools, String> {
    let tools = tools_from(dir, "external");
    verify_tools(&tools)?;
    Ok(tools)
}

fn from_path_paired() -> Result<Tools, String> {
    let paths = std::env::var_os("PATH").ok_or("PATH 环境变量为空")?;
    for dir in std::env::split_paths(&paths) {
        let t = tools_from(&dir, "path");
        if t.ffmpeg.is_file() && t.ffprobe.is_file() && verify_tools(&t).is_ok() {
            return Ok(t);
        }
    }
    Err("PATH 中没有同一目录下成对可用且含 libx264/aac 的 ffmpeg 与 ffprobe".into())
}

pub fn resolve() -> Result<Tools, String> {
    let mut errors = Vec::new();
    if let Some(dir) = external_override_dir() {
        return from_explicit_dir(&dir)
            .map_err(|e| format!("显式指定的外置 ffmpeg 目录 {} 不可用：{e}", dir.display()));
    }
    match extract_embedded().and_then(|t| {
        verify_tools(&t)?;
        Ok(t)
    }) {
        Ok(t) => return Ok(t),
        Err(e) => errors.push(format!("内嵌运行时不可用：{e}")),
    }
    match from_path_paired() {
        Ok(t) => Ok(t),
        Err(e) => {
            errors.push(e);
            Err(errors.join("；"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("tvp-runtime-{tag}-{}-{nanos}", std::process::id()))
    }

    fn sample_zip() -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in [
            ("pkg/bin/ffmpeg.exe", &b"fake-ffmpeg-bytes"[..]),
            ("pkg/bin/ffprobe.exe", &b"fake-ffprobe-bytes"[..]),
            ("pkg/bin/avcodec.dll", &b"fake-dll-bytes"[..]),
            ("pkg/LICENSE.txt", &b"GPL license text"[..]),
            ("pkg/doc/readme.html", &b"ignore docs"[..]),
        ] {
            w.start_file(name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn atomic_install_rejects_traversal_and_recovers_corruption() {
        let root = temp_root("atomic");
        fs::create_dir_all(&root).unwrap();
        let zip_bytes = sample_zip();
        let hash = hex_digest(&zip_bytes);

        // 带反斜杠和 .. 的 DLL 路径必须被拒绝且不能逃逸。
        let mut bad = zip::ZipWriter::new(Cursor::new(Vec::new()));
        bad.start_file("pkg/bin/..\\evil.dll", SimpleFileOptions::default())
            .unwrap();
        bad.write_all(b"evil").unwrap();
        let bad_bytes = bad.finish().unwrap().into_inner();
        let bad_hash = hex_digest(&bad_bytes);
        assert!(
            install_from_zip(Cursor::new(bad_bytes), &bad_hash, &root, "t-bad", false).is_err()
        );
        assert!(!root.parent().unwrap().join("evil.dll").exists());

        let t =
            install_from_zip(Cursor::new(zip_bytes.clone()), &hash, &root, "t1", false).unwrap();
        assert!(t.ffmpeg.is_file());
        assert!(t.ffmpeg.parent().unwrap().join("LICENSE.txt").is_file());
        let original = fs::read(&t.ffmpeg).unwrap();

        // 已存在有效清单安装时可直接复用有效目标，不被坏输入包影响。
        let truncated = zip_bytes[..zip_bytes.len() / 2].to_vec();
        assert!(
            install_from_zip(Cursor::new(truncated.clone()), &hash, &root, "t1", false).is_ok()
        );
        assert_eq!(fs::read(&t.ffmpeg).unwrap(), original);
        // 对尚不存在的新版本目标，损坏包必须真实解压失败且不留下正式目标目录。
        assert!(
            install_from_zip(Cursor::new(truncated), &hash, &root, "t1-broken", false).is_err()
        );
        assert!(!root.join("vt1-broken").exists());

        // 手动破坏已安装文件后，下一次安装通过哈希发现并恢复。
        fs::write(&t.ffmpeg, b"corrupted").unwrap();
        install_from_zip(Cursor::new(zip_bytes), &hash, &root, "t1", false).unwrap();
        assert_eq!(fs::read(&t.ffmpeg).unwrap(), original);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_install_is_serialized_and_consistent() {
        let root = temp_root("concurrent");
        let bytes = sample_zip();
        let hash = hex_digest(&bytes);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let root = root.clone();
                let bytes = bytes.clone();
                let hash = hash.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    install_from_zip(Cursor::new(bytes), &hash, &root, "t2", false)
                })
            })
            .collect();
        for h in handles {
            assert!(h.join().unwrap().is_ok());
        }
        assert!(verify_install_dir(&root.join("vt2"), "t2", &hash));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn real_embedded_zip_installs_with_license_and_reuses_manifest() {
        let root = temp_root("embedded");
        let t1 = install_from_zip(
            Cursor::new(FFMPEG_ZIP),
            FFMPEG_ZIP_SHA256,
            &root,
            "embedded-test",
            true,
        )
        .expect("官方内嵌 zip 应可安装");
        verify_tools(&t1).expect("内嵌 ffmpeg/ffprobe 应可用且含 libx264/aac");
        assert!(t1.ffmpeg.parent().unwrap().join("LICENSE.txt").is_file());
        let before = fs::metadata(&t1.ffmpeg).unwrap().modified().unwrap();
        let t2 = install_from_zip(
            Cursor::new(FFMPEG_ZIP),
            FFMPEG_ZIP_SHA256,
            &root,
            "embedded-test",
            true,
        )
        .expect("第二次调用应复用有效运行时");
        assert_eq!(
            before,
            fs::metadata(&t2.ffmpeg).unwrap().modified().unwrap()
        );
        let _ = fs::remove_dir_all(&root);
    }
}
