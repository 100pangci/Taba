"""Measure Taba's own ConPTY child via Win32 process counters. No desktop or shell input."""

import ctypes as C
import hashlib
import json
import os
import tempfile
import threading
import time
import zipfile
from ctypes import wintypes as W
from pathlib import Path

from pty_test import ROOT, PtyProcess


class WorkingSet(C.Structure):
    _fields_ = [
        ("cb", W.DWORD),
        ("faults", W.DWORD),
        ("peak", C.c_size_t),
        ("size", C.c_size_t),
        ("paged_peak", C.c_size_t),
        ("paged", C.c_size_t),
        ("nonpaged_peak", C.c_size_t),
        ("nonpaged", C.c_size_t),
        ("pagefile", C.c_size_t),
        ("pagefile_peak", C.c_size_t),
    ]


class Io(C.Structure):
    _fields_ = [
        (s, C.c_ulonglong)
        for s in (
            "reads",
            "writes",
            "others",
            "read_bytes",
            "written_bytes",
            "other_bytes",
        )
    ]


kernel = C.WinDLL("kernel32", use_last_error=True)
kernel.OpenProcess.argtypes = [W.DWORD, W.BOOL, W.DWORD]
kernel.OpenProcess.restype = W.HANDLE
kernel.GetProcessIoCounters.argtypes = [W.HANDLE, C.POINTER(Io)]
kernel.K32GetProcessMemoryInfo.argtypes = [W.HANDLE, C.POINTER(WorkingSet), W.DWORD]
kernel.CloseHandle.argtypes = [W.HANDLE]


def counters(child):
    handle = kernel.OpenProcess(0x410, False, child.pid)
    if not handle:
        raise C.WinError(C.get_last_error())
    try:
        io = Io()
        usage = WorkingSet()
        usage.cb = C.sizeof(usage)
        if not kernel.GetProcessIoCounters(handle, C.byref(io)):
            raise C.WinError(C.get_last_error())
        if not kernel.K32GetProcessMemoryInfo(handle, C.byref(usage), usage.cb):
            raise C.WinError(C.get_last_error())
        return {
            "read": io.read_bytes,
            "written": io.written_bytes,
            "working_set": usage.size,
            "peak": usage.peak,
        }
    finally:
        kernel.CloseHandle(handle)


def cancel_cli(exe):
    root = ROOT / "qa"
    root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root, prefix="cancel-") as td:
        d = Path(td)
        source = d / "random.bin"
        archive = d / "source.zip"
        with source.open("xb") as f:
            for _ in range(32):
                f.write(os.urandom(1 << 20))

        def digest(p):
            with p.open("rb") as f:
                return hashlib.file_digest(f, "sha256").hexdigest()

        # A repeated random block forces substantial inflation work without a huge fixture.
        with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as z:
            block = os.urandom(256 << 10)
            with z.open("large.bin", "w") as f:
                for _ in range(128):
                    f.write(block)
        originals = [digest(p) for p in (source, archive)]
        env = os.environ.copy()
        env.update(PATH=str(Path(env["WINDIR"]) / "System32"), TEMP=str(d), TMP=str(d))
        for args in [
            ["create", "target.7z", source.name, "--format", "7z"],
            ["extract", archive.name, "--dest", "output"],
            ["test", archive.name],
        ]:
            data = []
            p = PtyProcess.spawn(
                [str(exe), *args, "--json"],
                cwd=td,
                env=env,
                dimensions=(24, 250),
                backend="0",
            )

            def read():
                try:
                    while True:
                        data.append(p.read(4000))
                except (EOFError, OSError):
                    pass

            t = threading.Thread(target=read, daemon=True)
            t.start()
            try:
                start = time.monotonic()
                while p.isalive():
                    seen = counters(p)["read"]
                    if seen > 1 << 20:
                        break
                    if time.monotonic() - start > 10:
                        raise AssertionError("no backend activity")
                    time.sleep(0.001)
                assert p.isalive()
                p.write("\x03")
                t.join(10)
                assert not p.isalive() and p.exitstatus == 130, (args[0], p.exitstatus)
                output = "".join(data)
                js = json.loads(output[output.index("{") :])
                assert (
                    js["status"] == "cancelled" and js["error"]["code"] == "cancelled"
                )
                assert js["command"] == args[0]
                assert (
                    not list(d.glob(".taba-*"))
                    and not (d / "target.7z").exists()
                    and not (d / "output").exists()
                )
                assert [digest(p) for p in (source, archive)] == originals
                print(
                    f"{args[0]}: Ctrl+C after {seen} input bytes, JSON cancelled, exit 130, source unchanged, no staging"
                )
            finally:
                if p.isalive():
                    p.terminate(force=True)
                t.join(2)


def test_bin(test_exe):
    args = [
        str(test_exe),
        "--ignored",
        "--nocapture",
        "--test-threads=1",
        "console_scope_restores_on_panic_and_error",
    ]
    child = PtyProcess.spawn(
        args, cwd=str(ROOT / "qa"), backend="0", dimensions=(30, 160)
    )
    data = []

    def read():
        try:
            while True:
                data.append(child.read(4000))
        except (OSError, EOFError):
            pass

    t = threading.Thread(target=read, daemon=True)
    t.start()
    try:
        t.join(8)
        s = "".join(data)
        assert not child.isalive() and child.exitstatus == 0, s[-640:]
        assert "Taba RESTORE PASS" in s, s[-640:]
        assert s.count("?1049h") == s.count("?1049l") == 2
        assert s.count("?2004l") == s.count("?25h") == 2
        print(
            "ConPTY error and panic: raw modes restored, alternate buffer, cursor and paste cleanup verified twice"
        )
    finally:
        if child.isalive():
            child.terminate(force=True)
        t.join(2)


def no_tty_password(exe):
    archive = ROOT / "crates/taba-core/tests/data/打印机驱动.zip"
    p = PtyProcess.spawn(
        [str(exe), "list", str(archive), "--password-stdin", "--json"],
        cwd=str(ROOT / "qa"),
        backend="0",
        dimensions=(30, 300),
    )
    data = []

    def read():
        try:
            while True:
                data.append(p.read(4000))
        except (OSError, EOFError):
            pass

    thread = threading.Thread(target=read, daemon=True)
    thread.start()
    try:
        thread.join(6)
        s = "".join(data)
        assert not p.isalive() and p.exitstatus == 2 and "invalid_option" in s, s[-400:]
        assert "?1049h" not in s
        print(
            "--password-stdin rejected an interactive handle without prompting, exit 2"
        )
    finally:
        if p.isalive():
            p.terminate(force=True)
        thread.join(2)


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser()
    parser.add_argument(
        "exe", type=Path, nargs="?", default=ROOT / "target/release/taba.exe"
    )
    parser.add_argument("--test-bin", type=Path)
    args = parser.parse_args()
    if args.test_bin:
        test_bin(args.test_bin.resolve())
    no_tty_password(args.exe.resolve())
    cancel_cli(args.exe.resolve())
