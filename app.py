"""视频转码器 · 单文件桌面应用后端（pywebview + ffmpeg）"""

import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time

APP_TITLE = "视频转码器"

VIDEO_EXT = {".mp4", ".mkv", ".avi", ".mov", ".ts", ".m2ts", ".m4v",
             ".wmv", ".flv", ".rmvb", ".webm", ".mpg", ".mpeg", ".mts"}

RES_CHOICES = {
    "1080": {"height": 1080, "tag": "1080p"},
    "720": {"height": 720, "tag": "720p"},
    "480": {"height": 480, "tag": "480p"},
    "src": {"height": 0, "tag": "原分辨率"},
}


def base_dir():
    return getattr(sys, "_MEIPASS", os.path.dirname(os.path.abspath(__file__)))


def ui_path(name):
    return os.path.join(base_dir(), "ui", name)


def find_tool(name):
    exe = name + ".exe"
    exe_dir = os.path.dirname(sys.executable)
    meipass = getattr(sys, "_MEIPASS", None)
    candidates = [os.path.join(exe_dir, exe), os.path.join(os.path.dirname(os.path.abspath(__file__)), exe)]
    if meipass:
        candidates.append(os.path.join(meipass, exe))
    for c in candidates:
        if os.path.isfile(c):
            return c
    found = shutil.which(exe)
    if found:
        return found
    local = os.environ.get("LOCALAPPDATA", "")
    pkg = os.path.join(local, "Microsoft", "WinGet", "Packages")
    if os.path.isdir(pkg):
        for root, _dirs, files in os.walk(pkg):
            if exe.lower() in [f.lower() for f in files]:
                return os.path.join(root, exe)
    for d in (r"C:\ffmpeg", r"C:\ffmpeg\bin"):
        c = os.path.join(d, exe)
        if os.path.isfile(c):
            return c
    return None


def run_capture(cmd, timeout=30):
    try:
        p = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           creationflags=0x08000000, timeout=timeout)
        return p.returncode, p.stdout.decode("utf-8", "replace"), p.stderr.decode("utf-8", "replace")
    except Exception as exc:  # noqa: BLE001
        return -1, "", str(exc)


def ffprobe_info(ffprobe, path):
    code, out, _err = run_capture([
        ffprobe, "-v", "error", "-print_format", "json",
        "-show_streams", "-show_format", path,
    ])
    if code != 0 or not out.strip():
        raise RuntimeError("无法读取媒体信息：" + os.path.basename(path))
    data = json.loads(out)
    streams = data.get("streams", [])
    video = next((s for s in streams if s.get("codec_type") == "video"), None)
    if video is None:
        raise RuntimeError("文件里没有视频流：" + os.path.basename(path))
    audio = next((s for s in streams if s.get("codec_type") == "audio"), None)
    fmt = data.get("format", {})

    fps = 0.0
    rate = video.get("avg_frame_rate") or "0/1"
    m = re.match(r"^(\d+)/(\d+)$", rate)
    if m and int(m.group(2)) > 0:
        fps = round(int(m.group(1)) / int(m.group(2)), 3)

    transfer = (video.get("color_transfer") or "").lower()
    primaries = (video.get("color_primaries") or "").lower()
    is_hdr = transfer in ("smpte2084", "arib-std-b67") or primaries == "bt2020"

    return {
        "path": path,
        "name": os.path.basename(path),
        "size": float(fmt.get("size") or 0),
        "duration": float(fmt.get("duration") or 0),
        "width": int(video.get("width") or 0),
        "height": int(video.get("height") or 0),
        "fps": fps,
        "vcodec": video.get("codec_name") or "",
        "pix_fmt": video.get("pix_fmt") or "",
        "hdr": is_hdr,
        "acodec": (audio or {}).get("codec_name") or "",
        "channels": int((audio or {}).get("channels") or 0),
        "has_audio": audio is not None,
    }


def sanitize(text, limit=60):
    text = re.sub(r'[\\/:*?"<>|]+', "_", text).strip()
    return text[:limit] if text else "video"


class Engine:
    def __init__(self):
        self.ffmpeg = find_tool("ffmpeg")
        self.ffprobe = find_tool("ffprobe")
        self.lock = threading.Lock()
        self.proc = None
        self.thread = None
        self.state = {
            "running": False,
            "cancel": False,
            "index": 0,
            "total": 0,
            "percent": 0.0,
            "status": "",
            "logs": [],
            "outputs": [],
        }

    # ---------- 基础 ----------
    def env(self):
        version = ""
        if self.ffmpeg:
            code, out, _err = run_capture([self.ffmpeg, "-version"], timeout=15)
            if code == 0 and out:
                version = out.splitlines()[0]
        return {
            "ffmpeg": self.ffmpeg or "",
            "ffprobe": self.ffprobe or "",
            "version": version,
            "ok": bool(self.ffmpeg and self.ffprobe),
        }

    def log(self, message):
        with self.lock:
            self.state["logs"].append(message)
            if len(self.state["logs"]) > 500:
                self.state["logs"] = self.state["logs"][-500:]

    # ---------- 分析 ----------
    def analyze(self, paths):
        items, errors = [], []
        for p in paths:
            try:
                if os.path.isdir(p):
                    for name in sorted(os.listdir(p)):
                        full = os.path.join(p, name)
                        if os.path.isfile(full) and os.path.splitext(name)[1].lower() in VIDEO_EXT:
                            items.append(ffprobe_info(self.ffprobe, full))
                elif os.path.isfile(p) and os.path.splitext(p)[1].lower() in VIDEO_EXT:
                    items.append(ffprobe_info(self.ffprobe, p))
            except Exception as exc:  # noqa: BLE001
                errors.append(f"{os.path.basename(p)}：{exc}")
        return {"items": items, "errors": errors}

    # ---------- 参数 ----------
    def build_command(self, info, opts, output_path):
        height = RES_CHOICES[opts["resolution"]]["height"]
        filters = []

        if info["hdr"] and opts["resolution"] != "src":
            filters.append(
                "libplacebo=tonemapping=bt.2390:colorspace=bt709:"
                "color_primaries=bt709:color_trc=bt709:range=tv"
            )

        if height and info["height"] > height:
            filters.append(f"scale=-2:{height}:flags=lanczos")
        elif height == 0 and info["width"] > 1920:
            filters.append("scale=1920:-2:flags=lanczos")

        filters.append("format=yuv420p")

        out_h = height or min(info["height"], 1080)
        fps_choice = opts["fps"]
        out_fps = info["fps"] if fps_choice == "src" else float(fps_choice)
        level = "4.2" if (out_h >= 1080 and out_fps > 31) else "4.0"

        codec = ["-c:v", "libx264", "-preset", "medium", "-profile:v", "high", "-level", level,
                 "-pix_fmt", "yuv420p"]

        bitrate = opts["bitrate"]
        if bitrate == "auto":
            crf = 21 if out_h >= 1080 else 23
            codec += ["-crf", str(crf)]
        else:
            if bitrate == "custom":
                kbps = int(float(opts.get("customMbps") or 5) * 1000)
            else:
                kbps = int(bitrate)
            kbps = max(300, kbps)
            codec += ["-b:v", f"{kbps}k", "-maxrate", f"{int(kbps * 1.2)}k", "-bufsize", f"{kbps * 2}k"]

        cmd = [self.ffmpeg, "-hide_banner", "-nostdin", "-y", "-loglevel", "error",
               "-i", info["path"],
               "-map", "0:v:0", "-map", "0:a:0?",
               "-vf", ",".join(filters)]
        cmd += codec
        if fps_choice != "src":
            cmd += ["-r", str(fps_choice)]
        cmd += ["-c:a", "aac", "-b:a", "160k", "-ac", "2", "-ar", "48000",
                "-movflags", "+faststart",
                "-progress", "pipe:1", "-nostats", output_path]
        return cmd

    def target_path(self, info, opts):
        out_dir = opts.get("outdir") or os.path.dirname(info["path"])
        tag = RES_CHOICES[opts["resolution"]]["tag"]
        stamp = ""
        if opts["bitrate"] != "auto":
            rate_tag = opts["bitrate"]
            if rate_tag == "custom":
                rate_tag = str(opts.get("customMbps") or 5)
            stamp = f"_{rate_tag}k"
        fps_tag = "" if opts["fps"] == "src" else f"_{opts['fps']}fps"
        stem = sanitize(os.path.splitext(info["name"])[0])
        name = f"{stem}_{tag}{stamp}{fps_tag}.mp4"
        candidate = os.path.join(out_dir, name)
        n = 1
        while os.path.exists(candidate):
            candidate = os.path.join(out_dir, f"{stem}_{tag}{stamp}{fps_tag}_{n}.mp4")
            n += 1
        return candidate

    # ---------- 执行 ----------
    def start(self, payload):
        if self.state["running"]:
            return {"ok": False, "error": "已有任务在运行"}
        if not (self.ffmpeg and self.ffprobe):
            return {"ok": False, "error": "未找到 ffmpeg / ffprobe"}

        files = payload.get("files") or []
        if not files:
            return {"ok": False, "error": "请先添加文件"}

        opts = {
            "resolution": payload.get("resolution") or "1080",
            "bitrate": str(payload.get("bitrate") or "auto"),
            "customMbps": payload.get("customMbps") or 5,
            "fps": str(payload.get("fps") or "src"),
            "outdir": payload.get("outdir") or "",
        }
        if opts["resolution"] not in RES_CHOICES:
            opts["resolution"] = "1080"
        if opts["outdir"]:
            os.makedirs(opts["outdir"], exist_ok=True)

        infos = []
        for path in files:
            try:
                infos.append(ffprobe_info(self.ffprobe, path))
            except Exception as exc:  # noqa: BLE001
                self.log(f"跳过 {os.path.basename(path)}：{exc}")

        if not infos:
            return {"ok": False, "error": "没有可转换的文件"}

        with self.lock:
            self.state.update({
                "running": True, "cancel": False, "index": 0, "percent": 0.0,
                "status": "准备中…", "logs": [], "outputs": [],
                "total": len(infos),
            })

        self.thread = threading.Thread(target=self._worker, args=(infos, opts), daemon=True)
        self.thread.start()
        return {"ok": True, "total": len(infos)}

    def _worker(self, infos, opts):
        try:
            for idx, info in enumerate(infos):
                if self.state["cancel"]:
                    self.log("已停止")
                    break
                with self.lock:
                    self.state["index"] = idx
                    self.state["percent"] = 0.0
                    self.state["status"] = f"正在转换 {info['name']}"

                target = self.target_path(info, opts)
                try:
                    cmd = self.build_command(info, opts, target)
                except Exception as exc:  # noqa: BLE001
                    self.log(f"失败：{info['name']} · 参数构建出错 {exc}")
                    continue
                self.log(f"开始：{info['name']} → {os.path.basename(target)}")

                if not self._run_ffmpeg(cmd, info["duration"]):
                    if self.state["cancel"]:
                        break
                    self.log(f"失败：{info['name']}")
                    continue

                try:
                    out_info = ffprobe_info(self.ffprobe, target)
                    self.log(
                        "完成：{}  {}×{}  {}  {:.1f}fps  {:.1f}MB".format(
                            os.path.basename(target), out_info["width"], out_info["height"],
                            out_info["vcodec"], out_info["fps"], out_info["size"] / 1048576)
                    )
                    with self.lock:
                        self.state["outputs"].append(out_info)
                except Exception as exc:  # noqa: BLE001
                    self.log(f"输出校验失败：{exc}")
        finally:
            with self.lock:
                self.state["running"] = False
                self.state["percent"] = 100.0 if not self.state["cancel"] else self.state["percent"]
                self.state["status"] = "已停止" if self.state["cancel"] else "全部完成"
            self.proc = None

    def _run_ffmpeg(self, cmd, duration):
        try:
            proc = subprocess.Popen(
                cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                creationflags=0x08000000, bufsize=1, universal_newlines=True,
                encoding="utf-8", errors="replace",
            )
        except Exception as exc:  # noqa: BLE001
            self.log(f"无法启动 ffmpeg：{exc}")
            return False

        self.proc = proc
        last = 0.0
        for line in proc.stdout:
            if line.startswith("out_time=") and duration > 0:
                stamp = line.strip().split("=", 1)[1]
                m = re.match(r"^(\d+):(\d+):(\d+(?:\.\d+)?)$", stamp)
                if m:
                    sec = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))
                    pct = min(99.0, round(sec / duration * 100, 1))
                    if pct > last:
                        last = pct
                        with self.lock:
                            self.state["percent"] = pct
        err = proc.stderr.read()
        proc.wait()
        code = proc.returncode
        self.proc = None
        if code != 0 and not self.state["cancel"]:
            tail = [ln for ln in (err or "").strip().splitlines() if ln.strip()]
            if tail:
                self.log("错误：" + tail[-1][:300])
        return code == 0

    def cancel(self):
        with self.lock:
            self.state["cancel"] = True
        proc = self.proc
        if proc and proc.poll() is None:
            try:
                proc.terminate()
            except Exception:  # noqa: BLE001
                pass
        return {"ok": True}

    def get_state(self):
        with self.lock:
            return json.loads(json.dumps(self.state))


ENGINE = Engine()


class Api:
    """暴露给页面 JS 的接口。注意：不能在此类上保存窗口对象等非基础类型属性，
    否则 pywebview 在构建 JS 桥时会尝试序列化它们而报错。"""

    def _window(self):
        import webview
        windows = getattr(webview, "windows", None) or []
        return windows[0] if windows else None

    def env(self):
        return ENGINE.env()

    def pick_files(self):
        import webview
        win = self._window()
        if win is None:
            return []
        result = win.create_file_dialog(
            webview.OPEN_DIALOG, allow_multiple=True,
            file_types=("视频文件 (*.mp4;*.mkv;*.avi;*.mov;*.ts;*.m2ts;*.wmv;*.flv;*.rmvb;*.webm)",
                        "所有文件 (*.*)")
        )
        return list(result) if result else []

    def pick_folder(self):
        import webview
        win = self._window()
        if win is None:
            return ""
        result = win.create_file_dialog(webview.FOLDER_DIALOG)
        if not result:
            return ""
        return result[0] if isinstance(result, (list, tuple)) else result

    def analyze(self, paths):
        return ENGINE.analyze(paths)

    def start(self, payload):
        return ENGINE.start(payload)

    def cancel(self):
        return ENGINE.cancel()

    def get_state(self):
        return ENGINE.get_state()

    def open_folder(self, path):
        if path and os.path.isdir(path):
            os.startfile(path)  # noqa: S606
            return True
        return False


def main():
    import webview
    api = Api()
    webview.create_window(
        APP_TITLE,
        url=ui_path("index.html"),
        js_api=api,
        width=820,
        height=900,
        min_size=(720, 700),
        background_color="#ffffff",
        text_select=False,
    )
    webview.start(debug=False)


if __name__ == "__main__":
    if "--selftest" in sys.argv:
        report = {
            "env": ENGINE.env(),
            "ui": {name: os.path.isfile(ui_path(name)) for name in ("index.html", "styles.css", "app.js")},
        }
        try:
            import webview  # noqa: F401
            report["webview"] = True
        except Exception as exc:  # noqa: BLE001
            report["webview"] = str(exc)
        out_path = os.path.join(os.environ.get("TEMP", "."), "tvvideopro_selftest.json")
        if "--out" in sys.argv:
            out_path = sys.argv[sys.argv.index("--out") + 1]
        with open(out_path, "w", encoding="utf-8") as fh:
            json.dump(report, fh, ensure_ascii=False, indent=2)
        print(json.dumps(report, ensure_ascii=False))
        sys.exit(0)
    main()
