"""ConPTY integration tests. No desktop input, terminal emulator automation or shell."""

import argparse
import os
import re
import tempfile
import time
from pathlib import Path

from console_probes import counters
from fixtures import DRIVER, digest, make_zip
from interactive import F2, F8, HOME, LEFT
from pty_test import ROOT, TabaPty, wcswidth
from route1 import DOWN, ENTER, ESC, F6, SPACE, TAB

CTRL_C = "\x03"
CTRL_L = "\x0c"
CTRL_G = "\x07"
F10 = ESC + "[21~"


def finish(c, result=0):
    c.reader.join(6)
    assert not c.child.isalive(), c.text
    assert c.child.exitstatus == result, c.child.exitstatus
    s = "".join(c.raw)
    assert s.rfind("?1049l") > s.rfind("?1049h") > 0
    for token in ("?25h", "?2004l", "?1003;1006l"):
        assert token in s, token


def emit(flag, x, y, release=False):
    return f"{ESC}[<{flag};{x + 1};{y + 1}" + ("m" if release else "M")


def record(c, out, name):
    if out is not None:
        c.record(out / (name + ".cast"))


def recover_modes(exe, d):
    for key in ["q", F10, CTRL_C]:
        c = TabaPty(exe, d, restore_probe=True)
        try:
            c.wait("打印机驱动.zip")
            c.send(CTRL_G)
            c.wait("鼠标已关闭")
            c.send(CTRL_G)
            c.wait("鼠标已开启")
            c.send(key, 0.25)
            c.wait("restored")
            modes = (
                "restored " + c.text.split("restored", 1)[-1].splitlines()[0].strip()
            )
            c.send("Taba ok 测试\r")
            finish(c)
            raw = "".join(c.raw)
            assert "Taba ok 测试" in raw and "echo ok" in raw
            print(
                f"input and output mode / echo / VT teardown, {key.encode().hex()} {modes}"
            )
        finally:
            c.close()


def open_and_picker(exe, d, out):
    folder = d / "位置"
    folder.mkdir()
    make_zip(folder / "打印机驱动.zip", DRIVER.items())
    c = TabaPty(exe, None, bare=True, working_directory=folder)
    try:
        c.wait("打印机驱动.zip")
        c.send(CTRL_L)
        c.send("中文 m q 日本語")
        c.label("[全选]")
        c.label("[复制]")
        c.label("清空")
        c.label("[粘贴]")
        c.wait("中文 m q 日本語")
        c.send("\x01" + CTRL_C)
        c.send("临时字符")
        c.wait("临时字符")
        c.send("\x01\x16")
        c.wait("中文 m q 日本語")
        c.send(ESC)
        c.wait("转到 刷新")
        c.send("\x0f")
        c.wait("打开目录或压缩包")
        c.keys(TAB, ENTER)
        c.wait("ZIP 打印机驱动.zip")
        c.keys(DOWN, SPACE, ENTER)
        c.wait("+ Drivers")
        c.keys(ENTER, DOWN, ENTER, F6)
        c.wait("当前目录全部   3 项")
        c.send(TAB + TAB)
        x, y = c.at("提取范围")
        c.send(emit(67, x, y))
        assert "当前目录全部   3 项" in c.text
        c.label("仅当前项", last=True)
        c.wait("仅当前项   1 项")
        c.wait("输出  打印机.cat")
        c.label("浏览…")
        c.wait("选择目的地")
        c.label("盘符")
        c.wait(folder.drive + "\\")
        c.label("取消", last=True)
        c.wait("仅当前项   1 项")
        c.label("浏览…")
        c.wait("选择目的地")
        c.wait("> ..")
        c.label("新建目录")
        c.wait("目录名称")
        c.send("新 目录")
        c.label("确定", last=True)
        c.wait("选择目的地")
        c.wait("> ..")
        target = folder / "新 目录"
        assert target.is_dir()
        c.label("确定", last=True)
        c.wait("仅当前项   1 项")
        c.label("确定", last=True)
        c.wait("解压到 · 完成")
        assert {v.name: v.read_bytes() for v in target.iterdir()} == {
            "打印机.cat": DRIVER["Drivers/x64/打印机.cat"]
        }
        c.label("关闭")
        c.send("q")
        finish(c)
        record(c, out, "open-picker")
        print(
            "bare startup, Ctrl+O, path clipboard, drive chooser, cancel, mkdir, current CAT only"
        )
    finally:
        c.close()


def inert_text(exe, d, out):
    archive = d / "被动预览.zip"
    text = b"Taba inert preview \x1b[2J \x1b]0;do-not-apply\x07 end."
    make_zip(archive, [("安全预览.txt", text), ("程序.exe", b"inert")])
    c = TabaPty(exe, archive)
    try:
        c.wait("安全预览.txt")
        c.label("安全预览.txt", double=True)
        c.wait("Taba inert preview")
        assert "�[2J" in c.text and "�]0;do-not-apply� end." in c.text, c.text
        c.label("关闭")
        c.label("程序.exe", double=True)
        c.wait("仅预览纯文本")
        c.label("关闭")
        c.send("q")
        finish(c)
        record(c, out, "preview")
        assert "\x1b]0;do-not-apply" not in "".join(c.raw)
        print("preview escaped control bytes and refused an executable suffix")
    finally:
        c.close()


def mixed_route(exe, d, out):
    file = d / "打印机驱动.zip"
    c = TabaPty(exe, file, bare=True)
    try:
        c.wait("+ Drivers")
        c.keys(ENTER, DOWN, ENTER)
        c.wait("打印机.cat")
        c.keys(SPACE)
        c.click(2, c.at("打印机.inf")[1])
        c.wait("已选 2 项")
        c.send(F6)
        c.wait("已选条目")
        c.keys(CTRL_L)  # An editor must not dispatch a global action.
        c.send("\x01")
        dest = d / "混合 输出"
        c.send(str(dest))
        c.wait("混合 输出")
        # Shrinking and restoring an open form must not lose text or selection.
        c.resize(51, 16)
        c.wait("请调整终端")
        c.send(ENTER)
        assert not dest.exists()
        c.resize(130, 35)
        c.wait("混合 输出")
        c.wait("已选条目")
        assert not dest.exists()
        c.label("确定", last=True)
        c.wait("完成 2")
        c.label("关闭")
        expected = {
            k.split("/")[-1]: v
            for k, v in DRIVER.items()
            if k.startswith("Drivers/x64/") and not k.endswith(".txt")
        }
        assert {p.name: p.read_bytes() for p in dest.iterdir()} == expected
        print(
            "mixed: Space + mark column + F6 + resized form + confirm click, CAT and INF only",
            [digest(dest / k) for k in sorted(expected)],
        )
        c.keys(F6)
        c.wait("已选条目")
        c.send(str(dest))
        c.send(ENTER)
        c.wait("文件冲突")
        c.send(CTRL_C)
        c.wait("解压到 · 已取消")
        c.send(ENTER)
        assert {p.name: p.read_bytes() for p in dest.iterdir()} == expected
        assert not list(d.glob(".taba-*"))
        print("cancelled at collision with Ctrl+C, contents unchanged")
        c.keys(F6)
        c.wait("已选条目")
        c.send(str(dest))
        c.send(ENTER)
        c.wait("文件冲突")
        c.label("应用到后续同类冲突")
        c.label("跳过")
        c.wait("跳过 2")
        assert {p.name: p.read_bytes() for p in dest.iterdir()} == expected
        c.label("关闭")
        c.keys(F6)
        c.wait("已选条目")
        c.send(str(dest))
        c.send(ENTER)
        c.wait("文件冲突")
        c.label("应用到后续同类冲突")
        c.label("自动改名")
        c.wait("改名 2")
        c.label("关闭")
        for name, data in expected.items():
            p = dest / name
            assert p.with_stem(p.stem + " (1)").read_bytes() == data
        print("asked again in next task: apply all, skip 2, rename 2 verified")
        for name in expected:
            (dest / name).write_bytes(b"existing sentinel")
        c.keys(F6)
        c.wait("已选条目")
        c.send(str(dest))
        c.send(TAB * 3 + LEFT + TAB + ENTER)
        c.wait("确认覆盖同名文件")
        c.send(ENTER)
        c.wait("已选条目")
        for name in expected:
            assert (dest / name).read_bytes() == b"existing sentinel"
        c.label("确定", last=True)
        c.wait("确认覆盖同名文件")
        c.label("[覆盖]", last=True)
        c.wait("完成 2")
        c.label("关闭")
        for name, data in expected.items():
            assert (dest / name).read_bytes() == data
            assert (dest / name).with_stem(
                Path(name).stem + " (1)"
            ).read_bytes() == data
        print(
            "blanket overwrite: safe default, preserved both old sentinels, then explicit consent and both hashes verified"
        )
        c.send("q")
        finish(c)
        record(c, out, "mixed")
    finally:
        c.close()


def edits_and_hits(exe, d, out):
    arc = d / "行测试.zip"
    # No active code, only UTF-8 text. The visual order is numeric.
    files = [
        (f"{i:03d} 日本語 e\u0301-😀.txt", f"Taba line {i}".encode())
        for i in range(200)
    ]
    make_zip(arc, files)
    c = TabaPty(exe, arc)
    try:
        c.wait("000 日本語")
        c.send(CTRL_L)
        c.send(ESC + "[200~m q\r\n🚀中文" + ESC + "[3~" + ESC + "[201~")
        c.wait("m q🚀中文[3~")
        assert "关闭菜单" not in c.text
        c.send(ESC)
        c.wait("转到 刷新")
        # Host swallows right button: no packet, same context menu from 操作.
        c.label("操作 ▾")
        c.wait("定位所在目录")
        c.label("关闭菜单")

        # Read the in-app session counters. Opening 操作 should never be
        # mistaken for a host-delivered right button pair.
        def read_mouse_status(right, size):
            c.send(ESC + "OP")
            c.wait(f"终端 {size}")
            c.wait(f"右键 {right}/{right}")
            c.wait("双击行")
            lines = c.text.splitlines()
            pair = next(row.strip() for row in lines if "本次按下" in row)
            totals = next(row.strip() for row in lines if "双击行" in row)
            print(f"事件计数 {size}  {pair}  {totals}")
            if right == 4:
                c.resize(112, 32)
                c.wait("终端 112 × 32")
                c.wait("右键 4/4")
                c.resize(100, 28)
                c.wait("终端 100 × 28")
                c.wait("右键 4/4")
                print("帮助保持打开时尺寸更新，右键计数不变")
            c.send(ESC)
            c.wait("转到 刷新")
            return totals

        read_mouse_status(0, "80 × 24")
        c.label("000 日本語", right=True)
        c.wait("定位所在目录")
        c.label("关闭菜单")
        read_mouse_status(1, "80 × 24")
        c.wait("已选 1 项")
        c.send(ESC)
        c.wait("已选 0 项")
        c.send(HOME + DOWN)
        x, y = c.at("002 日本語")
        c.send(emit(4, x, y) + emit(0, x, y, True))
        c.wait("已选 3 项")
        c.send(ESC)
        c.wait("已选 0 项")
        c.send(
            emit(0, x, y) + emit(0, x, y, True) + emit(16, x, y) + emit(0, x, y, True)
        )
        c.wait("已选 0 项")
        assert "纯文本" not in c.text
        c.send(ESC)
        c.send(HOME + DOWN + ESC + "[1;2B")
        c.wait("已选 2 项")
        c.send(ESC)
        c.wait("已选 0 项")
        print(
            "SGR Shift-click from cursor, Ctrl-click on same row without opening, Shift+Down"
        )
        for cols, rows in [(80, 24), (121, 37), (80, 24)]:
            if (cols, rows) != c.child.getwinsize()[::-1]:
                c.resize(cols, rows)
                time.sleep(0.65)
                c.wait(" Taba  │")
                c.wait("F10 退出")
            c.send(HOME)
            c.wait("000 日本語")
            c.send(emit(65, 11, 9))
            c.wait("002 日本語")
            time.sleep(0.2)
            line = rows - 4
            with c.guard:
                current = c.screen.display[line]
                header = c.screen.display[4]
            match = re.search(r"(\d{3}) 日本語", current)
            assert match is not None, c.text
            n = int(match[1])
            c.click(2, line)
            c.wait("已选 1 项")
            c.click(12, line, True)
            c.wait("关闭菜单")
            c.label("关闭菜单")
            c.click(15, line)
            c.click(15, line)
            c.wait(f"Taba line {n}")
            c.label("关闭")
            c.send(ESC)
            c.wait("已选 0 项")
            x = wcswidth(header[: header.index("│")])
            c.send(emit(0, x, 4) + emit(32, x + 2, 4) + emit(0, x + 2, 4, True))
            with c.guard:
                header = c.screen.display[4]
            assert wcswidth(header[: header.index("│")]) == x + 2, (header, x)
            c.send(
                emit(0, cols - 1, 6)
                + emit(32, cols - 1, line - 1)
                + emit(0, cols - 1, line - 1, True)
            )
            c.wait("199 日本語")
            print(
                f"{cols}x{rows} CJK + combining + emoji, visible last row #{n:03d}, preview, right click, column drag, thumb to end"
            )
        c.send(HOME)
        c.wait("000 日本語")
        # A deactivated window is a separate interaction, even at identical coordinates.
        x, y = c.at("[解压到]")
        c.send(emit(0, x, y) + ESC + "[O" + ESC + "[I" + emit(0, x, y, True))
        assert "提取范围" not in c.text
        # Split a pointer capture with a resize, then release over the same logical field.
        x, y = c.at("[解压到]")
        c.send(emit(0, x, y))
        c.resize(100, 28)
        c.wait("F10 退出")
        time.sleep(0.8)
        c.send(emit(0, x, y, True))
        assert "提取范围" not in c.text
        c.send(emit(0, x, y) + emit(32, 17, 8) + emit(0, 17, 8, True))
        assert "提取范围" not in c.text
        counts = read_mouse_status(4, "100 × 28")
        assert "双击行 3" in counts and "滚轮 3" in counts
        assert int(re.search(r"拖动 (\d+)", counts)[1]) >= 6
        assert int(re.search(r"尺寸变化 (\d+)", counts)[1]) >= 3
        c.keys("q")
        finish(c)
        record(c, out, "resize")
        print(
            "bracketed paste, host-withheld right-click fallback, focus, horizontal wheel, resize and drag-off release passed"
        )
    finally:
        c.close()


def cancel_exit(exe, d, out):
    work = d / "取消"
    work.mkdir()
    src = work / "压缩样本.bin"
    with src.open("xb") as f:
        for _ in range(28):
            f.write(os.urandom(1 << 20))
    before = digest(src)
    c = TabaPty(exe, work)
    try:
        c.wait(src.name)
        for cancel in [CTRL_C, F10]:
            c.send(F2)
            c.wait("文件名")
            c.send(ENTER)
            c.wait("任务进度")
            c.send(LEFT + LEFT + SPACE)
            c.wait("已暂停")
            c.label("返回列表")
            c.wait("任务进行中")
            c.send(F8)
            c.wait("已暂停")
            c.send(F10)
            c.wait("任务尚未结束")
            c.send(ENTER)
            c.wait("已暂停")
            baseline = counters(c.child)
            time.sleep(0.45)
            after = counters(c.child)
            assert baseline["read"] == after["read"], [baseline, after]
            print(
                f"paused, returned to list and reopened task, default return on exit, Win32 bytes read stable at {after['read']}"
            )
            c.send(cancel)
            if cancel == CTRL_C:
                c.wait("添加 · 已取消")
                c.send(ENTER)
            else:
                c.wait("任务尚未结束")
                c.label("取消并退出")
                finish(c)
                record(c, out, "cancel-exit")
            assert digest(src) == before and list(work.iterdir()) == [src]
        print(
            "cancelled paused work via Ctrl+C and via F10 confirmation, exit 0, no residual files"
        )
    finally:
        c.close()


def run(exe, record):
    with tempfile.TemporaryDirectory(prefix="输入 测试-", dir=ROOT / "qa") as td:
        d = Path(td)
        out = ROOT / "evidence/conpty" if record else None
        if out:
            out.mkdir(parents=True, exist_ok=True)
        make_zip(d / "打印机驱动.zip", DRIVER.items())
        recover_modes(exe, d)
        open_and_picker(exe, d, out)
        inert_text(exe, d, out)
        mixed_route(exe, d, out)
        edits_and_hits(exe, d, out)
        cancel_exit(exe, d, out)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", type=Path, default=ROOT / "target/release/taba.exe")
    ap.add_argument("--record", action="store_true")
    args = ap.parse_args()
    run(args.exe.resolve(), args.record)
