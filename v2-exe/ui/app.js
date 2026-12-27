const state = {
  files: [],
  resolution: "1080",
  bitrate: "auto",
  customMbps: 5,
  fps: "src",
  outdir: "",
  running: false,
  logs: [],
  timer: null,
};

const $ = (id) => document.getElementById(id);

const AUTO_KBPS = { "1080": 6000, "720": 3000, "480": 1200, src: 6000 };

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

    li.innerHTML = `
      <span class="fileitem__index">${index + 1}</span>
      <div class="fileitem__body">
        <div class="fileitem__name" title="${item.path}">${item.name}${hdrTag}${audioTag}</div>
        <div class="fileitem__meta">${meta}</div>
      </div>
      <button class="icon-btn" type="button" aria-label="移除 ${item.name}" data-remove="${index}">
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none">
          <path d="M6 6l12 12M18 6L6 18" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>
        </svg>
      </button>`;
    list.appendChild(li);
  });

  list.querySelectorAll("[data-remove]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.files.splice(Number(btn.dataset.remove), 1);
      renderFiles();
    });
  });

  updateEstimate();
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
  estHint.textContent = `${state.files.length} 个文件 · 合计 ${fmtDuration(totalSec)} · ${currentKbps()} kbps`;
  btn.disabled = state.running;
}

/* ---------- 分段选择 ---------- */
document.querySelectorAll(".segmented").forEach((group) => {
  group.addEventListener("click", (event) => {
    const btn = event.target.closest("button[role=radio]");
    if (!btn || state.running) return;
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
  $("logText").textContent = "";
  $("statusText").className = "status";
  $("statusText").textContent = "准备中…";

  const payload = {
    files: state.files.map((f) => f.path),
    resolution: state.resolution,
    bitrate: state.bitrate,
    customMbps: state.customMbps,
    fps: state.fps,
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

  if (st.running) {
    $("statusText").textContent = `${st.status}（${st.index + 1}/${st.total}） ${pct.toFixed(0)}%`;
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
  }
}

/* ---------- 启动 ---------- */
window.addEventListener("pywebviewready", async () => {
  const saved = localStorage.getItem("outdir");
  if (saved) {
    state.outdir = saved;
    $("outdir").value = saved;
  }
  renderFiles();

  try {
    const env = await window.pywebview.api.env();
    if (!env.ok) {
      setBanner("未找到 ffmpeg / ffprobe：请把它们放到本程序同目录，或加入系统 PATH 后重启。");
    }
  } catch (err) {
    setBanner("初始化失败：" + err);
  }
});
