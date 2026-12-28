"""Check real ConPTY task checkpoints during test and extract, via both input routes."""

import argparse
import json
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from console_probes import counters
from fixtures import BASE, digest
from interactive import F6, F7, LEFT, RIGHT, SPACE, Session
from pty_test import ROOT


def fixture(exe, d):
    source = d / "数据.bin"
    # A large enough LZMA2 stream for multiple observable read checkpoints.
    table = bytes(i % 16 for i in range(256))
    with source.open("xb") as fp:
        for _ in range(48):
            fp.write(os.urandom(1048576).translate(table))
    archive = d / "测试.7z"
    env = dict(
        os.environ,
        PATH=str(Path(os.environ["WINDIR"]) / "System32"),
        TMP=str(d),
        TEMP=str(d),
    )
    answer = subprocess.run(
        [
            exe,
            "create",
            archive,
            source,
            "--level",
            "fast",
            "--dict-size",
            "1MiB",
            "--json",
        ],
        cwd=d,
        env=env,
        capture_output=True,
        stdin=subprocess.DEVNULL,
        timeout=120,
    )
    assert (
        answer.returncode == 0
        and not answer.stderr
        and json.loads(answer.stdout)["status"] == "ok"
    )
    return archive, digest(source)


def verify_task(c, operation, cancel):
    before = counters(c.child)["read"]
    if operation == "测试":
        c.toolbar(operation, F7)
    else:
        c.toolbar(operation, F6)
        c.wait("目的地")
        c.set_field("目的地", "读回")
        c.ok()
    c.wait("任务进度")
    started = time.monotonic()
    while counters(c.child)["read"] - before < 262144:
        assert time.monotonic() - started < 8, c.text
        time.sleep(0.004)
    if c.mouse:
        c.wait("[暂停]")
        c.label("[暂停]")
    else:
        c.send(LEFT + LEFT + SPACE)
    c.wait("已暂停")
    time.sleep(0.08)
    row = next(s for s in c.text.splitlines() if "读写" in s)
    start = counters(c.child)["read"]
    time.sleep(0.36)
    end = counters(c.child)["read"]
    assert start == end and row in c.text, (operation, start, end, c.text)
    if cancel:
        c.button("取消任务", (RIGHT, RIGHT, RIGHT, SPACE))
        c.wait(operation + " · 已取消")
    else:
        c.button("继续", (SPACE,))
        c.wait(operation + " · 完成", 60)
        assert counters(c.child)["read"] > end
    c.dismiss()
    suffix = "取消" if cancel else "恢复并完成"
    c.step(
        f"{operation} 实际读入 {start - before:,} 字节后暂停，360 ms 进程读取计数 {start} → {end}，{suffix}"
    )


def run(exe, record):
    with tempfile.TemporaryDirectory(prefix="实测任务-", dir=BASE) as td:
        folder = Path(td)
        archive, expected = fixture(exe, folder)
        original = digest(archive)
        for mouse in [True, False]:
            d = folder / ("task-mouse" if mouse else "task-keys")
            d.mkdir()
            source = d / archive.name
            shutil.copyfile(archive, source)
            c = Session(exe, d, mouse)
            try:
                c.wait(source.name)
                c.enter(source.name)
                c.wait("数据.bin")
                for op in ["测试", "解压到"]:
                    for cancel in [True, False]:
                        verify_task(c, op, cancel)
                        assert original == digest(source)
                        assert not list(d.glob(".taba-*"))
                        dest = d / "读回"
                        if op == "解压到" and not cancel:
                            assert digest(dest / "数据.bin") == expected
                        else:
                            assert not dest.exists()
                c.quit()
                if record:
                    c.record(ROOT / "evidence" / "conpty" / (d.name + ".cast"))
            finally:
                c.stop()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    run(args.exe.resolve(), args.record)
