"""Interrupt real per-file commits via Taba's own ConPTY, compare reported inventory."""

import argparse
import json
import os
import re
import tempfile
import threading
import time
import zipfile
from pathlib import Path

from fixtures import BASE, digest
from interactive import ENTER, ESC, F6, LEFT, SPACE, TAB, Session
from pty_test import ROOT, PtyProcess
from terminal_edges import F10, finish

N = 2400


def members(d):
    path = d / "分批交付.zip"
    with zipfile.ZipFile(path, "x") as z:
        for i in range(N):
            z.writestr(f"f{i:04}.txt", str(i).encode())
    return path, digest(path)


def wait_file(dest):
    start = time.monotonic()
    while not (dest / "f0003.txt").exists():
        assert time.monotonic() - start < 45, "no committed files"
        time.sleep(0.001)


def verify(source, before, dest, names):
    files = sorted(dest.iterdir())
    assert 4 <= len(files) < N
    assert sorted(names) == [f.name for f in files]
    for f in files:
        assert f.read_bytes() == str(int(f.stem[1:])).encode()
    assert digest(source) == before
    assert not list(dest.parent.rglob(".taba-*"))
    return len(files)


def cli(exe, d):
    source, before = members(d)
    dest = d / "已交付"
    env = dict(
        os.environ,
        PATH=str(Path(os.environ["WINDIR"]) / "System32"),
        TEMP=str(d),
        TMP=str(d),
    )
    p = PtyProcess.spawn(
        [str(exe), "extract", source.name, "--dest", dest.name, "--json"],
        cwd=str(d),
        env=env,
        backend="0",
        dimensions=(32, 4096),
    )
    data = []

    def pump():
        try:
            while True:
                data.append(p.read(8192))
        except (OSError, EOFError):
            pass

    reader = threading.Thread(target=pump, daemon=True)
    reader.start()
    try:
        wait_file(dest)
        p.write("\x03")
        reader.join(15)
        assert not p.isalive() and p.exitstatus == 130
        output = "".join(data)
        j = json.loads(output[output.index("{") :])
        assert j["status"] == "cancelled" and j["error"]["code"] == "cancelled"
        assert j["data"]["failed"] == [] and j["data"]["skipped"] == []
        n = verify(source, before, dest, j["data"]["completed"])
        print(
            f"CLI cancelled with exit 130 after {n}/{N} files. JSON matches every name and byte on disk."
        )
    finally:
        if p.isalive():
            p.terminate(force=True)
        reader.join(2)


def interactive(exe, d, mouse, record):
    source, before = members(d)
    dest = d / "已交付"
    c = Session(exe, d, mouse, cols=88, rows=30)
    try:
        c.wait(source.name)
        c.enter(source.name)
        c.wait("f0000.txt")
        c.toolbar("解压到", F6)
        c.wait("目的地")
        c.set_field("目的地", dest.name)
        c.ok()
        c.wait("任务进度")
        wait_file(dest)
        c.button("[暂停]", (LEFT + LEFT + SPACE,))
        c.wait("已暂停")
        c.wait("提交文件")
        published = list(dest.iterdir())

        def quit_from_list():
            if mouse:
                c.label("返回列表")
                c.wait("任务进行中")
                c.menu(0, "退出", 8)
            else:
                c.send(F10)
            c.wait("任务尚未结束")

        quit_from_list()
        c.button("返回任务")
        c.wait("已暂停")
        assert len(published) == len(list(dest.iterdir()))
        quit_from_list()
        c.button("取消并退出", (TAB, ENTER))
        c.wait("退出前核对", 15)
        c.wait("已有部分文件写入")
        names = set()
        start = time.monotonic()
        while True:
            names.update(re.findall(r"✓\s+(f[0-9]{4}\.txt)", c.text))
            if len(names) == len(published):
                break
            assert time.monotonic() - start < 15, (len(names), len(published), c.text)
            if mouse:
                x, y = c.at("退出前核对")
                c.send((ESC + f"[<65;{x + 2};{y + 3}M") * 3, 0.12)
            else:
                c.send(ESC + "[6~", 0.12)
        n = verify(source, before, dest, names)
        c.button("确认退出", (TAB, TAB, ENTER))
        finish(c)
        assert c.keys_sent == 0 if mouse else c.mouse_sent == 0
        print(
            f"{d.name} published {n}/{N}. Review list matches every name and byte. Terminated normally. Keys {c.keys_sent}, mouse {c.mouse_sent}."
        )
        if record:
            c.record(ROOT / "evidence/conpty" / (d.name + ".cast"))
    finally:
        c.stop()


def run(exe, record):
    with tempfile.TemporaryDirectory(dir=BASE, prefix="中断交付-") as tmp:
        folder = Path(tmp)
        for name in ["partial-cli", "partial-mouse", "partial-keys"]:
            d = folder / name
            d.mkdir()
            if name.endswith("cli"):
                cli(exe, d)
            else:
                interactive(exe, d, name.endswith("mouse"), record)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("exe", type=Path)
    p.add_argument("--record", action="store_true")
    args = p.parse_args()
    run(args.exe.resolve(), args.record)
