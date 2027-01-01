import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const E = require(path.join(root, "ui/estimator.js"));

const vectors = JSON.parse(fs.readFileSync(path.join(root, "tests/fixtures/estimate_vectors.json"), "utf8"));
for (const v of vectors) {
  const got = E.estimateFiles(v.items, v.options);
  assert.equal(got.estimated_bytes, v.expected_estimated_bytes, v.name);
}

const item = { duration: 7200, width: 3840, height: 2160, rotation: 0, fps: 30, video_bitrate: 40e6, has_audio: true };
const base = { resolution: "1080", bitrate: "5000", customMbps: 5, fps: "src", accel: "cpu", targetSizeMB: null };
const fixedA = E.estimateFiles([item], base);
const fixedB = E.estimateFiles([item], { ...base, bitrate: "2000" });
assert.ok(fixedB.estimated_bytes < fixedA.estimated_bytes);
// 固定码率下改帧率主要影响画质，不应改变预计大小。
const fpsChangedFixed = E.estimateFiles([item], { ...base, fps: "60" });
assert.equal(fpsChangedFixed.estimated_bytes, fixedA.estimated_bytes);
// 无音轨不应再强加 160 kbps 音频。
const noAudio = E.estimateFiles([{ ...item, has_audio: false }], base);
assert.ok(noAudio.estimated_bytes < fixedA.estimated_bytes);
// AAC 直拷时使用源音轨码率估算（audio_kbps 低于 160 时预计体积更小，目标容量下反算视频码率更高）。
const srcAudio = E.estimateFiles([{ ...item, audio_kbps: 125.353 }], base);
const defaultAudio = E.estimateFiles([{ ...item, audio_kbps: 0 }], base);
assert.ok(srcAudio.estimated_bytes < defaultAudio.estimated_bytes);
const targetItemSrcAudio = E.estimateFiles([{ ...item, audio_kbps: 125 }], { ...base, targetSizeMB: 1800 });
const targetItemDefault = E.estimateFiles([{ ...item, audio_kbps: 0 }], { ...base, targetSizeMB: 1800 });
assert.ok(targetItemSrcAudio.files[0].video_kbps > targetItemDefault.files[0].video_kbps);
assert.ok(targetItemSrcAudio.estimated_bytes <= 1.8e9 && targetItemDefault.estimated_bytes <= 1.8e9);
// CRF/自动档下降低分辨率和降低帧率必须降低估算。
const crf1080 = E.estimateFiles([item], { ...base, bitrate: "auto" });
const crf720 = E.estimateFiles([item], { ...base, bitrate: "auto", resolution: "720" });
const crf24 = E.estimateFiles([item], { ...base, bitrate: "auto", fps: "24" });
assert.ok(crf720.estimated_bytes < crf1080.estimated_bytes);
assert.ok(crf24.estimated_bytes < crf1080.estimated_bytes);
// 目标容量反算不能超过目标（除非低于最低码率已被标记不可行）。
const target = E.estimateFiles([item], { ...base, targetSizeMB: 1800 });
assert.ok(target.estimated_bytes <= 1.8e9 && target.files[0].feasible);
const tooSmall = E.estimateFiles([{ ...item, duration: 100000 }], { ...base, targetSizeMB: 10 });
assert.equal(tooSmall.files[0].feasible, false);

// 旋转后实际尺寸判断缩放：1920x1080 旋转 90° 显示为 1080x1920，1080p 只缩不放应缩到 608x1080。
const rot = E.effectiveDimensions(1920, 1080, 90, "1080");
assert.equal(rot.height, 1080);
assert.equal(rot.width, 608);

for (const bad of ["", "CON", "a/b", "a\\b", "a:b", "name.", " lead", "trail ", "COM1.mp4"]) {
  assert.equal(E.validateStemClient(bad).ok, false, bad);
}
assert.equal(E.validateStemClient("我的 电影.mp4").ok, true);
assert.throws(() => E.estimateFiles([item], { ...base, bitrate: "../../evil" }));
assert.throws(() => E.estimateFiles([item], { ...base, bitrate: "custom", customMbps: 1e12 }));

assert.equal(E.formatProgress(12.345), "12.3");
assert.equal(E.formatProgress(0), "0.0");
assert.equal(E.formatProgress(100), "100.0");
assert.equal(E.formatProgress(105), "100.0");
// 时长未知的 TS/流式源在固定码率下仍可转码（预计体积标注未知），但目标容量反算需拒绝。
assert.doesNotThrow(() => E.estimateFiles([{ ...item, duration: 0 }], base));
assert.throws(() => E.estimateFiles([{ ...item, duration: 0 }], { ...base, targetSizeMB: 1800 }));

console.log(`estimator tests passed (${vectors.length} shared vectors + edge cases)`);
