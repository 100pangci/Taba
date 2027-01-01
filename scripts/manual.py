"""Prepare, then independently check the files left by physical walkthroughs.

No input synthesis or screen reads. Passing this check proves file contents
only. Keep observations of input, host, focus, dialogs and timing separate.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
import uuid
import zipfile
from pathlib import Path

from distribution import PACKAGES
from fixtures import BASE, DRIVER, digest, large_files

ROUTES = ("gui-mouse", "gui-keys", "tui-mouse", "tui-keys")
ZIP = BASE.parent / "dist" / (PACKAGES["windows"].stem() + ".zip")
APP = "中文 便携"
FILES = ("taba.exe", "taba_explorer.dll", "engine/7z.dll")
MIB = 1 << 20


def require(ok, message):
    if not ok:
        raise ValueError(message)


def plain(p):
    attr = getattr(p.lstat(), "st_file_attributes", 0)
    require(not attr & stat.FILE_ATTRIBUTE_REPARSE_POINT, f"拒绝链接 {p.name}")
    return p


def tree(parent):
    result = {}

    def visit(p):
        for item in plain(p).iterdir():
            key = item.relative_to(parent).as_posix()
            if plain(item).is_dir():
                result[key + "/"] = "directory"
                visit(item)
            else:
                require(item.is_file(), "意外的对象类型")
                result[key] = digest(item)

    visit(parent)
    return result


def compare(actual, expected):
    missing = len(expected.keys() - actual.keys())
    extra = len(actual.keys() - expected.keys())
    wrong = sum(actual[k] != expected[k] for k in actual.keys() & expected.keys())
    require(
        not (missing or extra or wrong),
        f"树不一致，缺少 {missing} 项，额外 {extra} 项，内容不同 {wrong} 项",
    )


def source(d):
    return dict(
        driver=digest(plain(d / "打印机驱动.zip")),
        large=digest(plain(d / "大型.zip")),
        random=digest(plain(d / "随机数据.bin")),
        items={
            "说明.txt": digest(plain(d / "说明.txt")),
            "素材/": "directory",
            **{"素材/" + k: v for k, v in tree(d / "素材").items()},
        },
    )


def run_command(root, *args, missing_password=False):
    # No shell, no external engine search, no terminal and no password input.
    p = subprocess.run(
        [root / APP / "taba.exe", *args, "--json"],
        cwd=root,
        env=dict(
            os.environ,
            PATH=str(Path(os.environ["WINDIR"]) / "System32"),
            TEMP=str(root),
            TMP=str(root),
        ),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=90,
    )
    r = json.loads(p.stdout)
    require(
        r["schema_version"] == 1 and r["command"] == args[0] and not p.stderr,
        "CLI 响应不符合约定",
    )
    if missing_password:
        require(
            p.returncode == 1
            and r["error"]
            and r["error"]["code"] == "password_required",
            "未能验证首卷的文件名加密",
        )
    else:
        require(
            p.returncode == 0 and r["status"] == "ok",
            f"CLI {args[0]} 失败，退出码 {p.returncode}",
        )
    return r["data"]


def check_case(d, original, case):
    root = d.parent
    require(digest(plain(d / "打印机驱动.zip")) == original["driver"], "驱动包发生变化")
    if case == 1:
        targets = {
            k.rsplit("/", 1)[1]: hashlib.sha256(v).hexdigest()
            for k, v in DRIVER.items()
            if k.startswith("Drivers/x64/") and k.endswith((".cat", ".inf"))
        }
        compare(tree(d / "输出"), targets)
        if d.name == "tui-keys":
            compare(tree(d / "第二次"), targets)
        return {"根目录": targets, "次数": 2 if d.name == "tui-keys" else 1}
    if case == 2:
        items = source(d)["items"]
        compare(items, original["items"])
        reports = {}
        for suffix in ("zip", "7z"):
            path = plain(d / (d.name + "." + suffix))
            run_command(root, "test", path)
            with tempfile.TemporaryDirectory(dir=root, prefix="读回-") as tmp:
                run_command(root, "extract", path, "--dest", tmp)
                compare(tree(Path(tmp)), items)
            if suffix == "zip":
                with zipfile.ZipFile(path) as ar:
                    require(ar.testzip() is None, "ZIP 独立测试出错")
            else:
                with path.open("rb") as ar:
                    require(ar.read(6) == b"7z\xbc\xaf\x27\x1c", "7z 签名不符")
            reports[suffix] = digest(path)
        return {"含空目录的条目": items, "压缩包": reports}
    if case == 3:
        require(digest(plain(d / "大型.zip")) == original["large"], "查找包发生变化")
        _, payload = next(large_files(1))
        item = {"目标说明.txt": hashlib.sha256(payload).hexdigest()}
        compare(tree(d / "定位提取"), item)
        return item
    # Scope the password-free check to names, sizes, first-volume response and
    # the files recovered by the operator. The archive itself stays encrypted.
    path = plain(d / "删除副本.zip")
    run_command(root, "test", path)
    with zipfile.ZipFile(path) as ar:
        saved = {k: v for k, v in DRIVER.items() if k != "Drivers/x64/打印机.inf"}
        require(sorted(ar.namelist()) == sorted(saved), "删除后保留的条目不符")
        for name, v in saved.items():
            require(
                ar.getinfo(name).file_size == len(v) and ar.read(name) == v,
                "删除后保留内容变化",
            )
    parts = sorted(plain(p) for p in d.glob("随机数据.7z.*"))
    require(
        len(parts) >= 3
        and all(p.name == f"随机数据.7z.{i:03d}" for i, p in enumerate(parts, 1)),
        "分卷不足或不连续",
    )
    sizes = [p.stat().st_size for p in parts]
    require(
        all(n == 8 * MIB for n in sizes[:-1]) and 0 < sizes[-1] <= 8 * MIB, "卷长度不符"
    )
    run_command(root, "list", parts[0], missing_password=True)
    for name in ("随机数据.bin", "随机数据 (1).bin"):
        require(
            digest(plain(d / name)) == original["random"], "源文件或自动改名内容不符"
        )
    require(not (d / "中断试验.zip").exists(), "取消后的目标仍存在")
    require(not list(d.glob(".taba-*")), "仍有暂存目录，请先确认任务已经结束")
    return {
        "删除后保留": sorted(saved),
        "卷字节数": sizes,
        "改名文件": original["random"],
        "首卷列举": "password_required",
    }


def package():
    expected = plain(ZIP.with_suffix(".zip.sha256")).read_text("ascii").split()[0]
    require(
        len(expected) == 64 and digest(plain(ZIP)) == expected, "便携 ZIP 与校验值不符"
    )
    return expected


def prepare(root):
    require(not root.exists(), "准备目录已存在")
    sha = package()
    subprocess.run(
        [
            sys.executable,
            Path(__file__).with_name("fixtures.py"),
            root.name,
            "--large",
            "100000",
            "--mib",
            "64",
            "--routes",
            *ROUTES,
        ],
        check=True,
        timeout=120,
    )
    folder = root / APP
    folder.mkdir()
    with zipfile.ZipFile(ZIP) as ar:
        for file in ar.infolist():
            path = Path(file.filename)
            require(
                not path.is_absolute()
                and not path.drive
                and ".." not in path.parts
                and ":" not in file.filename
                and "\\" not in file.filename,
                "便携 ZIP 内有无效路径",
            )
        ar.extractall(folder)
    original = {route: source(root / route) for route in ROUTES}
    programs = {k: digest(folder / k) for k in FILES}
    with (root / "基准.json").open("x", encoding="utf8") as stream:
        json.dump(
            dict(zip=sha, files=programs, routes=original),
            stream,
            indent=2,
            ensure_ascii=False,
        )
    print("四份样本及便携包已准备，ZIP SHA-256", sha)


def check(root, route, scenario):
    plain(root)
    data = json.loads(plain(root / "基准.json").read_text("utf8"))
    require(data["zip"] == package(), "便携包版本已变化，请重新准备独立样本")
    folder = plain(root / APP)
    plain(folder / "engine")
    with zipfile.ZipFile(ZIP) as ar:
        for name in FILES:
            require(
                digest(plain(folder / name))
                == data["files"][name]
                == hashlib.sha256(ar.read(name)).hexdigest(),
                f"测试用程序与便携包不符 {name}",
            )
    results = []
    for key in ROUTES if route == "all" else [route]:
        for n in range(1, 5) if scenario == 0 else [scenario]:
            row = dict(route=key, scenario=n, ok=False)
            try:
                row["evidence"] = check_case(plain(root / key), data["routes"][key], n)
                row["ok"] = True
            except FileNotFoundError:
                row["reason"] = "缺少约定路径，请按手册完成本场景"
            except (
                OSError,
                subprocess.SubprocessError,
                zipfile.BadZipFile,
                KeyError,
            ) as e:
                row["reason"] = type(e).__name__
            except ValueError as e:
                row["reason"] = str(e)
            print(
                key, n, "文件通过" if row["ok"] else "文件未通过", row.get("reason", "")
            )
            results.append(row)
    dest = root / ("文件核对-" + uuid.uuid4().hex[:8] + ".json")
    with dest.open("x", encoding="utf8") as stream:
        json.dump(
            dict(run=root.name, zip=data["zip"], scope="files-only", results=results),
            stream,
            ensure_ascii=False,
            indent=2,
        )
    print("只核对产物，输入路线、暂停、焦点和终端恢复需另记。", dest)
    return all(row["ok"] for row in results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "check"])
    parser.add_argument("run")
    parser.add_argument("--route", choices=["all", *ROUTES], default="all")
    parser.add_argument("--scenario", type=int, choices=range(5), default=0)
    a = parser.parse_args()
    require(
        re.fullmatch(r"manual-[0-9a-f]{8}", a.run), "需要 manual- 加八位十六进制运行名"
    )
    root = plain(BASE) / a.run
    if a.action == "prepare":
        prepare(root)
        return True
    return check(root, a.route, a.scenario)


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
