/* 纯函数：体积估算与文件名主体校验。由 Node 测试与 Rust 共享向量交叉验证。 */
(function (root) {
  "use strict";

  const RES_H = { "2160": 2160, "1440": 1440, "1080": 1080, "900": 900, "720": 720, "540": 540, "480": 480, "360": 360, src: 0 };
  const BITRATES = new Set(["auto", "20000", "12000", "8000", "6000", "5000", "4000", "3000", "2000", "1000", "custom"]);
  const FPS = new Set(["src", "60", "50", "30", "25", "24"]);
  const FAT32_SAFE_BYTES = 3800000000;

  function normalizeOpts(raw) {
    const r = raw || {};
    const cm = r.customMbps !== undefined ? r.customMbps : (r.custom_mbps !== undefined ? r.custom_mbps : 5);
    const ts = r.targetSizeMB !== undefined ? r.targetSizeMB : (r.target_size_mb !== undefined ? r.target_size_mb : null);
    return {
      resolution: String(r.resolution !== undefined ? r.resolution : "1080"),
      bitrate: String(r.bitrate !== undefined ? r.bitrate : "auto"),
      customMbps: Number(cm),
      fps: String(r.fps !== undefined ? r.fps : "src"),
      accel: String(r.accel !== undefined ? r.accel : "cpu"),
      targetSizeMB: ts !== null && ts !== undefined ? Number(ts) : null,
    };
  }

  function validateOptions(raw) {
    const opts = normalizeOpts(raw);
    if (!(opts.resolution in RES_H)) throw new Error("不支持的分辨率挡位：" + opts.resolution);
    if (!BITRATES.has(opts.bitrate)) throw new Error("不支持的码率挡位：" + opts.bitrate);
    if (!FPS.has(opts.fps)) throw new Error("不支持的帧率挡位：" + opts.fps);
    if (opts.accel !== "cpu" && opts.accel !== "gpu") throw new Error("不支持的编码加速方式：" + opts.accel);
    if (opts.bitrate === "custom" && !(Number.isFinite(opts.customMbps) && opts.customMbps >= 0.3 && opts.customMbps <= 40)) {
      throw new Error("自定义码率必须在 0.3–40 Mbps 之间");
    }
    if (opts.targetSizeMB !== null && !(Number.isFinite(opts.targetSizeMB) && opts.targetSizeMB >= 10 && opts.targetSizeMB <= 100000)) {
      throw new Error("单文件目标大小必须在 10–100000 MB 之间");
    }
    return opts;
  }

  function effectiveDimensions(width, height, rotation, resolution) {
    const angle = ((Number(rotation || 0) % 360) + 360) % 360;
    const dw = angle % 180 !== 0 ? height : width;
    const dh = angle % 180 !== 0 ? width : height;
    const targetH = RES_H[resolution];
    if (targetH > 0 && dh > targetH && dw > 0 && dh > 0) {
      const outW = Math.max(1, Math.round((dw * targetH / dh) / 2)) * 2;
      return { width: outW, height: targetH };
    }
    return { width: Math.max(2, dw) & ~1, height: Math.max(2, dh) & ~1 };
  }

  function anchorKbps(w, h) {
    switch (h) {
      case 2160: return 11000;
      case 1440: return 7500;
      case 1080: return 4500;
      case 900: return 3400;
      case 720: return 2200;
      case 540: return 1450;
      case 480: return 950;
      case 360: return 600;
      default: return 4500 * Math.pow((w * h) / (1920 * 1080), 0.85);
    }
  }

  function audioKbpsOf(item) {
    if (!item || !item.has_audio) return 0;
    const ak = Number(item.audio_kbps);
    return Number.isFinite(ak) && ak > 0 ? ak : 160;
  }

  function videoKbpsForItem(item, opts) {
    if (!(Number.isFinite(item.duration) && item.duration >= 0)) throw new Error("输入文件时长无效");
    if (opts.targetSizeMB !== null) {
      if (item.duration <= 0) throw new Error("目标容量反算码率需要已知文件时长");
      const targetBytes = opts.targetSizeMB * 1000000;
      const audioBytes = audioKbpsOf(item) * 1000 * item.duration / 8;
      const avail = targetBytes / 1.02 - audioBytes;
      const raw = avail * 8 / item.duration / 1000;
      const kbps = Math.min(40000, Math.max(300, Math.floor(raw)));
      return { kbps, feasible: raw >= 300 };
    }
    if (opts.bitrate !== "auto") {
      const fixed = opts.bitrate === "custom" ? Math.round(opts.customMbps * 1000) : parseInt(opts.bitrate, 10);
      return { kbps: Math.min(40000, Math.max(300, fixed)), feasible: true };
    }
    const dim = effectiveDimensions(item.width, item.height, item.rotation || 0, opts.resolution);
    const srcFps = Number.isFinite(item.fps) && item.fps > 0 ? item.fps : 30;
    const outFps = opts.fps === "src" ? srcFps : parseFloat(opts.fps);
    const fpsFactor = Math.min(2.2, Math.max(0.45, Math.pow(outFps / srcFps, 0.7)));
    const expectedSrc = Math.max(200, (item.width * item.height * srcFps * 0.06) / 1000);
    let complexity = 1;
    if (Number.isFinite(item.video_bitrate) && item.video_bitrate > 0) {
      complexity = Math.min(1.3, Math.max(0.75, Math.pow((item.video_bitrate / 1000) / expectedSrc, 0.2)));
    }
    const encoderFactor = opts.accel === "gpu" ? 1.08 : 1;
    const model = anchorKbps(dim.width, dim.height) * fpsFactor * complexity * encoderFactor;
    return { kbps: Math.round(Math.min(80000, Math.max(100, Math.round(model)))), feasible: true };
  }

  function estimateFiles(items, rawOpts) {
    const opts = validateOptions(rawOpts);
    const mode = opts.targetSizeMB !== null ? "target" : (opts.bitrate === "auto" ? "crf" : "fixed");
    const isGpu = opts.accel === "gpu";
    let total = 0, lowTotal = 0, highTotal = 0, weighted = 0, totalDur = 0;
    const files = items.map((item) => {
      const r = videoKbpsForItem(item, opts);
      const audioKbps = audioKbpsOf(item);
      const bytesF = (r.kbps + audioKbps) * 1000 * item.duration / 8 * 1.02;
      let lo = 1, hi = 1;
      if (mode === "target") { lo = 0.90; hi = 1.12; }
      else if (mode === "fixed") { lo = isGpu ? 0.90 : 0.95; hi = isGpu ? 1.10 : 1.05; }
      else { lo = isGpu ? 0.60 : 0.65; hi = isGpu ? 1.60 : 1.50; }
      const bytes = Math.round(bytesF);
      const lowBytes = Math.round(bytesF * lo);
      const highBytes = Math.round(bytesF * hi);
      total += bytes; lowTotal += lowBytes; highTotal += highBytes;
      weighted += r.kbps * item.duration; totalDur += item.duration;
      const dim = effectiveDimensions(item.width, item.height, item.rotation || 0, opts.resolution);
      return { video_kbps: r.kbps, estimated_bytes: bytes, low_bytes: lowBytes, high_bytes: highBytes, feasible: r.feasible, width: dim.width, height: dim.height };
    });
    const note = mode === "target"
      ? "目标容量模式：按每文件时长反算码率；低于 300 kbps 下限的行会标红提示。MB 按十进制计。"
      : mode === "crf"
        ? "画质模式（CRF/CQ）：体积随画面复杂度变化，区间仅供规划，不作硬保证。"
        : (opts.fps !== "src" ? "固定码率模式：码率决定体积，改帧率主要影响画质而非预计大小。" : "固定码率模式：按视频码率、各文件音轨状态和封装开销估算。");
    return {
      estimated_bytes: total, low_bytes: lowTotal, high_bytes: highTotal,
      avg_video_kbps: totalDur > 0 ? Math.round(weighted / totalDur) : 0,
      mode, note, files,
    };
  }

  function isReservedDevice(stem) {
    const first = String(stem).split(".")[0].toUpperCase();
    if (["CON", "PRN", "AUX", "NUL"].includes(first)) return true;
    if (first.length === 4 && (first.startsWith("COM") || first.startsWith("LPT"))) {
      const n = Number(first.slice(3));
      return Number.isInteger(n) && n >= 1 && n <= 9;
    }
    return false;
  }

  function validateStemClient(raw) {
    let s = String(raw === undefined || raw === null ? "" : raw);
    if (s.toLowerCase().endsWith(".mp4")) s = s.slice(0, -4);
    const fail = (error) => ({ ok: false, stem: s, error });
    if (!s.length) return fail("文件名不能为空");
    if (s !== s.trim()) return fail("文件名首尾不能包含空格");
    if (s.endsWith(".") || s === "." || s === "..") return fail("文件名不能以句点结尾或等于 . / ..");
    if (/[\u0000-\u001f\\/:*?"<>|]/.test(s)) return fail('文件名包含 Windows 非法字符（\\ / : * ? " < > | 或控制字符）');
    if (isReservedDevice(s)) return fail("文件名使用了 Windows 设备保留名");
    if (s.length > 180) return fail("文件名过长（最多 180 个 UTF-16 代码单元）");
    return { ok: true, stem: s, error: "" };
  }

  function formatSize(bytes) {
    if (!Number.isFinite(bytes) || bytes <= 0) return "0 MB";
    return bytes >= 1e9 ? (bytes / 1e9).toFixed(2) + " GB" : (bytes / 1e6).toFixed(1) + " MB";
  }

  function formatProgress(value) {
    const n = Number(value);
    const clamped = Number.isFinite(n) ? Math.min(100, Math.max(0, n)) : 0;
    return clamped.toFixed(1);
  }

  const api = { estimateFiles, validateStemClient, effectiveDimensions, formatSize, formatProgress, FAT32_SAFE_BYTES };
  root.TVEstimator = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof globalThis !== "undefined" ? globalThis : this);
