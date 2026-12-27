const state = {
  files: [],
  resolution: "1080",
  bitrate: "auto",
  customMbps: 5,
  fps: "src",
  accel: "cpu",
  parallel: 2,
  outdir: "",
  running: false,
  logs: [],
  timer: null,
  envAccel: null,
};

const $ = (id) => document.getElementById(id);

const AUTO_KBPS = { "2160": 15000, "1440": 9000, "1080": 6000, "900": 4500, "720": 3000,
  "540": 1800, "480": 1200, "360": 700, src: 6000 };

function encoderShort(name) {
  if (!name) return "";
  if (name.indexOf("amf") >= 0) return "AMF";
  if (name.indexOf("nvenc") >= 0) return "NVENC";
  if (name.indexOf("qsv") >= 0) return "QSV";
  if (name.indexOf("libx264") >= 0) return "CPU";
  return name;
}

function fmtSize(bytes) {
  if (!bytes) return "0 MB";
  const mb = bytes / 1048576;
  return mb >= 1024 ? (mb / 1024).toFixed(2) + " GB" : Math.round(mb) + " MB";
}

function fmtDuration(sec) {
  if (!sec) return "—";
  const m = Math.floor(sec / 60);
  const s = Math.round(sec % 60);
  return m > 0 ? `${m} 分 ${String(s).padStart(2, "0")} 秒` : `${s} 秒`;
}

function setBanner(text) {
  const banner = $("banner");
  if (!text) {
    banner.hidden = true;
    return;
  }
  $("bannerText").textContent = text;
  banner.hidden = false;
}

function jobBadge(item) {
  if (!state.running) return "";
  const job = (state.jobs || [])[state.files.indexOf(item)];
  if (!job) return "";
  if (job.state === "queued") return "排队";
  if (job.state === "done") return "完成";
  if (job.state === "failed") return "失败";
  if (job.state === "stopped") return "已停止";
  return Math.round(job.percent) + "%";
}

/* ---------- 文件列表 ---------- */
function renderFiles() {
  const list = $("fileList");
  const empty = $("emptyState");
  list.innerHTML = "";

  if (state.files.length === 0) {
    empty.hidden = false;
    $("fileSummary").textContent = "未添加";
    updateEstimate();
    return;
  }

  empty.hidden = true;
  $("fileSummary").textContent = `${state.files.length} 个文件`;

  state.files.forEach((item, index) => {
    const li = document.createElement("li");
    li.className = "fileitem";

    const meta = [
      `${item.width}×${item.height}`,
      `${item.fps ? Math.round(item.fps) : "?"} fps`,
      item.vcodec.toUpperCase(),
      fmtSize(item.size),
    ].join(" · ");

    const hdrTag = item.hdr ? '<span class="tag tag--warn">HDR</span>' : "";
    const audioTag = item.has_audio ? "" : '<span class="tag tag--warn">无音轨</span>';
    const badge = jobBadge(item);
    const job = (state.jobs || [])[index];
    const enc = job && job.encoder ? encoderShort(job.encoder) : "";

    li.innerHTML = `
      <span class="fileitem__index">${index + 1}</span>
      <div class="fileitem__body">
        <div class="fileitem__name" title="${item.path}">${item.name}${hdrTag}${audioTag}</div>
        <div class="fileitem__meta">${meta}</div>
      </div>
      <span class="fileitem__enc${job && job.fallback ? " fileitem__enc--warn" : ""}" data-enc="${index}">${job && job.fallback ? "CPU 回退" : enc}</span>
      <span class="fileitem__pct" data-pct="${index}">${badge}</span>
      <button class="icon-btn" type="button" aria-label="移除 ${item.name}" data-remove="${index}">
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none">
          <path d="M7 7l10 10M17 7L7 17" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>
        </svg>
      </button>`;
    list.appendChild(li);
  });

  list.querySelectorAll("[data-remove]").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (state.running) return;
      state.files.splice(Number(btn.dataset.remove), 1);
      renderFiles();
    });
  });

  updateEstimate();
}

function refreshBadges() {
  document.querySelectorAll("[data-pct]").forEach((el) => {
    const idx = Number(el.dataset.pct);
    const job = (state.jobs || [])[idx];
    if (!job) return;
    if (job.state === "queued") el.textContent = "排队";
    else if (job.state === "done") el.textContent = "完成";
    else if (job.state === "failed") el.textContent = "失败";
    else if (job.state === "stopped") el.textContent = "已停止";
    else el.textContent = Math.round(job.percent) + "%";
  });
  document.querySelectorAll("[data-enc]").forEach((el) => {
    const idx = Number(el.dataset.enc);
    const job = (state.jobs || [])[idx];
    if (!job) return;
    if (job.fallback) {
      el.textContent = "CPU 回退";
      el.classList.add("fileitem__enc--warn");
    } else if (job.encoder) {
      el.textContent = encoderShort(job.encoder);
    }
  });
}

/* ---------- 预计体积 ---------- */
function currentKbps() {
  if (state.bitrate === "auto") return AUTO_KBPS[state.resolution] || 6000;
  if (state.bitrate === "custom") return Math.max(300, Number(state.customMbps) * 1000);
  return Number(state.bitrate);
}

function updateEstimate() {
  const btn = $("btnStart");
  const estSize = $("estSize");
  const estHint = $("estHint");

  if (state.files.length === 0) {
    estSize.textContent = "—";
    estHint.textContent = "等待选择文件";
    btn.disabled = true;
    return;
  }

  const totalSec = state.files.reduce((sum, f) => sum + (f.duration || 0), 0);
  const bytes = ((currentKbps() + 160) * 1000 * totalSec) / 8;
  estSize.textContent = "约 " + fmtSize(bytes);
  const accelNote = state.accel === "gpu" ? " · GPU（体积±30%）" : "";
  estHint.textContent = `${state.files.length} 个文件 · 合计 ${fmtDuration(totalSec)} · ${currentKbps()} kbps · 并发 ${state.parallel}${accelNote}`;
  btn.disabled = state.running;
}

/* ---------- 分段选择 ---------- */
document.querySelectorAll(".segmented").forEach((group) => {
  group.addEventListener("click", (event) => {
    const btn = event.target.closest("button[role=radio]");
    if (!btn || state.running || btn.disabled) return;
    group.querySelectorAll("button").forEach((b) => b.setAttribute("aria-checked", "false"));
    btn.setAttribute("aria-checked", "true");

    const key = group.dataset.group;
    const value = btn.dataset.value;
    if (key === "resolution") state.resolution = value;
    if (key === "bitrate") {
      state.bitrate = value;
      $("customBitrate").hidden = value !== "custom";
    }
    if (key === "fps") state.fps = value;
    if (key === "accel") state.accel = value;
    if (key === "parallel") state.parallel = Number(value);
    localStorage.setItem("accel", state.accel);
    localStorage.setItem("parallel", String(state.parallel));
    updateEstimate();
  });
});

$("customMbps").addEventListener("input", (event) => {
  const value = Number(event.target.value);
  if (value > 0) {
    state.customMbps = value;
    updateEstimate();
  }
});

/* ---------- 文件相关 ---------- */
async function addFiles() {
  try {
    const paths = await window.pywebview.api.pick_files();
    if (!paths || paths.length === 0) return;
    const result = await window.pywebview.api.analyze(paths);
    mergeFiles(result.items || []);
    if (result.errors && result.errors.length) setBanner(result.errors.join("；"));
    else setBanner("");
  } catch (err) {
    setBanner("添加文件失败：" + err);
  }
}

async function addFolder() {
  try {
    const dir = await window.pywebview.api.pick_folder();
    if (!dir) return;
    const result = await window.pywebview.api.analyze([dir]);
    mergeFiles(result.items || []);
    if (result.errors && result.errors.length) setBanner(result.errors.join("；"));
    else setBanner("");
  } catch (err) {
    setBanner("添加文件夹失败：" + err);
  }
}

function mergeFiles(items) {
  const known = new Set(state.files.map((f) => f.path));
  items.forEach((item) => {
    if (!known.has(item.path)) state.files.push(item);
  });
  renderFiles();
}

$("btnAddFiles").addEventListener("click", addFiles);
$("btnAddFolder").addEventListener("click", addFolder);

/* ---------- 输出目录 ---------- */
$("btnPickOut").addEventListener("click", async () => {
  const dir = await window.pywebview.api.pick_folder();
  if (dir) {
    state.outdir = dir;
    $("outdir").value = dir;
    localStorage.setItem("outdir", dir);
  }
});

$("btnOpenOut").addEventListener("click", () => {
  const dir = $("outdir").value || (state.files[0] ? state.files[0].path.replace(/[\\/][^\\/]+$/, "") : "");
  if (!dir) {
    setBanner("还没有可打开的输出目录");
    return;
  }
  window.pywebview.api.open_folder(dir);
});

$("outdir").addEventListener("input", (event) => {
  state.outdir = event.target.value.trim();
});

/* ---------- 开始 / 停止 ---------- */
$("btnStart").addEventListener("click", async () => {
  if (state.running || state.files.length === 0) return;

  setBanner("");
  state.logs = [];
  state.jobs = [];
  state.fallbackWarned = false;
  $("logText").textContent = "";
  $("statusText").className = "status";
  $("statusText").textContent = "准备中…";

  const payload = {
    files: state.files.map((f) => f.path),
    resolution: state.resolution,
    bitrate: state.bitrate,
    customMbps: state.customMbps,
    fps: state.fps,
    accel: state.accel,
    parallel: state.parallel,
    outdir: $("outdir").value.trim(),
  };

  const res = await window.pywebview.api.start(payload);
  if (!res.ok) {
    setBanner(res.error || "启动失败");
    $("statusText").textContent = res.error || "启动失败";
    $("statusText").className = "status status--error";
    return;
  }
  setRunning(true);
  renderFiles();
  poll();
});

$("btnCancel").addEventListener("click", () => {
  window.pywebview.api.cancel();
  $("statusText").textContent = "正在停止…";
});

function setRunning(running) {
  state.running = running;
  $("btnStart").disabled = running || state.files.length === 0;
  $("btnCancel").hidden = !running;
  $("btnAddFiles").disabled = running;
  $("btnAddFolder").disabled = running;
  $("btnPickOut").disabled = running;
  document.querySelectorAll(".segmented").forEach((g) => {
    const btn = g.querySelector("button[role=radio]");
    if (running) g.setAttribute("aria-disabled", "true");
    else g.removeAttribute("aria-disabled");
    if (btn) btn.setAttribute("aria-disabled", running ? "true" : "false");
  });
}

/* ---------- 进度轮询 ---------- */
function poll() {
  if (state.timer) clearInterval(state.timer);
  state.timer = setInterval(tick, 400);
}

async function tick() {
  const st = await window.pywebview.api.get_state();

  const pct = Math.max(0, Math.min(100, st.percent || 0));
  $("progressBar").style.width = pct + "%";
  $("progressPct").textContent = st.running ? pct.toFixed(0) + "%" : (st.total ? "完成" : "待开始");

  if (Array.isArray(st.jobs)) {
    state.jobs = st.jobs;
    refreshBadges();
    if (!state.fallbackWarned && st.jobs.some((j) => j.fallback)) {
      state.fallbackWarned = true;
      setBanner("GPU 编码失败，已回退 CPU（详见运行日志）");
    }
  }

  if (st.running) {
    $("statusText").textContent = `${st.status} · 已完成 ${st.index}/${st.total} · ${pct.toFixed(0)}%`;
  } else if (st.status) {
    const failed = (st.logs || []).filter((l) => l.startsWith("失败")).length;
    $("statusText").textContent = st.status + (failed ? ` · ${failed} 个失败` : "");
    $("statusText").className = "status " + (st.status === "全部完成" && !failed ? "status--done" : (failed ? "status--error" : ""));
  }

  if (Array.isArray(st.logs) && st.logs.length !== state.logs.length) {
    state.logs = st.logs;
    $("logText").textContent = st.logs.join("\n");
    $("logText").scrollTop = $("logText").scrollHeight;
  }

  if (!st.running && state.running) {
    clearInterval(state.timer);
    state.timer = null;
    setRunning(false);
    $("progressBar").style.width = "100%";
    renderFiles();
  }
}

/* ---------- 启动 ---------- */
window.addEventListener("pywebviewready", async () => {
  const savedOut = localStorage.getItem("outdir");
  if (savedOut) {
    state.outdir = savedOut;
    $("outdir").value = savedOut;
  }
  const savedAccel = localStorage.getItem("accel");
  const savedParallel = localStorage.getItem("parallel");
  if (savedAccel === "gpu") state.accel = "gpu";
  if (savedParallel) state.parallel = Number(savedParallel) || 2;

  const accelBtn = document.querySelector('#accelGroup [data-value="' + state.accel + '"]');
  if (accelBtn) {
    document.querySelectorAll("#accelGroup button").forEach((b) => b.setAttribute("aria-checked", "false"));
    accelBtn.setAttribute("aria-checked", "true");
  }
  const parallelBtn = document.querySelector('[data-group="parallel"] [data-value="' + state.parallel + '"]');
  if (parallelBtn) {
    document.querySelectorAll('[data-group="parallel"] button').forEach((b) => b.setAttribute("aria-checked", "false"));
    parallelBtn.setAttribute("aria-checked", "true");
  }

  renderFiles();

  try {
    const env = await window.pywebview.api.env();
    state.envAccel = env.accel || null;
    if (!env.ok) {
      setBanner("未找到 ffmpeg / ffprobe：请把它们放到本程序同目录，或加入系统 PATH 后重启。");
    } else if (env.accel) {
      if (env.accel.gpu) {
        $("accelHint").textContent = `检测到 ${env.accel.label}，GPU 模式可加速；码率控制不如 CPU 精确（体积可能偏差 ±30%）。`;
      } else {
        $("accelHint").textContent = "未检测到可用的硬件编码器，GPU 挡位不可用。";
        $("btnAccelGpu").disabled = true;
        $("btnAccelGpu").setAttribute("aria-disabled", "true");
        $("btnAccelGpu").setAttribute("aria-checked", "false");
        state.accel = "cpu";
        const cpuBtn = document.querySelector('#accelGroup [data-value="cpu"]');
        if (cpuBtn) cpuBtn.setAttribute("aria-checked", "true");
        updateEstimate();
      }
    }
  } catch (err) {
    setBanner("初始化失败：" + err);
  }
});
