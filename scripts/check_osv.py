#!/usr/bin/env python3
"""查询 OSV 检查 Windows 目标 Cargo.lock 依赖。未知漏洞 fail closed；白名单项有明确理由并逐条输出。"""

import json
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# 每项说明为何不适用于当前 Windows 桌面运行路径；若升级依赖后 OSV 消失可移除。
ALLOWLIST = {
    ("tao", "RUSTSEC-2026-0717"): "仅影响 Linux/X11 无 display 连接时的空指针解引用；本项目发布目标为 Windows WebView2，不编译 X11 后端。",
}

# 停止维护提示（非已知可利用漏洞），单独报告并跟踪升级，不冒充安全漏洞。
UNMAINTAINED_IDS = {
    "RUSTSEC-2024-0384",  # instant
    "RUSTSEC-2024-0370",  # proc-macro-error
    "RUSTSEC-2025-0057",  # fxhash
}


def main() -> int:
    out = subprocess.check_output(
        ["cargo", "tree", "--locked", "--manifest-path", str(ROOT / "Cargo.toml"),
         "--target", "x86_64-pc-windows-msvc", "--prefix", "none", "--format", "{p}"],
        text=True,
        encoding="utf-8",
        errors="replace",
        cwd=str(ROOT),
    )
    seen = {}
    for line in out.splitlines():
        m = re.match(r"^([A-Za-z0-9_-]+) v([^ ]+)", line.strip())
        if m:
            seen[(m.group(1), m.group(2))] = True
    packages = sorted(seen)
    if not packages:
        print("未能解析 cargo tree 依赖列表，拒绝通过。", file=sys.stderr)
        return 2

    queries = [{"package": {"name": n, "ecosystem": "crates.io"}, "version": v} for n, v in packages]
    req = urllib.request.Request(
        "https://api.osv.dev/v1/querybatch",
        data=json.dumps({"queries": queries}).encode("utf-8"),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            result = json.loads(resp.read().decode("utf-8"))
    except Exception as exc:
        print(f"OSV 查询失败（fail closed）：{exc}", file=sys.stderr)
        return 2

    fatal = []
    warnings = []
    allowlisted = []
    for (name, version), rr in zip(packages, result.get("results", [])):
        for vuln in rr.get("vulns", []):
            vid = vuln.get("id", "")
            if (name, vid) in ALLOWLIST:
                allowlisted.append((name, version, vid, ALLOWLIST[(name, vid)]))
            elif vid in UNMAINTAINED_IDS:
                warnings.append((name, version, vid))
            else:
                fatal.append((name, version, vid))

    print(f"Windows 目标依赖包版本数：{len(packages)}")
    for name, version, vid in warnings:
        print(f"[维护性提示·非阻断] {name} {version}: {vid}（unmaintained，建议跟踪上游替换）")
    for name, version, vid, why in allowlisted:
        print(f"[目标平台不适用] {name} {version}: {vid} —— {why}")
    for name, version, vid in fatal:
        print(f"[阻断漏洞] {name} {version}: {vid}", file=sys.stderr)

    if fatal:
        print(f"发现 {len(fatal)} 个未豁免漏洞，构建检查失败。", file=sys.stderr)
        return 1
    print("OSV 检查通过（无未豁免漏洞）。")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
