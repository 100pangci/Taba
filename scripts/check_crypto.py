"""In-memory disposable passwords, no plaintext test secrets are written to disk."""

import hashlib
import json
import os
import secrets
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def check(exe):
    secret = "  " + secrets.token_hex(20) + "  "
    wrong = secrets.token_hex(24)
    with tempfile.TemporaryDirectory(prefix="crypto-", dir=ROOT / "qa") as tmp:
        d = Path(tmp)
        src = d / "输入"
        src.mkdir()
        (src / "empty").mkdir()
        large = src / "[x] 日本語 & @.bin"
        large.write_bytes(os.urandom(5 * 1024 * 1024 + 123))
        digest = hashlib.sha256(large.read_bytes()).digest()

        def run(cmd, args, pw=None, exit=0, err=None):
            argv = [str(exe), cmd, *args, "--json"] + (
                ["--password-stdin"] if pw is not None else []
            )
            assert not any(secret in str(s) or wrong in str(s) for s in argv)
            p = subprocess.run(
                argv,
                cwd=tmp,
                env=dict(
                    os.environ,
                    PATH=str(Path(os.environ["WINDIR"]) / "System32"),
                    TMP=tmp,
                    TEMP=tmp,
                ),
                input=pw.encode() if pw is not None else None,
                capture_output=True,
                timeout=35,
            )
            assert not any(v.encode() in p.stdout + p.stderr for v in (secret, wrong))
            assert not p.stderr
            j = json.loads(p.stdout)
            assert p.returncode == exit, (cmd, j["error"], p.returncode, exit)
            if err:
                assert j["error"]["code"] == err, (cmd, j["error"], err)
            return j["data"]

        for ext in ("zip", "7z"):
            run(
                "create",
                [f"尚未创建/目录/空包.{ext}", "输入/empty"],
                pw=secret,
                exit=2,
                err="invalid_option",
            )
            assert not (d / "尚未创建").exists()
        print("Rejected empty encrypted input without creating destination parents")

        for name, ext, extra in [
            ("zip-aes", "zip", []),
            ("dict", "7z", ["--dict-size", "1MiB"]),
            ("split", "7z", ["--volume-size", "1MiB"]),
            (
                "hidden",
                "7z",
                ["--dict-size", "1MiB", "--volume-size", "1MiB", "--encrypt-names"],
            ),
        ]:
            output = name + "." + ext
            pw = (
                secret + ("中文日本語 " if ext == "7z" else "")
                if name != "split"
                else None
            )
            parts = [
                Path(x)
                for x in run("create", [output, "输入", "--format", ext, *extra], pw)[
                    "completed"
                ]
            ]
            if "--volume-size" in extra:
                assert len(parts) >= 3
                assert all(x.stat().st_size == 1 << 20 for x in parts[:-1])
                assert 0 < parts[-1].stat().st_size <= 1 << 20
                temp = parts[1].with_suffix(".save")
                parts[1].rename(temp)
                run("list", [parts[0]], pw, 1, "missing_volume")
                temp.rename(parts[1])
                run("test", [parts[-1]], pw)
            if name == "hidden":
                run("list", [parts[0]], None, 1, "password_required")
                run("list", [parts[0]], wrong, 1, "wrong_password")
            data = run("list", [parts[0]], pw)
            assert data["header_encrypted"] == (name == "hidden")
            method = next(e["method"] for e in data["entries"] if e["type"] == "file")
            if "--dict-size" in extra:
                assert "LZMA2:20" in method, method
            if pw:
                run("test", [parts[0]], None, 1, "password_required")
                run("test", [parts[0]], wrong, 1, "wrong_password")
                run("test", [parts[0]], pw + "\r\nignored")
                run("extract", [parts[0], "--dest", "bad"], wrong, 1, "wrong_password")
                assert not (d / "bad").exists()
            run("test", [parts[0]], pw)
            run(
                "extract",
                [parts[0], "--dest", name, "--base", "输入", "--entry", large.name],
                pw,
            )
            assert list((d / name).iterdir()) == [d / name / large.name]
            assert (
                hashlib.sha256((d / name / large.name).read_bytes()).digest() == digest
            )
            print(
                name,
                method,
                len(parts),
                "volumes",
                [x.stat().st_size for x in parts],
                "ok",
            )
        run("create", ["bad.zip", "输入", "--format", "7z"], None, 2, "invalid_option")
        run(
            "create",
            ["bad.zip", "输入", "--dict-size", "8MiB"],
            None,
            2,
            "invalid_option",
        )
        run(
            "create",
            ["bad.7z", "输入", "--level", "store", "--dict-size", "8MiB"],
            None,
            2,
            "invalid_option",
        )
        run(
            "create",
            ["bad.7z", "输入", "--volume-size", "0MiB"],
            None,
            2,
            "invalid_option",
        )
        run(
            "create",
            ["bad.7z", "输入", "--volume-size", "18446744073709551615GiB"],
            None,
            2,
            "invalid_option",
        )
        run("create", ["bad.7z", "输入", "--encrypt-names"], None, 2, "invalid_option")
        run("create", ["bad.7z", "输入"], "", 2, "invalid_option")
        run("create", ["bad.zip", "输入"], secret + "文字", 2, "invalid_option")
        assert not list(d.glob(".taba-*"))
        print("invalid combinations / empty stdin / leak checks ok")


if __name__ == "__main__":
    check(
        Path(sys.argv[1]).resolve()
        if len(sys.argv) > 1
        else ROOT / "target/release/taba.exe"
    )
