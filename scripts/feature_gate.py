"""确认统一入口的可执行文件带着预期的界面特性。

只调用程序自身的参数解析，不打开窗口、不读取用户目录，也不修改任何状态。
完整包必须同时支持桌面模式与全屏终端。
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

VARIANTS = {
    # 变体 -> (是否有桌面, 是否有全屏终端)
    "full": (True, True),
    "terminal": (False, True),
    "cli": (False, False),
}


def run(exe, args):
    p = subprocess.run(
        [str(exe), *args],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=60,
    )
    text = (p.stdout + b"\n" + p.stderr).decode("utf-8", errors="replace")
    return p.returncode, text


def probe(exe):
    """返回 (有桌面, 有终端, 证据)。"""
    code, raw = run(exe, ["--build-features"])
    features = json.loads(raw)
    if code or any(type(features.get(k)) is not bool for k in ("gui", "tui")):
        raise SystemExit("无效的构建特性响应")
    desktop, terminal = features["gui"], features["tui"]
    code, text = run(exe, ["--gui", "--", "第一个路径", "第二个路径"])
    if code != 2 or not text.strip():
        raise SystemExit("桌面参数错误未返回诊断和退出码 2")
    code, usage = run(exe, [])
    if code or ("tui" in usage) != terminal:
        raise SystemExit("无终端时的用法与构建特性不一致")
    return desktop, terminal, {"gui_probe": text.strip()[:400], "usage": usage.strip()[:400]}


def check(exe, variant):
    want_desktop, want_terminal = VARIANTS[variant]
    desktop, terminal, evidence = probe(exe)
    if desktop != want_desktop:
        raise SystemExit(
            f"{variant} 包的桌面特性不符：期望 {want_desktop}，实际 {desktop}"
        )
    if terminal != want_terminal:
        raise SystemExit(
            f"{variant} 包的终端特性不符：期望 {want_terminal}，实际 {terminal}"
        )
    return {
        "exe": str(exe),
        "variant": variant,
        "desktop": desktop,
        "terminal": terminal,
        "evidence": evidence,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--variant", choices=sorted(VARIANTS), default="full")
    args = parser.parse_args()
    print(json.dumps(check(args.exe, args.variant), ensure_ascii=True, indent=2))
    sys.exit(0)
