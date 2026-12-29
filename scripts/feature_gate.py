"""确认统一入口的可执行文件带着预期的界面特性。

只调用程序自身的参数解析，不打开窗口、不读取用户目录，也不修改任何状态。
完整包必须能进入桌面模式，终端版必须带全屏终端，精简版两者都没有。
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

# 缺少特性时程序自己给出的提示。改写提示时同步更新这里。
DESKTOP_MISSING = ("不包含桌面界面", "不含桌面界面", "没有桌面界面")
TERMINAL_MISSING = ("不包含全屏终端", "不含全屏终端", "没有全屏终端")
# 带桌面特性时，两个路径必须被判为参数错误，任何其他提示都不算通过。
DESKTOP_PATH_ERROR = "桌面模式只接受一个路径"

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
    # --gui 后跟两个路径属于参数错误，只解析不启动窗口。
    code, text = run(exe, ["--gui", "--", "第一个路径", "第二个路径"])
    if any(marker in text for marker in DESKTOP_MISSING):
        desktop = False
        if code != 2:
            raise SystemExit(f"缺少桌面界面时退出码应为 2，实际 {code}：{text.strip()}")
    else:
        desktop = True
        # 必须正面命中参数错误，未知的失败不能当作支持桌面。
        if code != 2 or DESKTOP_PATH_ERROR not in text:
            raise SystemExit(
                f"桌面探测没有返回预期的参数错误（退出码 2）：{text.strip()}"
            )
    # 无参数且标准输入被重定向时只打印用法，用法里出现 tui 才说明带全屏终端。
    code, usage = run(exe, [])
    terminal = "tui" in usage
    if terminal and code != 0:
        raise SystemExit(f"打印用法时退出码应为 0，实际 {code}：{usage.strip()}")
    if not terminal and any(marker in usage for marker in TERMINAL_MISSING):
        terminal = False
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
    print(json.dumps(check(args.exe, args.variant), ensure_ascii=False, indent=2))
    sys.exit(0)
