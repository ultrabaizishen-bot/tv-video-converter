(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const api = () => window.pywebview.api;
  const E = () => window.TVEstimator;

  // NavigateToString 产生的 about:blank 页面在 Chromium 中默认禁止 localStorage（抛 SecurityError）。
  // 持久化设置必须走安全包装：存储不可用时只是不记忆偏好，绝不能中断初始化或转码。
  function storeGet(key) {
    try {
      return window.localStorage ? window.localStorage.getItem(key) : null;
    } catch (_) {
      return null;
    }
  }

  function storeSet(key, value) {
    try {
      if (window.localStorage) window.localStorage.setItem(key, String(value));
    } catch (_) {
      // 忽略存储受限或配额异常
    }
  }

  const state = {
    files: [],
    resolution: "1080",
    bitrate: "auto",
    customMbpsRaw: "5",
    fps: "src",
    accel: "cpu",
    speedMode: "balanced",
    parallel: "auto",
    targetMode: false,
    targetSizeRaw: "3800",
    outdir: "",
    running: false,
    starting: false,
    cancelling: false,
    benchmarking: false,
    presetsReady: false,
    envAccel: null,
    accelPending: true,
    jobsById: new Map(),
    lastBatchId: 0,
    lastRevision: -1,
    logBatchId: -1,
    logEndAbs: 0,
    logLines: [],
    lastEstimate: null,
    customError: "",
    targetError: "",
    previewTimer: null,
    previewSeq: 0,
    renameTimers: new Map(),
    pollGeneration: 0,
    localBatchActive: false,
    sawFallback: false,
    sawColorFallback: false,
    envAttempts: 0,
    fileSeq: 1,
    licenseLoaded: false,
  };

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function stripMp4(name) {
    const s = String(name || "");
    return s.toLowerCase().endsWith(".mp4") ? s.slice(0, -4) : s;
  }

  function encoderShort(name) {
    if (!name) return "";
    if (name.indexOf("amf") >= 0) return "AMF";
    if (name.indexOf("nvenc") >= 0) return "NVENC";
    if (name.indexOf("qsv") >= 0) return "QSV";
    if (name.indexOf("libx264") >= 0) return "CPU";
    return name;
  }

  function fmtDuration(sec) {
    if (!Number.isFinite(sec) || sec <= 0) return "时长未知";
    const total = Math.round(sec);
    const m = Math.floor(total / 60);
    const s = total % 60;
    return m > 0 ? `${m} 分 ${String(s).padStart(2, "0")} 秒` : `${s} 秒`;
  }

  function formatRemaining(sec) {
    const n = Number(sec);
    if (!Number.isFinite(n) || n < 0) return "";
    if (n < 1) return "不到 1 秒";
    const total = Math.ceil(n);
    if (total < 60) return `${total} 秒`;
    const m = Math.floor(total / 60);
    const s = total % 60;
    if (m < 60) return s ? `${m} 分 ${s} 秒` : `${m} 分钟`;
    const h = Math.floor(m / 60);
    const rm = m % 60;
    return rm ? `${h} 小时 ${rm} 分` : `${h} 小时`;
  }

  function sanitizeAutoStem(text) {
    let s = String(text || "").replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_").trim().replace(/\.+$/, "");
    if (!s) s = "video";
    s = Array.from(s).slice(0, 60).join("");
    return s.trim() || "video";
  }

  function setBanner(text, kind) {
    const banner = $("banner");
    if (!text) {
      banner.hidden = true;
      bannerTextSafe("");
      return;
    }
    banner.className = "banner" + (kind === "warn" ? " banner--warn" : kind === "info" ? " banner--info" : "");
    bannerTextSafe(text);
    banner.hidden = false;
  }

  function bannerTextSafe(text) {
    $("bannerText").textContent = text;
  }

  function customMbpsValue() {
    const n = Number(state.customMbpsRaw);
    return Number.isFinite(n) ? n : 0;
  }

  function estimateOptions() {
    return {
      resolution: state.resolution,
      bitrate: state.bitrate,
      customMbps: customMbpsValue(),
      fps: state.fps,
      accel: state.accel,
      targetSizeMB: state.targetMode ? Number(state.targetSizeRaw) : null,
    };
  }

  function buildPayload() {
    return {
      items: state.files.map((f) => Object.assign({}, f, {
        customName: f.customDirty ? f.editStem : null,
      })),
      resolution: state.resolution,
      bitrate: state.bitrate,
      customMbps: customMbpsValue(),
      fps: state.fps,
      accel: state.accel,
      speedMode: state.speedMode,
      parallel: state.parallel === "auto" ? "auto" : Number(state.parallel),
      outdir: state.outdir.trim(),
      targetSizeMB: state.targetMode ? Number(state.targetSizeRaw) : null,
    };
  }

  function estAudioKbpsOf(f) {
    if (!f || !f.has_audio) return 0;
    if (f.acodec === "aac" && Number(f.channels) === 2 && Number(f.audio_sample_rate) === 48000 && Number(f.audio_bitrate) > 0) {
      return Number(f.audio_bitrate) / 1000;
    }
    return 160;
  }

  function estimateItemOf(f) {
    return {
      duration: f.duration,
      width: f.width,
      height: f.height,
      rotation: f.rotation || 0,
      fps: f.fps,
      video_bitrate: f.video_bitrate || 0,
      has_audio: !!f.has_audio,
      audio_kbps: estAudioKbpsOf(f),
    };
  }

  function sourceDirOf(path) {
    const m = String(path).match(/^(.*)[\\/][^\\/]+$/);
    return m ? m[1] : "";
  }

  function autoStemFromEstimate(item, fe) {
    const rawBase = String(item.sourceName || item.name || "video").replace(/\.[^.]+$/, "");
    let stem = `${sanitizeAutoStem(rawBase)}_${fe.height}p`;
    if ((state.targetMode || state.bitrate !== "auto") && fe.video_kbps > 0) {
      stem += `_${fe.video_kbps}k`;
    }
    if (state.fps !== "src") stem += `_${state.fps}fps`;
    return stem;
  }

  function validateAllNames() {
    let firstErr = "";
    const groups = new Map();
    for (const item of state.files) {
      const r = E().validateStemClient(item.editStem);
      item.nameError = r.ok ? "" : r.error;
      if (!r.ok && !firstErr) firstErr = r.error;
      item.editStemClean = r.ok ? r.stem : item.editStem;
      if (item.customDirty && r.ok) {
        const dir = (state.outdir.trim() || sourceDirOf(item.path)).replace(/\//g, "\\").replace(/[\\/]+$/, "").toLowerCase();
        const key = `${dir}\\${r.stem.toLowerCase()}`;
        if (!groups.has(key)) groups.set(key, []);
        groups.get(key).push(item);
      }
    }
    for (const list of groups.values()) {
      if (list.length > 1) {
        for (const item of list) item.nameError = "与另一个自定义输出名重复（相同目录）";
      }
    }
    return firstErr;
  }

  function startBlocker() {
    if (!state.presetsReady) return "界面参数尚未初始化完成";
    if (state.running || state.starting) return "任务正在运行";
    if (!state.files.length) return "请先添加文件";
    if (state.customError) return state.customError;
    if (state.targetError) return state.targetError;
    const nameErr = validateAllNames();
    if (nameErr) return nameErr;
    if (state.files.some((f) => f.nameError)) return "请修正文件列表中的文件名错误";
    return "";
  }

  function refreshAutoStems(summary) {
    if (!summary) return;
    state.files.forEach((item, i) => {
      if (!item.customDirty && summary.files[i]) {
        item.editStem = autoStemFromEstimate(item, summary.files[i]);
        const input = document.querySelector(`.js-name-input[data-file-id="${cssEscape(item.id)}"]`);
        if (input && document.activeElement !== input) input.value = item.editStem;
      }
    });
  }

  function cssEscape(value) {
    if (window.CSS && typeof window.CSS.escape === "function") return window.CSS.escape(String(value));
    return String(value).replace(/["\\]/g, "\\$&");
  }

  function updateEstimate() {
    const estSize = $("estSize");
    const estRange = $("estRange");
    const estHint = $("estHint");
    refreshParamInputErrors();
    refreshCompatHint();

    if (!state.files.length) {
      state.lastEstimate = null;
      estSize.textContent = "—";
      estRange.textContent = "等待选择文件";
      estHint.textContent = "预计大小会随上方所有选择实时变化";
      refreshControlStates();
      return;
    }

    let summary = null;
    try {
      summary = E().estimateFiles(state.files.map(estimateItemOf), estimateOptions());
      state.customError = "";
      state.targetError = "";
      state.lastEstimate = summary;
      refreshAutoStems(summary);
    } catch (err) {
      state.lastEstimate = null;
      estSize.textContent = "参数无效";
      estRange.textContent = String(err && err.message ? err.message : err);
      estHint.textContent = "请修正上方标红的数值参数后再开始";
    }

    validateAllNames();
    if (summary) {
      const totalSec = state.files.reduce((s, f) => s + (Number(f.duration) || 0), 0);
      estSize.textContent = `预计约 ${E().formatSize(summary.estimated_bytes)}`;
      const anyInfeasible = summary.files.some((f) => !f.feasible);
      estRange.textContent = summary.mode === "crf"
        ? `参考区间 ${E().formatSize(summary.low_bytes)} – ${E().formatSize(summary.high_bytes)}`
        : summary.mode === "target"
          ? (anyInfeasible ? "部分文件目标过小（低于最低码率）" : `目标参考区间 ${E().formatSize(summary.low_bytes)} – ${E().formatSize(summary.high_bytes)}`)
          : `参考区间 ${E().formatSize(summary.low_bytes)} – ${E().formatSize(summary.high_bytes)}`;
      estRange.classList.toggle("estimate-warn", anyInfeasible || summary.files.some((f) => f.high_bytes > E().FAT32_SAFE_BYTES));
      const parallelText = state.parallel === "auto" ? "自动" : state.parallel;
      const fpsNote = summary.mode === "fixed" ? " · 固定码率下改分辨率或改帧率主要影响画质" : "";
      const unknownDurNote = state.files.some((f) => !(Number(f.duration) > 0)) ? " · 含时长未知文件（未计入体积）" : "";
      estHint.textContent = `${state.files.length} 个文件 · 合计 ${fmtDuration(totalSec)} · 并发 ${parallelText}${fpsNote}${unknownDurNote}`;
      refreshCompatHint();
    }

    refreshPerFileEstimates();
    refreshNameValidationUi();
    refreshControlStates();
  }

  function refreshCompatHint() {
    const node = $("compatHint");
    if (!node) return;
    const notes = [];
    if (state.resolution === "2160" || state.resolution === "1440") {
      notes.push("当前分辨率高于 1080p，老电视很可能拒播");
    }
    if (state.resolution === "1080") {
      const explicitFps = state.fps === "src" ? 0 : Number(state.fps);
      const highSrcFps = state.fps === "src" && state.files.some((f) => Number(f.fps) > 31);
      if (explicitFps > 30 || highSrcFps) notes.push("1080p 高于 30fps 将使用 Level 4.2，部分老电视只支持 Level 4.0");
    }
    if (!state.targetMode && state.bitrate !== "auto" && state.bitrate !== "custom" && Number(state.bitrate) > 20000) {
      notes.push("码率超过 20 Mbps，部分老电视缓冲码率受限");
    }
    node.textContent = notes.join("；");
    node.hidden = notes.length === 0;

    const speedNode = $("speedModeHint");
    if (speedNode) {
      const base = "均衡：Lanczos 缩放 + x264 medium；极速：bicubic 缩放 + x264 faster（速度优先，画质略降）。";
      const highFpsSrc = state.files.some((f) => Number(f.fps) > 31);
      const tip = highFpsSrc && state.fps === "src"
        ? " 源为高帧率片源：改选 30/25/24fps（或 720p）可进一步显著提速并提升老电视兼容性。"
        : "";
      speedNode.textContent = base + tip;
    }
  }

  function refreshParamInputErrors() {
    if (state.bitrate === "custom" && !state.targetMode) {
      const raw = String(state.customMbpsRaw).trim();
      const v = Number(raw);
      state.customError = (!raw || !Number.isFinite(v) || v < 0.3 || v > 40) ? "自定义码率须在 0.3–40 Mbps 之间" : "";
    } else {
      state.customError = "";
    }
    $("customMbps").classList.toggle("input-invalid", !!state.customError);
    $("customMbps").setAttribute("aria-invalid", state.customError ? "true" : "false");

    if (state.targetMode) {
      const raw = String(state.targetSizeRaw).trim();
      const v = Number(raw);
      state.targetError = (!raw || !Number.isFinite(v) || v < 10 || v > 100000) ? "目标大小须在 10–100000 MB 之间" : "";
    } else {
      state.targetError = "";
    }
    $("targetSizeMB").classList.toggle("input-invalid", !!state.targetError);
  }

  function refreshPerFileEstimates() {
    const summary = state.lastEstimate;
    state.files.forEach((item, i) => {
      const node = document.querySelector(`[data-estimate="${cssEscape(item.id)}"]`);
      if (!node) return;
      if (!summary || !summary.files[i]) {
        node.textContent = "预计大小：—";
        node.classList.remove("size-warn");
        return;
      }
      const fe = summary.files[i];
      node.textContent = `预计 ${E().formatSize(fe.estimated_bytes)} · 输出 ${fe.width}×${fe.height}`;
      node.classList.toggle("size-warn", !fe.feasible);
    });
  }

  function refreshNameValidationUi() {
    for (const item of state.files) {
      const input = document.querySelector(`.js-name-input[data-file-id="${cssEscape(item.id)}"]`);
      if (input) {
        input.classList.toggle("input-invalid", !!item.nameError);
        input.setAttribute("aria-invalid", item.nameError ? "true" : "false");
      }
      const tag = document.querySelector(`[data-custom-tag="${cssEscape(item.id)}"]`);
      if (tag) tag.hidden = !item.customDirty;
    }
  }

  function renderFiles() {
    const list = $("fileList");
    list.replaceChildren();
    const empty = $("emptyState");
    empty.hidden = state.files.length > 0;
    $("fileSummary").textContent = state.files.length ? `${state.files.length} 个文件` : "未添加";

    state.files.forEach((item, index) => {
      const li = el("li", "fileitem");
      li.dataset.rowId = item.id;

      li.appendChild(el("span", "fileitem__index", String(index + 1)));

      const body = el("div", "fileitem__body");
      const nameRow = el("div", "fileitem__name-row");
      const input = el("input", "fileitem__name-input js-name-input");
      input.type = "text";
      input.value = item.editStem;
      input.dataset.fileId = item.id;
      input.spellcheck = false;
      input.setAttribute("aria-label", `第 ${index + 1} 个文件的输出文件名`);
      input.title = "修改输出文件名（不含 .mp4）";
      nameRow.appendChild(input);
      nameRow.appendChild(el("span", "fileitem__ext", ".mp4"));
      if (item.hdr) nameRow.appendChild(el("span", "tag tag--warn", "HDR"));
      if (!item.has_audio) nameRow.appendChild(el("span", "tag tag--warn", "无音轨"));
      const customTag = el("span", "tag", "自定义");
      customTag.dataset.customTag = item.id;
      customTag.hidden = !item.customDirty;
      nameRow.appendChild(customTag);
      body.appendChild(nameRow);

      const dispW = (item.rotation || 0) % 180 !== 0 ? item.height : item.width;
      const dispH = (item.rotation || 0) % 180 !== 0 ? item.width : item.height;
      const metaText = [
        `源：${item.sourceName || item.name}`,
        `${dispW}×${dispH}`,
        `${item.fps ? Number(item.fps).toFixed(item.fps % 1 ? 2 : 0) : "?"} fps`,
        String(item.vcodec || "").toUpperCase(),
      ].join(" · ");
      const meta = el("div", "fileitem__meta", metaText);
      meta.title = item.path;
      body.appendChild(meta);

      const subRow = el("div", "fileitem__subrow");
      const outSpan = el("span", "fileitem__out");
      outSpan.dataset.outPreview = item.id;
      const estSpan = el("span", "fileitem__estimate");
      estSpan.dataset.estimate = item.id;
      subRow.appendChild(outSpan);
      subRow.appendChild(estSpan);
      body.appendChild(subRow);

      const errDiv = el("div", "fileitem__error");
      errDiv.dataset.rowError = item.id;
      errDiv.hidden = true;
      body.appendChild(errDiv);
      li.appendChild(body);

      li.appendChild(el("span", "fileitem__enc", "")).dataset.enc = item.id;
      li.appendChild(el("span", "fileitem__state", "待开始")).dataset.state = item.id;
      li.appendChild(el("span", "fileitem__eta", "")).dataset.eta = item.id;
      li.appendChild(el("span", "fileitem__pct progress-num", "0.0%")).dataset.pct = item.id;

      const removeBtn = el("button", "icon-btn", "×");
      removeBtn.type = "button";
      removeBtn.dataset.remove = item.id;
      removeBtn.title = `移除源文件 ${item.sourceName || item.name}`;
      removeBtn.setAttribute("aria-label", `移除 ${item.sourceName || item.name}`);
      li.appendChild(removeBtn);

      list.appendChild(li);
    });
    refreshDynamicRows();
    refreshRowOutputs();
    refreshNameValidationUi();
    refreshPerFileEstimates();
    refreshControlStates();
  }

  function jobStateLabel(stateName) {
    switch (stateName) {
      case "probing": return "检查中";
      case "queued": return "排队";
      case "running": return "运行中";
      case "done": return "完成";
      case "failed": return "失败";
      case "stopped": return "已停止";
      default: return "待开始";
    }
  }

  function refreshDynamicRows() {
    for (const item of state.files) {
      const job = state.jobsById.get(item.id);
      const pctNode = document.querySelector(`[data-pct="${cssEscape(item.id)}"]`);
      const stNode = document.querySelector(`[data-state="${cssEscape(item.id)}"]`);
      const etaNode = document.querySelector(`[data-eta="${cssEscape(item.id)}"]`);
      const encNode = document.querySelector(`[data-enc="${cssEscape(item.id)}"]`);
      const input = document.querySelector(`.js-name-input[data-file-id="${cssEscape(item.id)}"]`);

      if (pctNode) pctNode.textContent = E().formatProgress(job ? job.percent : 0) + "%";
      if (etaNode) {
        const etaSec = job && job.state === "running" ? Number(job.eta_seconds) : NaN;
        etaNode.textContent = Number.isFinite(etaSec) && job.eta_seconds !== null
          ? `剩 ${formatRemaining(etaSec)}`
          : "";
      }
      if (stNode) {
        stNode.textContent = job ? jobStateLabel(job.state) : (state.running ? "准备中" : "待开始");
        stNode.className = "fileitem__state file-state--" + (job ? job.state : "idle");
        stNode.title = job && job.stage ? job.stage : "";
      }
      if (encNode) {
        let text = job && job.encoder ? encoderShort(job.encoder) : "";
        if (job && job.fallback && job.state !== "failed") text = "CPU 回退";
        else if (!text && job && job.state === "running") text = "…";
        encNode.textContent = text;
        encNode.classList.toggle("fileitem__enc--warn", !!(job && job.fallback && job.state !== "failed"));
      }
      if (input) {
        const editable = !state.starting && (!state.running || (job && (job.state === "probing" || job.state === "queued")));
        input.disabled = !editable;
        input.title = editable ? "可直接修改输出文件名（不含 .mp4）；运行中仅排队任务可改" : "该任务已开始或已结束，文件名已锁定";
      }
      const errNode = document.querySelector(`[data-row-error="${cssEscape(item.id)}"]`);
      if (errNode) {
        const msg = item.nameError || item.notice || (job && job.state === "failed" ? job.error || "转换失败" : "") || "";
        errNode.textContent = msg;
        errNode.hidden = !msg;
      }
    }
    refreshNameValidationUi();
    refreshControlStates();
  }

  function refreshRowOutputs() {
    for (const item of state.files) {
      const node = document.querySelector(`[data-out-preview="${cssEscape(item.id)}"]`);
      if (!node) continue;
      const job = state.jobsById.get(item.id);
      let name;
      let path;
      if (job && job.name && job.output_path && job.state !== "probing") {
        name = job.name;
        path = job.output_path;
      } else {
        name = item.serverPreviewName || `${item.editStem}.mp4`;
        path = item.serverPreviewPath || name;
      }
      node.textContent = `输出：${name}`;
      node.title = path || name;
    }
  }

  /* ---------- 分段按钮与参数联动 ---------- */
  function renderPresetButtons(presets) {
    const makeGroup = (containerId, entries, groupKey, chipFor) => {
      const box = $(containerId);
      box.replaceChildren();
      for (const e of entries) {
        const b = el("button");
        b.type = "button";
        b.setAttribute("role", "radio");
        b.dataset.value = String(e.key);
        b.setAttribute("aria-checked", "false");
        b.appendChild(document.createTextNode(e.label));
        const chipText = chipFor ? chipFor(String(e.key)) : "";
        if (chipText) b.appendChild(el("span", "chip-tag", chipText));
        box.appendChild(b);
      }
    };
    makeGroup("resGroup", presets.resolutions, "resolution", (k) => (k === "1080" ? "推荐" : ""));
    makeGroup("bitrateGroup", presets.bitrates, "bitrate", (k) => (k === "auto" ? "画质" : k === "5000" ? "常用" : ""));
    makeGroup("fpsGroup", presets.fps, "fps", (k) => (k === "src" ? "推荐" : ""));
    const pEntries = (presets.parallelOptions || ["auto", "1", "2", "3", "4"]).map((v) => ({ key: String(v), label: v === "auto" ? "自动" : String(v) }));
    makeGroup("parallelGroup", pEntries, "parallel", (k) => (k === "auto" ? "推荐" : ""));
    syncPresetSelectionUi();
  }

  function syncPresetSelectionUi() {
    const values = { resolution: state.resolution, bitrate: state.bitrate, fps: state.fps, parallel: String(state.parallel), accel: state.accel, speedMode: state.speedMode };
    document.querySelectorAll(".segmented[data-group]").forEach((group) => {
      const g = group.dataset.group;
      group.setAttribute("aria-disabled", state.running || state.starting ? "true" : "false");
      group.querySelectorAll("button[role=radio]").forEach((btn) => {
        btn.setAttribute("aria-checked", btn.dataset.value === String(values[g]) ? "true" : "false");
        let disabled = state.running || state.starting;
        if (g === "bitrate" && state.targetMode) disabled = true;
        if (g === "accel" && btn.dataset.value === "gpu") disabled = disabled || state.accelPending || !state.envAccel || !state.envAccel.gpu;
        btn.disabled = disabled;
      });
    });
    $("customBitrate").hidden = state.bitrate !== "custom";
    $("customMbps").disabled = state.running || state.starting || state.targetMode;
    $("targetSizeToggle").checked = state.targetMode;
    $("targetSizeToggle").disabled = state.running || state.starting;
    $("targetSizeWrap").hidden = !state.targetMode;
    $("targetSizeMB").disabled = state.running || state.starting;
    $("outdir").disabled = state.running || state.starting;
    $("btnResetNames").disabled = state.running || state.starting || !state.files.length;
    $("btnBenchParallel").disabled = state.running || state.starting || state.benchmarking || !state.files.length || (state.accel === "gpu" && state.accelPending);
  }

  function refreshControlStates() {
    syncPresetSelectionUi();
    const block = startBlocker();
    $("btnStart").disabled = !!block;
    $("btnStart").title = block || "开始批量转码";
    $("btnAddFiles").disabled = state.running || state.starting;
    $("btnAddFolder").disabled = state.running || state.starting;
    $("btnPickOut").disabled = state.running || state.starting;
    $("btnCancel").hidden = !state.running;
    $("btnCancel").disabled = state.cancelling || !state.running;
    $("btnCancel").textContent = state.cancelling ? "正在停止…" : "停止";
  }

  document.querySelectorAll(".segmented[data-group]").forEach((group) => {
    group.addEventListener("click", (event) => {
      const btn = event.target.closest("button[role=radio]");
      if (!btn || btn.disabled || state.running || state.starting) return;
      const key = group.dataset.group;
      const value = btn.dataset.value;
      if (key === "resolution") state.resolution = value;
      if (key === "bitrate") state.bitrate = value;
      if (key === "fps") state.fps = value;
      if (key === "accel") {
        state.accel = value;
        storeSet("accel", state.accel);
      }
      if (key === "speedMode") {
        state.speedMode = value;
        storeSet("speedMode", state.speedMode);
      }
      if (key === "parallel") {
        state.parallel = value;
        storeSet("parallel", state.parallel);
      }
      invalidatePreviews();
      updateEstimate();
      schedulePreview();
    });
  });

  $("customMbps").addEventListener("input", (event) => {
    state.customMbpsRaw = event.target.value;
    invalidatePreviews();
    updateEstimate();
    schedulePreview();
  });

  $("targetSizeToggle").addEventListener("change", (event) => {
    state.targetMode = event.target.checked;
    invalidatePreviews();
    updateEstimate();
    schedulePreview();
  });

  $("targetSizeMB").addEventListener("input", (event) => {
    state.targetSizeRaw = event.target.value;
    invalidatePreviews();
    updateEstimate();
    schedulePreview();
  });

  $("outdir").addEventListener("input", (event) => {
    state.outdir = event.target.value;
    storeSet("outdir", state.outdir.trim());
    validateAllNames();
    invalidatePreviews();
    refreshNameValidationUi();
    refreshRowOutputs();
    schedulePreview();
    refreshControlStates();
  });

  function invalidatePreviews() {
    state.files.forEach((f) => { f.serverPreviewName = null; f.serverPreviewPath = null; });
  }

  function schedulePreview() {
    if (state.previewTimer) clearTimeout(state.previewTimer);
    if (state.running || state.starting) return;
    state.previewTimer = setTimeout(runPreview, 150);
  }

  async function runPreview() {
    if (state.running || state.starting || !state.files.length) return;
    const token = ++state.previewSeq;
    try {
      const res = await api().preview_plan(buildPayload());
      if (token !== state.previewSeq || state.running || state.starting) return;
      if (res && res.ok && Array.isArray(res.items)) {
        const map = new Map(res.items.map((r) => [r.file_id, r]));
        for (const f of state.files) {
          const r = map.get(f.id);
          if (r) {
            f.serverPreviewName = r.name;
            f.serverPreviewPath = r.path;
          }
        }
        refreshRowOutputs();
      }
    } catch (_) {
      // 预览失败不弹横幅，行内仍以本地输入即时反馈为准。
    }
  }

  function scheduleBackendRename(item) {
    const oldTimer = state.renameTimers.get(item.id);
    if (oldTimer) clearTimeout(oldTimer);
    const raw = item.editStem;
    const timer = setTimeout(async () => {
      state.renameTimers.delete(item.id);
      if (item.editStem !== raw || !item.customDirty) return;
      const job = state.jobsById.get(item.id);
      if (!state.running || !job || (job.state !== "probing" && job.state !== "queued")) return;
      try {
        const res = await api().rename_output(job.file_id, raw);
        if (item.editStem !== raw) return;
        if (res && res.ok) {
          item.notice = "";
          if (res.name) {
            item.serverPreviewName = res.name;
            item.serverPreviewPath = res.path || null;
            refreshRowOutputs();
          }
        } else {
          const msg = (res && res.error) || "改名失败";
          if (msg.indexOf("锁定") >= 0) item.notice = msg + "（本次任务使用原预定名称）";
          else item.nameError = msg;
        }
        refreshDynamicRows();
      } catch (err) {
        item.notice = "改名请求失败：" + String(err);
        refreshDynamicRows();
      }
    }, 250);
    state.renameTimers.set(item.id, timer);
  }

  $("fileList").addEventListener("input", (event) => {
    const input = event.target.closest(".js-name-input");
    if (!input) return;
    const item = state.files.find((f) => f.id === input.dataset.fileId);
    if (!item) return;
    item.editStem = input.value;
    item.customDirty = true;
    item.customName = input.value;
    item.notice = "";
    item.serverPreviewName = null;
    item.serverPreviewPath = null;
    validateAllNames();
    updateEstimate();
    refreshDynamicRows();
    refreshRowOutputs();
    schedulePreview();
    scheduleBackendRename(item);
  });

  $("fileList").addEventListener("click", (event) => {
    const btn = event.target.closest("[data-remove]");
    if (!btn || state.running || state.starting) return;
    const id = btn.dataset.remove;
    state.files = state.files.filter((f) => f.id !== id);
    invalidatePreviews();
    renderFiles();
    updateEstimate();
    schedulePreview();
  });

  $("btnResetNames").addEventListener("click", () => {
    if (state.running || state.starting) return;
    for (const item of state.files) {
      item.customDirty = false;
      item.customName = null;
      item.notice = "";
    }
    updateEstimate();
    renderFiles();
    schedulePreview();
  });

  /* ---------- 添加文件与目录 ---------- */
  async function addFiles() {
    try {
      setBanner("");
      const paths = await api().pick_files();
      if (!paths || !paths.length) return;
      const result = await api().analyze(paths);
      mergeFiles(result.items || []);
      if (result.errors && result.errors.length) setBanner(result.errors.slice(0, 5).join("；"), "warn");
    } catch (err) {
      setBanner("添加文件失败：" + err, "error");
    }
  }

  async function addFolder() {
    try {
      setBanner("");
      const dir = await api().pick_folder();
      if (!dir) return;
      const result = await api().analyze([dir]);
      mergeFiles(result.items || []);
      if (result.errors && result.errors.length) setBanner(result.errors.slice(0, 5).join("；"), "warn");
    } catch (err) {
      setBanner("添加文件夹失败：" + err, "error");
    }
  }

  function mergeFiles(items) {
    const known = new Set(state.files.map((f) => String(f.path).toLowerCase()));
    for (const m of items) {
      const key = String(m.path).toLowerCase();
      if (known.has(key)) continue;
      known.add(key);
      const item = Object.assign({}, m, {
        id: "f" + (state.fileSeq++),
        sourceName: m.name,
        customName: null,
        customDirty: false,
        editStem: "",
        nameError: "",
        notice: "",
      });
      item.editStem = `${sanitizeAutoStem(String(m.name || "video").replace(/\.[^.]+$/, ""))}_1080p`;
      state.files.push(item);
    }
    updateEstimate();
    renderFiles();
    updateEstimate();
    schedulePreview();
  }

  $("btnAddFiles").addEventListener("click", addFiles);
  $("btnAddFolder").addEventListener("click", addFolder);

  $("btnPickOut").addEventListener("click", async () => {
    try {
      const dir = await api().pick_folder();
      if (dir) {
        state.outdir = dir;
        $("outdir").value = dir;
        storeSet("outdir", dir);
        invalidatePreviews();
        updateEstimate();
        schedulePreview();
      }
    } catch (err) {
      setBanner("选择输出目录失败：" + err, "error");
    }
  });

  $("btnOpenOut").addEventListener("click", async () => {
    const dir = state.outdir.trim() || (state.files[0] ? sourceDirOf(state.files[0].path) : "");
    if (!dir) {
      setBanner("还没有可打开的输出目录", "warn");
      return;
    }
    try {
      const ok = await api().open_folder(dir);
      if (!ok) setBanner("无法打开该目录（目录可能尚不存在）", "warn");
    } catch (err) {
      setBanner("打开目录失败：" + err, "error");
    }
  });

  /* ---------- 开始 / 停止 / 串行轮询 ---------- */
  $("btnStart").addEventListener("click", async () => {
    if (state.running || state.starting) return;
    updateEstimate();
    const block = startBlocker();
    if (block) {
      setBanner(block, "error");
      return;
    }
    state.starting = true;
    state.cancelling = false;
    setBanner("");
    $("etaText").hidden = true;
    $("etaText").textContent = "";
    refreshControlStates();
    $("statusText").textContent = "正在提交转码计划…";
    $("statusText").className = "status";

    try {
      const res = await api().start(buildPayload());
      if (!res || !res.ok) {
        const msg = (res && res.error) || "启动失败";
        setBanner(msg, "error");
        $("statusText").textContent = msg;
        $("statusText").className = "status status--error";
        return;
      }
      state.running = true;
      state.localBatchActive = true;
      state.sawFallback = false;
      state.sawColorFallback = false;
      state.jobsById = new Map();
      state.logBatchId = -1;
      state.logLines = [];
      $("logText").textContent = "";
      $("statusText").textContent = "任务已提交，正在检查文件…";
      $("statusText").className = "status";
      refreshDynamicRows();
      startPolling();
    } catch (err) {
      setBanner("启动转码失败：" + err, "error");
      $("statusText").textContent = "启动失败：" + err;
      $("statusText").className = "status status--error";
    } finally {
      state.starting = false;
      refreshControlStates();
    }
  });

  $("btnCancel").addEventListener("click", async () => {
    if (!state.running || state.cancelling) return;
    state.cancelling = true;
    $("statusText").textContent = "正在停止所有任务并清理临时文件…";
    refreshControlStates();
    try {
      await api().cancel();
    } catch (err) {
      setBanner("停止请求失败：" + err, "error");
      state.cancelling = false;
      refreshControlStates();
    }
  });

  function startPolling() {
    const gen = ++state.pollGeneration;
    let errors = 0;
    const loop = async () => {
      while (gen === state.pollGeneration) {
        try {
          const st = await api().get_state();
          errors = 0;
          const cont = applySnapshot(st);
          if (!cont) break;
        } catch (err) {
          errors += 1;
          $("statusText").textContent = `状态查询失败（第 ${errors} 次），正在重试…`;
          if (errors >= 15) {
            setBanner("持续无法读取任务状态：" + err, "error");
          }
        }
        await new Promise((r) => setTimeout(r, 200));
      }
    };
    loop();
  }

  function updateEtaDisplay(st) {
    const node = $("etaText");
    if (!node) return;
    if (st.running) {
      if (st.phase === "canceling") {
        node.textContent = "正在停止并清理临时文件…";
      } else if (st.phase === "probing") {
        node.textContent = "正在读取文件信息，随后估算剩余时间…";
      } else {
        const eta = st.eta_seconds === null || st.eta_seconds === undefined ? NaN : Number(st.eta_seconds);
        const speed = st.speed_x === null || st.speed_x === undefined ? NaN : Number(st.speed_x);
        const elapsed = st.elapsed_sec === null || st.elapsed_sec === undefined ? NaN : Number(st.elapsed_sec);
        if (Number.isFinite(eta)) {
          let text = `预计剩余 ${formatRemaining(eta)}`;
          if (Number.isFinite(speed) && speed > 0) text += ` · 平均速度 ${speed.toFixed(2)}× 实时`;
          if (Number.isFinite(elapsed) && elapsed >= 1) text += ` · 已用 ${formatRemaining(elapsed)}`;
          node.textContent = text;
        } else {
          node.textContent = "正在估算剩余时间…";
        }
      }
      node.hidden = false;
      return;
    }
    const elapsed = st.elapsed_sec === null || st.elapsed_sec === undefined ? NaN : Number(st.elapsed_sec);
    if (st.batch_id && Number.isFinite(elapsed) && elapsed >= 0) {
      let text = `本批总用时 ${formatRemaining(elapsed)}`;
      const speed = st.speed_x === null || st.speed_x === undefined ? NaN : Number(st.speed_x);
      if (Number.isFinite(speed) && speed > 0) text += ` · 平均速度 ${speed.toFixed(2)}× 实时`;
      node.textContent = text;
      node.hidden = false;
    } else {
      node.textContent = "";
      node.hidden = true;
    }
  }

  function applySnapshot(st) {
    if (!st || typeof st !== "object") return true;
    if (st.batch_id === state.lastBatchId && st.revision < state.lastRevision) return true;
    state.lastBatchId = st.batch_id || 0;
    state.lastRevision = st.revision || 0;

    const wasRunning = state.running;
    if (typeof st.running === "boolean") state.running = st.running;

    if (Array.isArray(st.jobs)) {
      state.jobsById = new Map(st.jobs.map((j) => [j.file_id, j]));
    }
    const jobs = Array.isArray(st.jobs) ? st.jobs : [];
    const failedCount = jobs.filter((j) => j.state === "failed").length;
    const doneCount = jobs.filter((j) => j.state === "done").length;
    const stoppedCount = jobs.filter((j) => j.state === "stopped").length;
    const pct = Number.isFinite(Number(st.percent)) ? Number(st.percent) : 0;

    $("progressBar").style.width = Math.max(0, Math.min(100, pct)).toFixed(2) + "%";
    $("progressPct").textContent = E().formatProgress(pct) + "%";
    $("progressTrack").setAttribute("aria-valuenow", E().formatProgress(pct));
    $("progressBar").classList.toggle("progress__bar--error", !st.running && failedCount > 0);
    updateEtaDisplay(st);

    if (st.running) {
      if (st.phase === "probing") {
        $("statusText").textContent = `${st.status}（共 ${st.total} 个文件）`;
      } else {
        $("statusText").textContent = `${st.status} · 完成 ${doneCount} · 失败 ${failedCount} / 共 ${st.total} · ${E().formatProgress(pct)}%`;
      }
      $("statusText").className = "status";
      if (jobs.some((j) => j.fallback && j.state !== "failed")) state.sawFallback = true;
      if (jobs.some((j) => j.color_fallback)) state.sawColorFallback = true;
      refreshDynamicRows();
      refreshRowOutputs();
      updateLogs(st);
      return true;
    }

    updateLogs(st);
    if (state.localBatchActive || wasRunning || st.batch_id) {
      $("statusText").textContent = `${st.status || "结束"} · 完成 ${doneCount} · 失败 ${failedCount} · 停止 ${stoppedCount} · ${E().formatProgress(pct)}%`;
      $("statusText").className = "status " + (failedCount ? "status--error" : st.status === "全部完成" ? "status--done" : "");
      if (!state.localBatchActive && !wasRunning && st.batch_id === 0) {
        // 从未运行过的初始快照不覆盖空提示
      } else {
        renderBatchBanner(jobs, failedCount);
      }
    }
    state.localBatchActive = false;
    state.cancelling = false;
    refreshDynamicRows();
    refreshRowOutputs();
    return false;
  }

  function renderBatchBanner(jobs, failedCount) {
    if (failedCount > 0) {
      const firstErr = jobs.find((j) => j.state === "failed" && j.error);
      setBanner(`${failedCount} 个文件转换失败。${firstErr ? "示例原因：" + firstErr.error : "详见行内错误与运行日志"}`, "error");
    } else if (state.sawFallback || jobs.some((j) => j.fallback)) {
      setBanner("部分文件在 GPU 编码失败后已自动回退 CPU 完成（行内显示“CPU 回退”徽标）。", "warn");
    } else if (state.sawColorFallback || jobs.some((j) => j.color_fallback)) {
      setBanner("部分 HDR 文件的色调映射已自动改用软件兼容模式完成。", "info");
    } else if (state.running === false && state.localBatchActive === false) {
      // 全部完成时不额外弹红色/黄色横幅
    }
  }

  function updateLogs(st) {
    const logs = Array.isArray(st.logs) ? st.logs : [];
    const total = Number(st.log_total) || 0;
    if (st.batch_id !== state.logBatchId) {
      state.logBatchId = st.batch_id;
      state.logEndAbs = Math.max(0, total - logs.length);
      state.logLines = logs.slice();
      renderLogText(true);
      return;
    }
    const startAbs = Math.max(0, total - logs.length);
    if (startAbs > state.logEndAbs) {
      state.logLines = logs.slice();
      state.logEndAbs = total;
      renderLogText(true);
    } else if (total > state.logEndAbs) {
      const newCount = total - state.logEndAbs;
      const added = logs.slice(Math.max(0, logs.length - newCount));
      state.logLines.push(...added);
      if (state.logLines.length > 800) state.logLines = state.logLines.slice(state.logLines.length - 800);
      state.logEndAbs = total;
      renderLogText(false);
    }
  }

  function renderLogText(forceScroll) {
    const pre = $("logText");
    const nearBottom = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 40;
    pre.textContent = state.logLines.join("\n");
    if (forceScroll || nearBottom) pre.scrollTop = pre.scrollHeight;
  }

  $("btnBenchParallel").addEventListener("click", async () => {
    if (state.benchmarking || state.running || !state.files.length) return;
    state.benchmarking = true;
    const btn = $("btnBenchParallel");
    btn.textContent = "测速中…";
    refreshControlStates();
    $("parallelBenchHint").textContent = "正在用第一个文件的短片段测试并发 1–3 的实际吞吐（不写输出文件）…";
    try {
      const req = Object.assign(buildPayload(), { path: state.files[0].path });
      const res = await api().recommend_parallel(req);
      if (res && res.ok) {
        state.parallel = String(res.parallel);
        storeSet("parallel", state.parallel);
        const detail = (res.results || []).map((r) => {
          const speed = Number(r.speed_x);
          return Number.isFinite(speed) && speed > 0
            ? `并发 ${r.parallel}：总吞吐 ${speed.toFixed(2)}× 实时`
            : `并发 ${r.parallel}：${Number(r.fps).toFixed(1)} fps`;
        }).join(" · ");
        $("parallelBenchHint").textContent = `${detail} → 已选择吞吐较优且更省内存的并发 ${state.parallel}`;
        setBanner("");
        updateEstimate();
        schedulePreview();
      } else {
        $("parallelBenchHint").textContent = "测速未完成，保持当前并发设置。";
        setBanner((res && res.error) || "并发测速失败", "warn");
      }
    } catch (err) {
      $("parallelBenchHint").textContent = "测速请求失败，保持当前并发设置。";
      setBanner("并发测速失败：" + err, "warn");
    } finally {
      state.benchmarking = false;
      btn.textContent = "测速推荐并发";
      refreshControlStates();
    }
  });

  /* ---------- 许可证弹窗 ---------- */
  $("btnLicenses").addEventListener("click", async () => {
    const dlg = $("licenseDialog");
    if (typeof dlg.showModal === "function") dlg.showModal();
    else dlg.setAttribute("open", "");
    if (!state.licenseLoaded) {
      try {
        const res = await api().licenses();
        if (res && res.ok) {
          $("licenseText").textContent = res.thirdParty + "\n\n================ GPL-3.0 LICENSE ================\n\n" + res.gpl;
          state.licenseLoaded = true;
        }
      } catch (err) {
        $("licenseText").textContent = "加载许可证信息失败：" + err;
      }
    }
  });
  $("btnCloseLicense").addEventListener("click", () => {
    const dlg = $("licenseDialog");
    if (typeof dlg.close === "function") dlg.close();
    else dlg.removeAttribute("open");
  });

  /* ---------- 环境、预设与后台硬件检测 ---------- */
  function applyEnv(env, initial) {
    if (!env || !env.ok) {
      setBanner("运行环境未就绪：" + ((env && env.error) || "未知错误"), "error");
      return;
    }
    if (!state.presetsReady) {
      renderPresetButtons(env.presets || { resolutions: [], bitrates: [], fps: [], parallelOptions: ["auto", "1", "2", "3", "4"] });
      const savedParallel = storeGet("parallel");
      if (savedParallel && ["auto", "1", "2", "3", "4"].includes(savedParallel)) state.parallel = savedParallel;
      const savedSpeedMode = storeGet("speedMode");
      if (savedSpeedMode === "balanced" || savedSpeedMode === "fast") state.speedMode = savedSpeedMode;
      state.presetsReady = true;
    }
    state.envAccel = env.accel || null;
    state.accelPending = !!env.accelPending;
    const savedAccel = storeGet("accel");

    if (state.accelPending) {
      $("accelHint").textContent = "正在后台检测硬件编码器（NVENC / QSV / AMF）… CPU 编码可立即使用。";
    } else if (state.envAccel && state.envAccel.gpu) {
      if (initial && savedAccel === "gpu") state.accel = "gpu";
      if (state.accel === "gpu" && (!state.envAccel || state.envAccel.encoder !== "")) {
        // 保持用户手动选择
      }
      $("accelHint").textContent = `检测到 ${state.envAccel.label} 可用，已选用合并映射/编码加速优化；遇到编码器故障会自动回退并明示。`;
    } else {
      if (state.accel === "gpu") state.accel = "cpu";
      $("accelHint").textContent = "未检测到可用的 H.264 硬件编码器，已使用 CPU（libx264）。GPU 按钮不可用。";
    }
    syncPresetSelectionUi();
    updateEstimate();
    if (state.accelPending && state.envAttempts < 30) {
      state.envAttempts += 1;
      setTimeout(pollEnvAccel, 1200);
    }
  }

  async function pollEnvAccel() {
    try {
      const wasPending = state.accelPending;
      const env = await api().env();
      applyEnv(env, wasPending);
    } catch (_) {
      if (state.accelPending && state.envAttempts < 30) setTimeout(pollEnvAccel, 1500);
    }
  }

  window.addEventListener("pywebviewready", async () => {
    try {
      const savedOut = storeGet("outdir");
      if (savedOut) {
        state.outdir = savedOut;
        $("outdir").value = savedOut;
      }
      renderFiles();
      updateEstimate();
      const env = await api().env();
      applyEnv(env, true);
      schedulePreview();
    } catch (err) {
      setBanner("初始化失败：" + err, "error");
      $("accelHint").textContent = "初始化失败：" + err;
    }
  });
})();
