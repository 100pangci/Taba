import hashlib
import json
import sys
import time

from pty_test import ROOT, TabaPty

DOWN = "\x1b[B"
UP = "\x1b[A"
RIGHT = "\x1b[C"
ENTER = "\r"
SPACE = " "
TAB = "\t"
BACK = "\x7f"
ESC = "\x1b"
F6 = "\x1b[17~"


def check(folder):
    want = json.loads(
        (folder.parent.parent / "expected.json").read_text(encoding="utf8")
    )
    actual = {
        s.name: hashlib.sha256(s.read_bytes()).hexdigest() for s in folder.iterdir()
    }
    assert actual == want, actual
    return actual


def route(exe, d, mouse, recording=None):
    c = TabaPty(exe, d)
    try:
        c.wait("打印机驱动.zip")
        if mouse:
            c.label("打印机驱动.zip", double=True)
            c.wait("+ Drivers")
            c.label("Drivers", double=True, last=True)
            c.wait("+ x64")
            c.label("x64", double=True, last=True)
            c.wait("打印机.cat")
            for s in ("打印机.cat", "打印机.inf"):
                _, y = c.at(s)
                c.click(2, y)
            c.wait("已选 2 项")
            c.label("打印机.cat", right=True)
            c.wait("关闭菜单")
            c.label("解压到  Alt")
            c.wait("目的地")
            c.label("浏览")
            c.wait("选择目的地")
            c.label("输出", last=True)
            c.label("确定", last=True)
            c.wait("已选条目")
            assert "输出" in c.text, c.text
            c.label("确定", last=True)
            c.wait("完成 2")
            c.label("关闭")
            for _ in range(3):
                c.click(9, 3)
            c.wait("打印机驱动.zip")
            c.label("文件")
            c.wait("关闭菜单")
            c.label("退出")
        else:
            c.keys(DOWN, DOWN, DOWN, DOWN, ENTER)
            c.wait("+ Drivers")
            c.keys(ENTER, DOWN, ENTER)
            c.wait("打印机.cat")
            c.keys(SPACE, DOWN, SPACE, F6)
            c.wait("已选条目")
            c.keys(TAB, ENTER)
            c.wait("选择目的地")
            c.keys(DOWN, DOWN, DOWN, SPACE)
            c.wait("已选条目")
            assert "输出" in c.text
            c.keys(ENTER)
            c.wait("完成 2")
            c.keys(ENTER, BACK, BACK, BACK)
            c.wait("打印机驱动.zip")
            c.keys("q")
        time.sleep(0.4)
        assert not c.child.isalive(), "did not exit\n" + c.text
        print(d.name, check(d / "输出"))
        print("trailer", repr("".join(c.raw)[-130:]))
        if recording:
            c.record(recording)
    finally:
        c.close()


if __name__ == "__main__":
    import subprocess
    import uuid

    name = "first-" + uuid.uuid4().hex[:8]
    routes = ["tui-keys", "tui-mouse"]
    subprocess.run(
        [sys.executable, ROOT / "scripts/fixtures.py", name, "--routes", *routes],
        check=True,
    )
    for r in routes:
        route(
            ROOT / "target/release/taba.exe",
            ROOT / "qa" / name / r,
            "mouse" in r,
            ROOT / "qa" / name / f"{r}.cast",
        )
