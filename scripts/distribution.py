"""Build, acceptance and release names share one list of supported targets."""
import argparse
import hashlib
import re
import shutil
import subprocess
from pathlib import Path
from typing import NamedTuple


class Package(NamedTuple):
    system: str
    arch: str
    label: str
    launch: str
    variant: str = ""

    @property
    def extension(self):
        return ".zip" if self.system == "windows" else ".tar.gz"

    def stem(self, tag=""):
        return "-".join(filter(None, ("Taba", tag, self.system, self.arch, self.variant)))


WINDOWS = ("windows", "x64")
LINUX = ("linux", "x86_64")
PACKAGES = {
    "windows": Package(*WINDOWS, "完整版", r"`.\taba.exe --gui -- 路径` 或 `.\taba.exe`"),
    "full": Package(*LINUX, "完整版", "`./taba --gui -- .` 或 `./taba`"),
}


# 无头测试产物独立上传，不进入正式发行汇总。
HEADLESS = {
    "terminal": Package(*LINUX, "终端版", "`./taba`", "terminal"),
    "cli": Package(*LINUX, "精简版", "`./taba --help`", "cli"),
}
BUILDS = PACKAGES | HEADLESS


def stage(folder, tag):
    if tag and not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[a-zA-Z0-9]+(?:[.-][a-zA-Z0-9]+)*)?", tag, re.ASCII):
        raise ValueError(f"Invalid version tag: {tag!r}")
    expected = {pkg.stem() + pkg.extension: pkg for pkg in PACKAGES.values()}
    if len(expected) != len(PACKAGES):
        raise ValueError("Duplicate package definitions")
    files = {}
    for path in folder.rglob("*"):
        if path.is_file():
            if path.name in files:
                raise ValueError(f"Duplicate input: {path.name}")
            files[path.name] = path
    required = set(expected) | {name + ".sha256" for name in expected}
    if required != files.keys():
        raise ValueError(f"Missing or unexpected inputs: {sorted(required ^ files.keys())}")

    rows = []
    out = Path("out")
    out.mkdir()
    for name, pkg in expected.items():
        src = files[name]
        with src.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        fields = files[name + ".sha256"].read_text(encoding="ascii").split()
        if len(fields) != 2 or fields[0].lower() != digest or fields[1] != name:
            raise ValueError(f"Checksum mismatch: {name}")
        cmd = ["unzip", "-tq"] if pkg.extension == ".zip" else ["tar", "-tzf"]
        subprocess.run([*cmd, src], check=True, stdout=subprocess.DEVNULL)
        dest = out / (pkg.stem(tag) + pkg.extension)
        shutil.copyfile(src, dest)
        (out / (dest.name + ".sha256")).write_text(f"{digest}  {dest.name}\n", encoding="ascii")
        rows.append(f"| {pkg.system.title()} {pkg.arch} {pkg.label} | `{dest.name}` | {pkg.launch} |")
    Path("notes.md").write_text(
        "完整解压所选压缩包，保留 `engine` 和 `third-party` 目录。\n\n"
        "| 系统与版本 | 文件 | 启动方式 |\n| --- | --- | --- |\n"
        + "\n".join(rows)
        + "\n\n每份压缩包均附同名 `.sha256` 校验文件。\n", encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--stem", choices=BUILDS)
    action.add_argument("--headless", action="store_true")
    action.add_argument("--stage", type=Path)
    parser.add_argument("--tag", default="")
    args = parser.parse_args()
    if args.stem:
        print(BUILDS[args.stem].stem())
    elif args.headless:
        print(*HEADLESS)
    else:
        stage(args.stage, args.tag)
