"""Real taba.exe with its own Windows ConPTY and no shell. Records output only.
Install pywinpty, pyte and wcwidth under .work/py as described in docs/manual.md.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import secrets
import subprocess
import sys
import time
import zipfile
from pathlib import Path

from check_files import tree
from fixtures import DRIVER, digest
from pty_test import ROOT, TabaPty, wcswidth
from route1 import BACK, DOWN, ENTER, ESC, F6, RIGHT, SPACE, TAB, UP, check

HOME = ESC + "[H"
END = ESC + "[F"
LEFT = ESC + "[D"
PGDN = ESC + "[6~"
SHIFT_TAB = ESC + "[Z"
F2 = ESC + "OQ"
F3 = ESC + "OR"
F4 = ESC + "OS"
F7 = ESC + "[18~"
F8 = ESC + "[19~"
DEL = ESC + "[3~"
ALT_ENTER = ESC + ENTER
SGR = re.compile(r"(?:\x1b\[<\d+;\d+;\d+[Mm])+\Z")


class Session(TabaPty):
    def __init__(self, exe, d, mouse, cols=80, rows=24):
        self.mouse = mouse
        self.notes = []
        self.directory = d
        self.protected = []
        self.allow_text = False
        self.exe = exe
        self.keys_sent = self.mouse_sent = 0
        super().__init__(exe, d, cols, rows)

    @property
    def text(self):
        visible = super().text
        for value in self.protected:
            visible = visible.replace(value, "<masked>")
        return visible

    def send(self, s, delay=0.085):
        if self.allow_text:
            assert all(ch.isprintable() or ch == "\u200d" for ch in s)
        elif self.mouse:
            assert SGR.fullmatch(s), "non-mouse command"
            self.mouse_sent += 1
        else:
            assert not SGR.fullmatch(s), "unexpected pointer"
            self.keys_sent += 1
        super().send(s, delay)

    def stop(self):
        if self.child.isalive():
            # Failure cleanup is not counted as part of the route.
            self.mouse = False
            self.close()
        else:
            self.reader.join(2)

    def free_text(self, s):
        self.allow_text = True
        try:
            self.send(s, 0.25)
        finally:
            self.allow_text = False

    def password(self, s):
        self.protected.append(s)
        if "[x] 临时显示密码" in self.text:
            raise AssertionError("unexpected unmasked input")
        self.free_text(s)
        if s in "".join(self.raw) or s in super().text:
            raise AssertionError("unsafe password rendering")

    def record_redacted(self, name, protected):
        for value in protected:
            if value in "".join(self.raw) or value in super().text:
                raise AssertionError("secret was rendered")
        self.record(name)

    def step(self, msg):
        self.notes.append(msg)
        print(self.directory.name, msg, flush=True)

    def row(self, name):
        with self.guard:
            lines = self.screen.display
        for y in range(5, len(lines) - 3):
            if name in lines[y]:
                return y
        raise AssertionError(f"missing file row {name}\n{self.text}")

    def goto(self, name):
        assert not self.mouse
        self.send(HOME)
        for _ in range(200):
            with self.guard:
                lines = self.screen.display
            for i in range(5, len(lines) - 3):
                if name in lines[i]:
                    n = next(
                        i
                        for i, row in enumerate(lines[5:-3], start=5)
                        if row.lstrip().startswith(">")
                    )
                    if i != n:
                        self.send((DOWN if i > n else UP) * abs(i - n), 0.18)
                    self.current(name)
                    return
            self.send(PGDN)
        raise AssertionError("target not visible")

    def current(self, name):
        with self.guard:
            line = self.screen.display[self.row(name)]
        assert line.startswith(">"), (name, line)

    def show_row(self, name):
        for _ in range(8):
            try:
                return self.row(name)
            except AssertionError:
                self.send(ESC + "[<65;27;15M")
        return self.row(name)

    def enter(self, name):
        if self.mouse:
            self.show_row(name)
            self.label(name, double=True, last=True)
        else:
            self.goto(name)
            self.send(ENTER)

    def mark(self, name):
        if self.mouse:
            self.click(2, self.show_row(name))
        else:
            self.goto(name)
            self.send(SPACE)

    def up(self):
        if self.mouse:
            self.click(9, 3)
        else:
            self.send(BACK)

    def toolbar(self, label, key):
        if self.mouse:
            self.label("[" + label + "]")
        else:
            self.send(key)

    def button(self, label, keys=(ENTER,)):
        if self.mouse:
            self.label(label, last=True)
        else:
            self.keys(*keys)

    def ok(self):
        self.button("确定")

    def dismiss(self):
        self.wait("<关闭>")
        if self.mouse:
            self.label("<关闭>")
        else:
            self.send(ENTER)
        assert "<关闭>" not in self.text, self.text

    def menu(self, tab, label, count):
        if self.mouse:
            self.label(["文件", "命令", "工具", "选项", "帮助"][tab])
            self.wait("关闭菜单")
            self.label(label)
        else:
            self.keys("m", *([RIGHT] * tab), *([DOWN] * count), ENTER)

    def set_field(self, name, text):
        if self.mouse:
            with self.guard:
                rows = self.screen.display
            y = next(i for i, r in enumerate(rows) if name in r and "清空" in r)
            self.click(wcswidth(rows[y][: rows[y].index("清空")]) + 1, y)
        self.free_text(text)

    def quit(self):
        self.menu(0, "退出", 8)
        self.reader.join(4)
        assert not self.child.isalive(), "exit failed"
        joined = "".join(self.raw)
        assert all(
            x in joined
            for x in (
                ESC + "[?1049h",
                ESC + "[?2004h",
                ESC + "[?2004l",
                ESC + "[?25h",
                ESC + "[?1049l",
            )
        )
        assert "?1003;1006l" in joined or "?1003l" in joined
        assert self.child.exitstatus == 0
        assert self.keys_sent == 0 if self.mouse else self.mouse_sent == 0
        self.step(
            f"退出码 0，关闭鼠标和括号粘贴，恢复主屏及光标。键盘命令 {self.keys_sent}，鼠标事件组 {self.mouse_sent}"
        )


def driver(c, base_only=False):
    c.wait("打印机驱动.zip")
    if base_only:
        c.menu(3, "捕获鼠标", 3)
        c.wait("鼠标已关闭")
    if base_only:
        c.keys(*([DOWN] * 5), ENTER)
    else:
        c.enter("打印机驱动.zip")
    c.wait("+ Drivers")
    if base_only:
        c.keys(ENTER, DOWN, ENTER)
    else:
        c.enter("Drivers")
        c.wait("+ x64")
        c.enter("x64")
    c.wait("打印机.cat")
    if base_only:
        c.keys(SPACE, DOWN, SPACE)
    else:
        c.mark("打印机.cat")
        c.mark("打印机.inf")
    c.wait("已选 2 项")
    if c.mouse:
        c.label("打印机.cat", right=True)
        c.wait("关闭菜单")
        c.label("解压到  Alt")
    elif base_only:
        c.menu(1, "解压到", 1)
    else:
        c.send(F6)
    c.wait("已选条目")
    assert "起点 /Drivers/x64" in c.text and "2 项" in c.text
    c.button("浏览", (TAB, ENTER))
    c.wait("选择目的地")
    to = "第二次" if base_only else "输出"
    if c.mouse:
        c.label(to, last=True)
        c.ok()
    else:
        c.keys(*([DOWN] * (1 if base_only else 3)), SPACE)
    c.wait("已选条目")
    assert to in c.text, c.text
    c.ok()
    c.wait("完成 2")
    c.dismiss()
    for _ in range(3):
        if base_only:
            c.menu(0, "上一级", 2)
        else:
            c.up()
    c.wait("打印机驱动.zip")
    c.current("打印机驱动.zip")
    actual = check(c.directory / to)
    c.step(f"场景 1，{to} 只有 x64 CAT 和 INF，SHA-256 {actual}，返回定位通过")


def package(c, ext):
    d = c.directory
    c.menu(2, "取消全选", 3)
    c.mark("素材")
    c.mark("说明.txt")
    c.wait("已选 2 项")
    c.toolbar("添加", F2)
    c.wait("2 个来源")
    name = d.name + "." + ext
    assert d.name + ".zip" in c.text
    if ext == "7z":
        if c.mouse:
            c.label("压缩格式")
            c.label("  7z")
        else:
            c.keys(TAB, TAB, TAB, RIGHT, TAB, TAB, TAB)
        c.wait(name)
    c.ok()
    c.wait("添加 · 完成", 30)
    c.dismiss()
    c.current(name)
    c.toolbar("测试", F7)
    c.wait("完整性测试通过")
    c.dismiss()
    c.toolbar("信息", ALT_ENTER)
    c.wait("压缩包信息")
    assert "12 条目" in c.text, c.text
    c.dismiss()
    if c.mouse:
        c.enter(name)
    else:
        c.send(ENTER)
    c.wait("»")
    c.wait("+ 素材")
    c.wait("说明.txt")
    c.up()
    c.wait("打印机驱动.zip")
    c.current(name)
    result = d.parent / (d.name + "-" + ext)
    subprocess.run(
        [str(c.exe), "extract", d / name, "--dest", result],
        cwd=ROOT,
        capture_output=True,
        timeout=30,
        check=True,
    )
    assert tree(result / "素材") == tree(d / "素材")
    assert digest(result / "说明.txt") == digest(d / "说明.txt")
    assert len(list(result.iterdir())) == 2
    c.step(f"场景 2，{name} 刷新定位、测试、信息、打开，CLI 解出目录和所有文件哈希一致")


def search(c):
    d = c.directory
    start = time.monotonic()
    c.enter("大型.zip")
    c.wait("文書 000001", 20)
    launch = round((time.monotonic() - start) * 1000)
    if c.mouse:
        c.label("名称 ↑")
    else:
        c.keys(TAB, TAB, TAB, TAB, ENTER)
    c.wait("文書 099998")
    if c.mouse:
        c.send(ESC + "[<65;40;13M")
    else:
        c.send(PGDN)
    c.toolbar("查找", F3)
    c.wait("在包内递归查找")
    c.free_text("目标说明")
    c.ok()
    c.wait("递归查找 “目标说明”")
    c.wait("资料/日本語/目标说明.txt")
    c.toolbar("查看", F4)
    c.wait("安全なテキスト")
    if c.mouse:
        c.send(ESC + "[<65;25;12M")
        c.label("复制")
    else:
        c.keys(PGDN, TAB, ENTER, SHIFT_TAB)
    c.dismiss()
    c.toolbar("解压到", F6)
    c.wait("全部可见结果")
    c.wait("输出  资料/日本語/目标说明.txt")
    cross = d / "跨目录"
    c.set_field("目的地", str(cross))
    c.ok()
    c.wait("完成 1")
    c.dismiss()
    if c.mouse:
        c.label("操作 ▾")
        c.wait("关闭菜单")
        c.label("定位所在目录")
    else:
        c.menu(1, "定位所在目录", 7)
    c.wait("» \\资料\\日本語")
    c.mark("目标说明.txt")
    c.wait("已选 1 项")
    c.toolbar("解压到", F6)
    c.wait("已选条目")
    c.wait("输出  目标说明.txt")
    flat = d / "定位提取"
    c.set_field("目的地", str(flat))
    c.ok()
    c.wait("完成 1")
    c.dismiss()
    expected = hashlib.sha256(
        ("安全なテキスト • Taba 说明\n" * 200).encode()
    ).hexdigest()
    assert tree(flat) == {"目标说明.txt": expected}
    assert tree(cross) == {
        "资料/": "directory",
        "资料/日本語/": "directory",
        "资料/日本語/目标说明.txt": expected,
    }
    for _ in range(3):
        c.up()
    c.wait("删除副本.zip")
    if c.mouse:
        c.label("名称 ↓")
    else:
        c.keys(TAB, TAB, TAB, TAB, ENTER)
    c.wait("名称 ↑")
    c.step(
        f"场景 3，打开大包含操作延迟 {launch} ms，排序、滚动、递归查找、预览、复制、跨目录与定位后提取 SHA-256 {expected}"
    )


def remove_entry(c):
    d = c.directory
    file = d / "删除副本.zip"
    initial = digest(file)
    c.enter("删除副本.zip")
    c.wait("+ Drivers")
    c.enter("Drivers")
    c.wait("+ x64")
    c.enter("x64")
    c.wait("打印机.inf")
    c.mark("打印机.inf")
    c.toolbar("删除", DEL)
    c.wait("从压缩包移除")
    c.button("确认删除", (TAB, ENTER))
    c.wait("再次确认删除")
    c.button("取消")
    c.button("取消", (ESC,))
    assert digest(file) == initial
    c.toolbar("删除", DEL)
    c.wait("从压缩包移除")
    c.button("确认删除", (TAB, ENTER))
    c.wait("再次确认删除")
    c.button("确认删除", (TAB, ENTER))
    c.wait("删除 · 完成", 25)
    c.dismiss()
    c.wait("打印机.cat")
    assert "打印机.inf" not in c.text
    with zipfile.ZipFile(file) as z:
        assert z.testzip() is None
        assert {k: z.read(k) for k in z.namelist()} == {
            k: v for k, v in DRIVER.items() if k != "Drivers/x64/打印机.inf"
        }
    assert digest(d / "打印机驱动.zip") == initial
    for _ in range(3):
        c.up()
    c.wait("删除副本.zip")
    c.step(
        "场景 4，二次确认默认取消保持原哈希，随后仅从副本删除 x64 INF，独立校验保留内容及 ARM64 INF"
    )


def pause(c, cancel):
    if c.mouse:
        c.wait("[暂停]")
        c.label("[暂停]")
    else:
        c.wait("任务进度")
        c.send(LEFT + LEFT + SPACE)
    c.wait("已暂停", 10)

    def measure():
        return next(line for line in c.text.splitlines() if "读写" in line).strip(" │")

    before = measure()
    time.sleep(0.45)
    assert before == measure(), "work advanced while paused"
    c.step(f"后端暂停 450 ms 计数稳定，{before}")
    if c.mouse:
        c.label("详情")
        c.wait("任务详情")
        c.dismiss()
    else:
        c.keys(RIGHT, ENTER)
        c.wait("任务详情")
        c.dismiss()
        c.keys(LEFT)
    if cancel:
        c.button("取消任务", (RIGHT, RIGHT, RIGHT, SPACE))
        c.wait("添加 · 已取消")
        c.dismiss()
    else:
        c.button("继续", (SPACE,))
        c.wait("添加 · 完成", 90)
        c.dismiss()


def encrypted(c, protected):
    d = c.directory
    src = d / "随机数据.bin"
    digest_before = digest(src)
    pw = secrets.token_hex(14)
    wrong = secrets.token_hex(14)
    protected.extend((pw, wrong))
    c.menu(2, "取消全选", 3)
    c.mark(src.name)
    c.wait("已选 1 项")
    c.toolbar("添加", F2)
    c.wait("1 个来源")
    if c.mouse:
        c.label("压缩格式")
        c.label("  7z")
        c.label("字典、分卷与密码")
        c.wait("自定义容量")
        c.label("字典上限", last=True)
        c.label("  1 MiB")
        c.label("自定义容量")
    else:
        c.keys(TAB, TAB, TAB, RIGHT, TAB, TAB, ENTER, RIGHT, RIGHT, TAB, TAB)
    c.wait("自定义容量")
    c.wait("‹ 1 MiB ›")
    c.free_text("8")
    c.wait("‹ 自定义 ›")
    c.button("设置密码", (TAB, TAB))
    c.password(pw)
    c.button("确认密码", (TAB,))
    c.password(pw)
    if c.mouse:
        c.label("[ ] 加密文件名", last=True)
    else:
        c.keys(TAB, TAB, SPACE, TAB)
    c.wait("[x] 加密文件名")
    c.ok()
    c.wait("文件名加密")
    c.wait("随机数据.7z.001")
    c.ok()
    pause(c, False)
    parts = sorted(d.glob("随机数据.7z.*"))
    lengths = [p.stat().st_size for p in parts]
    assert (
        len(parts) >= 3
        and all(n == 8 << 20 for n in lengths[:-1])
        and 0 < lengths[-1] <= 8 << 20
    ), lengths
    c.current("随机数据.7z.001")
    c.toolbar("测试", F7)
    c.wait("请输入密码")
    c.button("取消", (ESC,))
    c.wait("已取消密码输入")
    second = parts[1]
    saved = second.with_suffix(".saved")
    second.rename(saved)
    try:
        c.toolbar("测试", F7)
        c.wait("缺少分卷")
        c.wait("随机数据.7z.002")
        c.dismiss()
    finally:
        saved.rename(second)
    c.toolbar("测试", F7)
    c.wait("请输入密码")
    c.password(wrong)
    c.ok()
    c.wait("请重试密码")
    c.password(pw)
    c.ok()
    c.wait("完整性测试通过", 45)
    c.dismiss()
    c.enter("随机数据.7z.001")
    c.wait("请输入密码")
    c.password(pw)
    c.ok()
    c.wait("»")
    c.wait("随机数据.bin")
    c.mark("随机数据.bin")
    c.wait("已选 1 项")
    c.toolbar("解压到", F6)
    c.wait("已选条目")
    c.set_field("目的地", str(d))
    c.ok()
    c.wait("请输入密码")
    c.password(pw)
    c.ok()
    c.wait("文件冲突")
    assert "<取消>" in c.text
    c.button("自动改名", (TAB, TAB, ENTER))
    c.wait("改名 1", 60)
    c.dismiss()
    assert digest(src) == digest_before == digest(d / "随机数据 (1).bin")
    c.up()
    c.wait("打印机驱动.zip")
    c.step(
        f"场景 4，加密文件名、字典 1 MiB、卷长 {lengths}，缺卷、口令取消、错密重试、冲突改名和哈希核对通过"
    )
    c.menu(2, "取消全选", 3)
    c.mark(src.name)
    c.wait("已选 1 项")
    c.toolbar("添加", F2)
    c.wait("1 个来源")
    c.set_field("文件名", "中断试验.zip")
    c.ok()
    pause(c, True)
    assert not (d / "中断试验.zip").exists()
    assert not list(d.glob(".taba-*"))
    assert digest_before == digest(src)
    c.step("场景 4，暂停后取消，未发布目标，来源哈希不变，无暂存残留")


def extras(c):
    c.wait("打印机驱动.zip")
    if c.mouse:
        c.label("更多 ▾")
        c.wait("关闭菜单")
        c.label("关闭菜单")
        c.label("操作 ▾")
        c.wait("关闭菜单")
        c.label("关闭菜单")
        c.label("文件")
        c.send(ESC + "[<35;10;2M")
        c.wait("定位所在目录")
        c.label("关闭菜单")
    else:
        c.keys(ESC + "[21;2~")
        c.wait("关闭菜单")
        c.send(ESC)
    c.menu(2, "全选", 2)
    c.wait("已选 8 项")
    c.menu(2, "反选", 4)
    c.wait("已选 0 项")
    if c.mouse:
        c.label("素材")
    else:
        c.goto("素材")
    c.menu(2, "设置范围起点", 5)
    if c.mouse:
        c.label("输出")
    else:
        c.goto("输出")
    c.menu(2, "选择至当前行", 6)
    c.wait("已选 2 项")
    c.menu(2, "取消全选", 3)
    c.menu(2, "当前目录过滤", 7)
    c.wait("名称包含")
    c.free_text("驱动")
    c.ok()
    c.wait("当前目录 “驱动”")
    c.menu(2, "全选", 2)
    c.wait("已选 1 项")
    c.menu(2, "返回查找前", 8)
    c.wait("素材")
    c.wait("已选 0 项")
    if c.mouse:
        c.click(19, 3)
        c.wait("转到 取消")
    else:
        c.send("\x0c")
    c.free_text("素材")
    if c.mouse:
        # The keyboard hint in the footer also mentions 转到.
        c.label("转到 取消")
    else:
        c.send(ENTER)
    c.wait("日本語")
    c.wait("😀")
    # Use only history buttons on the mouse route.
    if c.mouse:
        c.click(1, 3)
    else:
        c.send(ESC + "[1;3D")
    c.wait("打印机驱动.zip")
    if c.mouse:
        c.click(5, 3)
    else:
        c.send(ESC + "[1;3C")
    c.wait("日本語")
    c.up()
    c.wait("打印机驱动.zip")
    # Select a path from session history, inspect it before committing.
    if c.mouse:
        c.label("历史")
    else:
        c.send(ESC + "[1;3B")
    c.wait("地址历史")
    if c.mouse:
        with c.guard:
            y = next(
                i
                for i, s in enumerate(c.screen.display)
                if s.strip(" │").startswith("> ") and s.strip(" │").endswith("\\素材")
            )
        c.click(8, y)
    else:
        c.send(ENTER)
    c.wait("转到 取消")
    assert "打印机驱动.zip" in c.text
    if c.mouse:
        c.label("转到 取消")
    else:
        c.send(ENTER)
    c.wait("日本語")
    c.up()
    c.wait("打印机驱动.zip")
    c.menu(3, "设置…", 0)
    c.wait("便携偏好")
    c.button("取消", (TAB, SHIFT_TAB, ESC))
    c.menu(3, "显示与排序", 1)
    c.wait("显示与排序")
    c.button("取消", (ESC,))
    if c.mouse:
        # Derive separator from the painted header. Cross-control releases must not activate.
        with c.guard:
            header = c.screen.display[4]
        x = wcswidth(header[: header.index("│")])
        c.send(f"{ESC}[<0;{x + 1};5M{ESC}[<32;{x + 4};5M{ESC}[<0;{x + 4};5m")
        with c.guard:
            header = c.screen.display[4]
        assert wcswidth(header[: header.index("│")]) == x + 3
        c.send(ESC + "[<0;6;3M" + ESC + "[<32;25;5M" + ESC + "[<0;25;5m")
        assert "添加到新压缩包" not in c.text
    else:
        c.menu(3, "显示与排序", 1)
        c.keys(TAB, TAB, TAB)
        c.free_text("30")
        c.ok()
    c.menu(3, "恢复默认布局", 2)
    c.menu(4, "按键与帮助", 0)
    c.wait("操作与快捷键")
    if c.mouse:
        c.send(ESC + "[<65;30;9M")
    else:
        c.send(PGDN)
    c.dismiss()
    c.menu(4, "关于 Taba", 1)
    c.wait("关于 Taba")
    c.dismiss()
    c.menu(2, "任务列表", 0)
    c.wait("任务列表")
    c.dismiss()
    c.step(
        "菜单切换、操作入口、全选、反选、范围、过滤、地址和历史、设置、列宽、帮助、关于、任务页通过"
    )


def run(exe, folder, record, cases, cols=80, rows=24):
    if not re.fullmatch(r"[\w -]+", folder):
        raise ValueError("invalid run name")
    d = ROOT / "qa" / folder
    names = {"mouse": "tui-mouse", "keys": "tui-keys", "basic": "tui-basic"}
    if d.exists():
        raise FileExistsError(d)
    subprocess.run(
        [
            sys.executable,
            str(ROOT / "scripts/fixtures.py"),
            folder,
            "--routes",
            *(names[v] for v in cases),
            "--large",
            "100000",
            "--mib",
            "24",
        ],
        check=True,
    )
    out = ROOT / "evidence" / "conpty" if record else d / "casts"
    out.mkdir(parents=True, exist_ok=True)
    results = []
    for case in cases:
        protected = []
        c = Session(exe, d / names[case], case == "mouse", cols, rows)
        try:
            if case == "basic":
                driver(c, True)
            else:
                extras(c)
                driver(c)
                package(c, "zip")
                package(c, "7z")
                search(c)
                remove_entry(c)
                encrypted(c, protected)
            c.quit()
            c.record_redacted(out / (names[case] + ".cast"), protected)
            results.append(
                dict(
                    route=case,
                    program_sha256=digest(exe),
                    columns=cols,
                    rows=rows,
                    host="Windows ConPTY (pywinpty)",
                    actions=c.notes,
                    keyboard_commands=c.keys_sent,
                    mouse_events=c.mouse_sent,
                    output=check(
                        c.directory / ("第二次" if case == "basic" else "输出")
                    ),
                )
            )
            (out / "routes.json").write_text(
                json.dumps(results, indent=2, ensure_ascii=False), encoding="utf8"
            )
        finally:
            c.stop()
    if len(results) > 1:
        assert all(v["output"] == results[0]["output"] for v in results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("folder")
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/taba.exe")
    parser.add_argument(
        "--cases",
        choices=["mouse", "keys", "basic"],
        nargs="+",
        default=["mouse", "keys", "basic"],
    )
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    run(args.exe.resolve(), args.folder, args.record, args.cases)
