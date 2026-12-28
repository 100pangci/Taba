"""Test host loss with an isolated ConPTY and the Taba executable only.

The Python test host exits with the console attached. No OS desktop events,
shell commands or termination signals are sent to the application.
"""

import ctypes
import json
import os
import subprocess
import sys
import tempfile
import time
import zipfile
from ctypes import wintypes
from pathlib import Path

from console_probes import counters
from fixtures import BASE, digest
from interactive import ENTER, F2, LEFT, SPACE
from pty_test import PtyProcess, TabaPty


def host(exe, work, step):
    if step.startswith("cli"):
        if step == "cli-create":
            args = ["create", "新包.7z", "输入.bin", "--format", "7z", "--json"]
        else:
            args = ["extract", "数据.zip", "--dest", "输出", "--json"]
        child = PtyProcess.spawn(
            [str(exe), *args],
            cwd=str(work),
            env=dict(
                os.environ,
                PATH=str(Path(os.environ["WINDIR"]) / "System32"),
                TEMP=str(work),
                TMP=str(work),
            ),
            dimensions=(24, 80),
            backend="0",
        )
        try:
            start = time.monotonic()
            while True:
                assert child.isalive() and time.monotonic() - start < 15
                if (
                    len(list(work.glob(".taba-*"))) == 1
                    and counters(child)["read"] >= 2 << 20
                ):
                    break
                time.sleep(0.0005)
            print(child.pid, flush=True)
            if sys.stdin.readline().strip() == "disconnect":
                os._exit(0)
        finally:
            child.close()
        return
    session = TabaPty(exe, work)
    try:
        session.wait("输入.bin")
        session.send(F2)
        session.wait("文件名")
        session.send(ENTER)
        session.wait("任务进度")
        session.send(LEFT + LEFT + SPACE)
        session.wait("已暂停")
        assert len(list(work.glob(".taba-*"))) == 1
        print(session.child.pid, flush=True)
        if sys.stdin.readline().strip() == "disconnect":
            os._exit(0)
    finally:
        session.close()


def test(exe, step):
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    k.OpenProcess.restype = wintypes.HANDLE
    k.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    k.WaitForSingleObject.restype = wintypes.DWORD
    k.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
    k.CloseHandle.argtypes = [wintypes.HANDLE]
    with tempfile.TemporaryDirectory(prefix="断开-", dir=BASE) as temp:
        work = Path(temp)
        src = work / "输入.bin"
        with src.open("xb") as f:
            for _ in range(36):
                f.write(os.urandom(1 << 20))
        original = digest(src)
        if step == "cli-extract":
            with zipfile.ZipFile(work / "数据.zip", "x") as archive:
                for n in range(3):
                    archive.write(src, arcname=f"内容-{n}.bin")
            original = digest(work / "数据.zip")
        host_proc = subprocess.Popen(
            [sys.executable, __file__, exe, "host", work, step],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        pid = int(host_proc.stdout.readline().strip())
        handle = k.OpenProcess(0x101000, False, pid)
        assert handle, ctypes.get_last_error()
        try:
            t = time.monotonic()
            host_proc.communicate(b"disconnect\n", timeout=15)
            assert host_proc.returncode == 0
            result = k.WaitForSingleObject(handle, 15000)
            code = wintypes.DWORD()
            assert k.GetExitCodeProcess(handle, ctypes.byref(code))
            print(
                step,
                "disconnected. Exit 0x%08x, wait result %d, %.1f ms"
                % (code.value, result, (time.monotonic() - t) * 1000),
            )
            assert result == 0
        finally:
            k.CloseHandle(handle)
        if step == "cli-extract":
            assert (
                digest(work / "数据.zip") == original and not (work / "输出").exists()
            )
        else:
            assert digest(src) == original
            assert not list(work.glob("*.zip")) and not list(work.glob("*.7z*"))
        leftovers = list(work.glob(".taba-*"))
        print(
            "Input hash unchanged. No published output. Remaining staging directories",
            len(leftovers),
        )
        assert not leftovers, "host loss left unpublished files"


def hard_stop(exe):
    """Kill only the writer we just spawned; verify detection on next open."""
    with tempfile.TemporaryDirectory(prefix="硬中断-", dir=BASE) as temp:
        parent = Path(temp)
        work = parent / "任务"
        work.mkdir()
        source = work / "测试输入.bin"
        with source.open("xb") as f:
            for _ in range(28):
                f.write(os.urandom(1 << 20))
        before = digest(source)
        env = dict(
            os.environ,
            PATH=str(Path(os.environ["WINDIR"]) / "System32"),
            TEMP=str(parent),
            TMP=str(parent),
        )
        proc = subprocess.Popen(
            [exe, "create", "临时.7z", source.name, "--format", "7z", "--json"],
            cwd=work,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:
            start = time.monotonic()
            while proc.poll() is None:
                if counters(proc)["read"] > 2 << 20 and list(
                    work.glob(".taba-*/taba.7z")
                ):
                    break
                assert time.monotonic() - start < 12
                time.sleep(0.002)
            assert proc.poll() is None
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=12)
        [stage] = list(work.glob(".taba-*"))
        note = stage / "Taba 暂存说明.txt"
        assert note.is_file() and source.name not in note.read_text("utf8")
        assert not (work / "临时.7z").exists() and digest(source) == before
        surviving = {p.name: digest(p) for p in stage.iterdir()}
        guarded = [work, stage, stage / "taba.7z"]
        alias = stage.with_name(stage.name.upper())
        if alias.is_dir() and alias.samefile(stage):
            guarded.extend((alias, alias / "taba.7z"))
        for src in guarded:
            result = subprocess.run(
                [exe, "create", "不可分享.zip", src, "--json"],
                cwd=parent,
                env=env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=15,
            )
            assert (
                result.returncode == 1
                and json.loads(result.stdout)["error"]["code"] == "unsafe_path"
            ), (result.returncode, result.stdout[:300])
            assert not (parent / "不可分享.zip").exists()
        session = TabaPty(exe, work, 110, 28)
        try:
            session.wait("暂存待核对")
            session.label(stage.name, double=True)
            session.wait("暂存说明.txt")
            session.label("Taba 暂存说明", double=True)
            session.wait("纯文本")
            session.wait("任务暂存区")
        finally:
            session.close()
        assert {p.name: digest(p) for p in stage.iterdir()} == surviving
        assert digest(source) == before
        print(
            "Hard stop of dedicated writer. Unpublished stage detected and left intact. Safe notice previewed in TUI. Direct and recursive creates blocked."
        )


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    assert exe.name == "taba.exe"
    if len(sys.argv) > 2:
        assert sys.argv[2] == "host"
        root = Path(sys.argv[3]).resolve(strict=True)
        assert root.parent == BASE and root.name.startswith("断开-")
        host(exe, root, sys.argv[4])
    else:
        for step in ("tui-paused", "cli-create", "cli-extract"):
            test(exe, step)
        hard_stop(exe)
