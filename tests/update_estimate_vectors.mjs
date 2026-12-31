import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const E = require(path.join(root, "ui/estimator.js"));

const baseItems = [
  { duration: 3600, width: 3840, height: 2160, rotation: 0, fps: 30, video_bitrate: 40000000, has_audio: true },
  { duration: 1800, width: 1920, height: 1080, rotation: 0, fps: 60, video_bitrate: 15000000, has_audio: false },
  { duration: 900, width: 1920, height: 1080, rotation: 90, fps: 29.97, video_bitrate: 12000000, has_audio: true },
];
const optionSets = [
  { resolution: "1080", bitrate: "5000", custom_mbps: 5, fps: "30", accel: "cpu", target_size_mb: null },
  { resolution: "720", bitrate: "2000", custom_mbps: 5, fps: "src", accel: "gpu", target_size_mb: null },
  { resolution: "1080", bitrate: "auto", custom_mbps: 5, fps: "src", accel: "cpu", target_size_mb: null },
  { resolution: "1080", bitrate: "auto", custom_mbps: 5, fps: "30", accel: "gpu", target_size_mb: null },
  { resolution: "src", bitrate: "auto", custom_mbps: 5, fps: "src", accel: "cpu", target_size_mb: null },
  { resolution: "1080", bitrate: "custom", custom_mbps: 12.5, fps: "24", accel: "cpu", target_size_mb: null },
  { resolution: "1080", bitrate: "5000", custom_mbps: 5, fps: "src", accel: "cpu", target_size_mb: 1800 },
  { resolution: "360", bitrate: "1000", custom_mbps: 5, fps: "24", accel: "cpu", target_size_mb: 400 },
  { resolution: "1080", bitrate: "5000", custom_mbps: 5, fps: "src", accel: "cpu", target_size_mb: null },
];
const vectors = optionSets.map((options, i) => {
  const items = i === 8 ? [{ ...baseItems[0], duration: 0 }] : (i === 3 || i === 6 ? [baseItems[0]] : baseItems);
  return { name: "vector_" + i, items, options, expected_estimated_bytes: E.estimateFiles(items, options).estimated_bytes };
});
fs.writeFileSync(path.join(root, "tests/fixtures/estimate_vectors.json"), JSON.stringify(vectors, null, 2) + "\n");
console.log(`generated ${vectors.length} vectors`);
