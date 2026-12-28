"""Compare actual files and empty directories. Only use fresh fixtures under qa/."""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
from pathlib import Path

from check_files import tree
from fixtures import BASE, digest
from interactive import F7
from pty_test import TabaPty
from route1 import ENTER, F6


def fixture(s):
    if not re.fullmatch(r"[\w -]+", s):
        raise ValueError("invalid run name")
    p = BASE / s
    if p.is_symlink() or p.resolve().parent != BASE.resolve():
        raise ValueError("unexpected root")
    return p


def put(path, value):
    path.write_text(
        json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf8"
    )


def prepare(root, cli, tui):
    root.mkdir()
    (root / "foreign").mkdir()
    sources = root / "sources"
    sources.mkdir()
    shutil.copytree(tui / "tui-keys" / "素材", sources / "素材")
    shutil.copyfile(tui / "tui-keys" / "说明.txt", sources / "说明.txt")
    for src in ["cli", "tui-mouse", "tui-keys"]:
        for ext in ["zip", "7z"]:
            archive = (
                cli / "cli" / f"交付.{ext}"
                if src == "cli"
                else tui / src / f"{src}.{ext}"
            )
            shutil.copyfile(archive, root / "foreign" / f"{src}.{ext}")
    put(root / "prepared.json", dict(cli=cli.name, tui=tui.name))
    print("交叉样本就绪", root.name)


def terminal_extract(exe, archive, dest):
    p = TabaPty(exe, archive, 112, 30, working_directory=dest.parent)
    try:
        p.wait("»")
        p.wait("说明.txt")
        p.send(F7)
        p.wait("完整性测试通过")
        p.send(ENTER)
        p.send(F6)
        p.wait("起点 /")
        p.send("\x01")
        p.send("\x1b[200~" + str(dest) + "\x1b[201~")
        p.send(ENTER)
        p.wait("解压到 · 完成")
        p.send(ENTER)
        p.send("q")
        p.reader.join(3)
        assert not p.child.isalive() and p.child.exitstatus == 0
    finally:
        if p.child.isalive():
            p.close()


def verify(root, exe, record):
    ids = json.loads((root / "prepared.json").read_text(encoding="utf8"))
    cli = fixture(ids["cli"])
    tui = fixture(ids["tui"])
    data = dict(
        program_sha256=digest(exe),
        gui_host="GPUI TestPlatform / native picker callback supplied",
        tui_host="Windows ConPTY",
    )
    paths = {
        "cli": cli / "initial",
        "gpui-mouse": root / "gpui-mouse" / "pair",
        "gpui-keys": root / "gpui-keys" / "pair",
        "tui-mouse": tui / "tui-mouse" / "输出",
        "tui-keys": tui / "tui-keys" / "输出",
        "tui-basic": tui / "tui-basic" / "第二次",
    }
    actual = {k: tree(p) for k, p in paths.items()}
    expected = json.loads((cli / "expected.json").read_text(encoding="utf8"))
    assert all(files == expected for files in actual.values()), actual
    data["driver_pairs"] = actual
    data["trees"] = {
        "cli": dict(
            {"CLI 输出/": "directory", "说明.txt": digest(cli / "cli" / "说明.txt")},
            **{"CLI 输出/" + k: v for k, v in expected.items()},
        ),
        "interactive": tree(root / "sources"),
    }
    print("x64 选取集合和 SHA-256 一致", list(actual), flush=True)
    results = {}
    env = dict(
        os.environ,
        PATH=str(Path(os.environ["WINDIR"]) / "System32"),
        TMP=str(root),
        TEMP=str(root),
    )
    for source in ["cli", "tui-mouse", "tui-keys", "gpui-mouse", "gpui-keys"]:
        reference = "cli" if source == "cli" else "interactive"
        want = data["trees"][reference]
        for ext in ["zip", "7z"]:
            key = source + "." + ext
            archive = (
                root / source / f"交付.{ext}"
                if source.startswith("gpui")
                else root / "foreign" / key
            )
            result = dict(sha256=digest(archive), tree=reference, readers=[])

            def accept(who, folder):
                output = tree(folder)
                assert output == want, (key, who, output, want)
                result["readers"].append(who)

            if not source.startswith("gpui"):
                for route in ["gpui-keys", "gpui-mouse"]:
                    accept(route, root / route / ("from-" + key))
            if not source.startswith("tui"):
                dest = root / ("tui-from-" + key)
                terminal_extract(exe, archive, dest)
                accept("tui", dest)
            dest = root / ("cli-from-" + key)
            for args in [["test", archive], ["extract", archive, "--dest", dest]]:
                proc = subprocess.run(
                    [exe, *args, "--json"],
                    cwd=root,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    timeout=30,
                    capture_output=True,
                )
                assert (
                    not proc.stderr
                    and proc.returncode == 0
                    and json.loads(proc.stdout)["status"] == "ok"
                ), key
            accept("cli", dest)
            results[key] = result
            print(
                key,
                "→",
                ", ".join(result["readers"]),
                len(want),
                "条路径一致",
                flush=True,
            )
    data["archives"] = results
    put((BASE.parent / "evidence" if record else root) / "cross.json", data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("root")
    parser.add_argument("--prepare", nargs=2, metavar=("CLI", "TUI"))
    parser.add_argument(
        "--exe", type=Path, default=BASE.parent / "target/release/taba.exe"
    )
    parser.add_argument("--record", action="store_true")
    a = parser.parse_args()
    assert re.fullmatch("cross-[a-zA-Z0-9-]+", a.root)
    if a.prepare:
        prepare(fixture(a.root), *map(fixture, a.prepare))
    else:
        verify(fixture(a.root), a.exe.resolve(), a.record)
