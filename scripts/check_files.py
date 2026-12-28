"""Black-box archive safety, round-trip and concurrency checks, restricted to qa/."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import warnings
import zipfile
from pathlib import Path

from fixtures import BASE, DRIVER, declared_zip, digest, make_zip, route, warning_zip

ROOT = BASE.parent


def tree(path: Path) -> dict[str, str]:
    return {
        p.relative_to(path).as_posix() + ("/" if p.is_dir() else ""): "directory"
        if p.is_dir()
        else digest(p)
        for p in path.rglob("*")
    }


def run_all(exe: Path):
    BASE.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="blackbox-", dir=BASE) as temp:
        root = Path(temp)
        env = os.environ.copy()
        env.update(
            PATH=str(Path(os.environ["WINDIR"]) / "System32"),
            TEMP=str(root),
            TMP=str(root),
        )

        def start(*args):
            return subprocess.Popen(
                [str(exe), *args, "--json"],
                cwd=root,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )

        def finish(proc):
            try:
                out, err = proc.communicate(timeout=90)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            data = json.loads(out)
            assert data["schema_version"] == 1 and not err
            return proc.returncode, data

        def check(*args, exit=0, err=None):
            code, data = finish(start(*args))
            assert code == exit, (args, code, data["error"])
            if err:
                assert data["error"]["code"] == err, (args, data["error"])
            return data["data"]

        warning = root / "日期待核对.zip"
        warning_zip(warning)
        assert (
            warning.read_bytes()
            == (ROOT / "crates/taba-core/tests/data/日期待核对.zip").read_bytes()
        )
        for cmd in ("list", "test", "extract"):
            args = ["--dest", "核对"] if cmd == "extract" else []
            code, result = finish(start(cmd, warning, *args))
            assert code == 4 and result["status"] == "partial"
            assert result["data"]["warnings"] == 2 and result["error"] is None
        assert result["data"]["completed"] == ["核对.txt"]
        assert (root / "核对/核对.txt").read_bytes() == b"Taba text"
        print(
            "Unset DOS date, list/test/extract warning 0x2 and exit 4, verified payload"
        )
        sentinel = root / "哨兵"
        sentinel.write_bytes(b"untouched")
        original = digest(sentinel)
        # Emulate inconsistent declared sizes with a one-byte payload. The
        # real volume never has to be filled in order to exercise the guard.
        malformed = root / "声明长度.zip"
        budget_dest = root / "预算" / "未交付"
        declared_zip(malformed, 1)
        assert (
            malformed.read_bytes()
            == (ROOT / "crates/taba-core/tests/data/单字节.zip").read_bytes()
        )
        check("test", malformed)
        sizes = [(0, "corrupt"), (2, "corrupt"), ((1 << 40) + 1, "limit")]
        if shutil.disk_usage(root).free < 1 << 40:
            sizes.append((1 << 40, "space"))
        else:
            print(
                "Free capacity >= 1 TiB, insufficient-space case not applicable to this volume"
            )
        for declared, expected in sizes:
            declared_zip(malformed, declared)
            measured = digest(malformed)
            archive = check("list", malformed)
            assert archive["entries"][0]["size"] == declared
            status, document = finish(
                start("extract", malformed, "--dest", budget_dest)
            )
            error = document["error"]
            assert status == 1 and error["code"] == expected, error
            if expected == "space":
                assert Path(error["path"]) == budget_dest, error
            elif expected == "limit":
                assert Path(error["path"]) == malformed, error
            check("test", malformed, exit=1, err="corrupt")
            assert not budget_dest.parent.exists() and not list(root.glob(".taba-*"))
            assert digest(sentinel) == original and digest(malformed) == measured
            print(f"ZIP64 declared {declared} actual 1 byte: {expected}, no output")
        # Use harmless inert data. Reject the entire write before any member is published.
        cases = [
            ("../哨兵",),
            ("folder/../../哨兵",),
            ("/绝对",),
            ("C:/absolute",),
            ("C:file",),
            (r"\\server\share\file",),
            ("file:stream",),
            ("con.txt",),
            ("LPT3.xyz",),
            ("aux",),
            ("COM¹.txt",),
            ("a/b ",),
            ("a/b.",),
            ("x/./file",),
            ("a//double",),
            ("a//",),
            ("file", "File"),
            ("folder/a", "FOLDER/b"),
            ("same", "same"),
            ("a", "a/b"),
            ("a", "A/"),
            ("link",),
            ("fifo",),
            ("nulbyte",),
            ("a\x1b[31m.txt",),
            ("tmp/PRN.asd",),
        ]
        for i, names in enumerate(cases):
            malicious = root / f"path-{i}.zip"
            with warnings.catch_warnings(), zipfile.ZipFile(malicious, "x") as z:
                warnings.simplefilter("ignore", UserWarning)
                z.writestr("regular.txt", b"do not extract this either")
                for name in names:
                    item = zipfile.ZipInfo(name)
                    if name in ("link", "fifo"):
                        item.create_system = 3
                        item.external_attr = (
                            0o120777 if name == "link" else 0o010666
                        ) << 16
                    z.writestr(item, b"" if name.endswith("/") else "../哨兵".encode())
            if "nulbyte" in names:
                malicious.write_bytes(
                    malicious.read_bytes().replace(b"nulbyte", b"nul\0yte")
                )
            out = root / f"out{i}"
            code, data = finish(
                start("extract", malicious, "--dest", out, "--on-conflict", "overwrite")
            )
            assert code == 1 and data["error"]["code"] in (
                "unsafe_path",
                "ambiguous",
                "corrupt",
            ), (names, code, data["error"])
            assert not out.exists() and digest(sentinel) == original
        print(
            "Blocked ambiguous and unsafe archives:", len(cases), "sentinel unchanged"
        )
        deep = root / "depth.zip"
        with zipfile.ZipFile(deep, "x") as z:
            z.writestr("d/" * 512 + "leaf.txt", b"inert")
        check("extract", deep, "--dest", "depth", exit=1, err="limit")
        assert not (root / "depth").exists()
        print("Refused 513 path components before creating the destination")
        reference = root / "打印机驱动.zip"
        make_zip(reference, DRIVER.items())
        implicit = root / "隐式目录核对"
        selected = "Drivers/x64/打印机.cat"
        r = check("extract", reference, "--dest", implicit, "--entry", selected)
        assert r["completed"] == [selected] and r["created_parents"] == [
            "Drivers",
            "Drivers/x64",
        ]
        assert (implicit / selected).read_bytes() == DRIVER[selected]
        r = check(
            "extract", reference, "--dest", implicit, "--on-conflict", "skip", exit=4
        )
        assert r["skipped"] == [selected] and r["created_parents"] == ["Drivers/arm64"]
        empty = next(name.rstrip("/") for name in DRIVER if name.endswith("/"))
        assert empty in r["completed"] and (implicit / empty).is_dir()
        print(
            "Confirmed implicit parent inventory, existing directories excluded, explicit empty folder retained"
        )
        # Damage file bytes while leaving the central directory intact.
        with zipfile.ZipFile(reference) as z:
            entry = z.infolist()[0]
            pos = (
                entry.header_offset
                + 30
                + len(entry.filename.encode())
                + len(entry.extra)
                + 2
            )
        corrupt = root / "损坏数据.zip"
        data = bytearray(reference.read_bytes())
        data[pos] ^= 0x40
        corrupt.write_bytes(data)
        check("test", corrupt, exit=1, err="corrupt")
        check("extract", corrupt, "--dest", "corrupt", exit=1, err="corrupt")
        assert not (root / "corrupt").exists()
        source = root / "输入 名称"
        route(source, reference, None, 0)
        original = source / "素材"
        (original / "long").mkdir()
        longdir = original / "long"
        for n in range(7):
            longdir /= f"{n}文件名長い名前" + ("w" * 24)
            longdir.mkdir()
        (longdir / "terminal.txt").write_text("long path\n", encoding="utf-8")
        # A sibling with a similar prefix must not be selected recursively.
        (original / "更多副本").mkdir()
        (original / "更多副本" / "1 & [2].txt").write_bytes(b"unrelated")
        (original / "-printer.txt").write_bytes(b"dash")
        expected = tree(original)
        for fmt in ("zip", "7z"):
            a = root / ("目录." + fmt)
            r = check(
                "create",
                a,
                original,
                source / "说明.txt",
                "--format",
                fmt,
                "--level",
                "normal",
            )
            assert r["completed"] == [str(a)]
            check("test", a)
            out = root / ("输出 " + fmt)
            check("extract", a, "--dest", out)
            assert tree(out / "素材") == expected and digest(
                out / "说明.txt"
            ) == digest(source / "说明.txt")
            aentries = check("list", a)["entries"]
            names = [x["path"] for x in aentries]
            assert "素材/空目录" in names and not any(
                ":" in v or v.startswith(("\\", "/")) for v in names
            )
            if fmt == "zip":
                with zipfile.ZipFile(a) as z:
                    assert z.testzip() is None
                    assert (
                        z.read("素材/日本語/こんにちは.txt")
                        == (original / "日本語/こんにちは.txt").read_bytes()
                    )
                    assert "素材/空目录/" in z.namelist()
            selected = root / ("精确提取 " + fmt)
            check(
                "extract",
                a,
                "--dest",
                selected,
                "--base",
                "素材",
                "--entry",
                "更多",
                "--entry",
                "更多/分支",
                "--entry",
                "@文書.txt",
                "--entry",
                "-printer.txt",
                "--entry",
                "-中文.txt",
            )
            assert tree(selected) == {
                k: v
                for k, v in expected.items()
                if k.startswith("更多/")
                or k in ("@文書.txt", "-printer.txt", "-中文.txt")
            }
            check(
                "extract",
                a,
                "--dest",
                root / "bad",
                "--base",
                "素材",
                "--entry",
                "-中文.txt",
                "--entry",
                "missing",
                exit=1,
                err="missing_entry",
            )
            assert not (root / "bad").exists()
            print(
                fmt,
                "round trip, empty dirs, UTF-8, long path, special names and overlapping selections:",
                len(names),
                "entries OK",
            )
            # Refuse both a pre-existing target and a trailing-dot/space alias.
            before = digest(a)
            check("create", a, sentinel, exit=3, err="conflict")
            for tail in [" ", "."]:
                check("create", str(a) + tail, sentinel, exit=1, err="unsafe_path")
            assert digest(a) == before
        check(
            "create",
            "source.zip",
            source / "素材" / "@文書.txt",
            source / "素材" / "@文書.txt",
            exit=1,
            err="ambiguous",
        )
        samples = ROOT / "crates/taba-core/tests/data/libarchive"
        for tag, rel, content in [
            ("rar_subblock", "test.txt", b"test text document\r\n"),
            ("rar_windows", "testdir/test.txt", b"test text file\r\n"),
            ("rar5_stored", "helloworld.txt", b"hello libarchive test suite!\n"),
            (
                "rar5_compressed",
                "test.bin",
                b"".join(
                    max(0, i * i - 3 * i + 1).to_bytes(4, "little")
                    for i in range(1, 301)
                ),
            ),
        ]:
            a = samples / f"test_read_format_{tag}.rar"
            data = check("list", a)
            assert data["format"] == tag.split("_")[0]
            check("test", a)
            check("extract", a, "--dest", tag, "--entry", rel)
            assert (root / tag / rel).read_bytes() == content
            assert len([v for v in (root / tag).rglob("*") if v.is_file()]) == 1
            print(tag, rel, "SHA256", hashlib.sha256(content).hexdigest())
        # New targets, concurrent processes and colliding sets with different part sizes.
        noise = root / "noise.bin"
        with noise.open("xb") as fp:
            for _ in range(5):
                fp.write(os.urandom(1 << 20))
        for split in (False, True):
            target = root / ("set.7z" if split else "single.7z")
            jobs = [
                start(
                    "create",
                    target,
                    noise,
                    "--level",
                    "store",
                    *(["--volume-size", size] if split else []),
                )
                for size in ("1MiB", "2MiB")
            ]
            results = [finish(p) for p in jobs]
            assert sorted(v[0] for v in results) == [0, 3], [
                (v[0], v[1]["error"]) for v in results
            ]
            parts = [
                Path(v)
                for v in next(data for code, data in results if code == 0)["data"][
                    "completed"
                ]
            ]
            if split:
                assert set(parts) == set(root.glob("set.7z.*"))
            check("test", parts[0])
            out = root / ("set" if split else "single")
            check("extract", parts[0], "--dest", out)
            assert digest(out / noise.name) == digest(noise)
            print(
                "Concurrent create:",
                target.name,
                "one success and one conflict,",
                len(parts),
                "part(s) verified",
            )
        (root / "reserved.7z.002").write_bytes(b"retain")
        check(
            "create",
            "reserved.7z",
            noise,
            "--volume-size",
            "1MiB",
            exit=3,
            err="conflict",
        )
        check("create", "reserved.7z", noise, exit=3, err="conflict")
        assert not (root / "reserved.7z").exists()
        assert (root / "reserved.7z.002").read_bytes() == b"retain"
        assert not list(root.rglob(".taba-*"))
        print("No staged files left")


if __name__ == "__main__":
    run_all(
        Path(sys.argv[1]).resolve()
        if len(sys.argv) > 1
        else ROOT / "target/release/taba.exe"
    )
