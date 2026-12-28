"""Generate harmless Taba samples. Only writes to a new subdirectory of qa/."""

import argparse
import hashlib
import json
import os
import pathlib
import shutil
import struct
import zipfile

BASE = pathlib.Path(__file__).resolve().parents[1] / "qa"
DRIVER = {
    "Drivers/x64/打印机.inf": b"Taba demo, inert x64 text\r\n",
    "Drivers/x64/打印机.cat": b"CAT x64: not a signed catalog.\n",
    "Drivers/x64/说明.txt": "打印机驱动示例。不安装，不运行。\n".encode(),
    "Drivers/arm64/打印机.inf": b"Taba demo, inert ARM64 text\r\n",
    "Drivers/空目录/": b"",
}


def digest(p):
    with p.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def declared_zip(path, declared):
    """A single byte with ZIP64 length metadata for preflight only."""
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        entry = zipfile.ZipInfo("one.txt", date_time=(2026, 1, 1, 1, 2, 4))
        entry.create_system = 0
        entry.compress_type = zipfile.ZIP_DEFLATED
        entry.create_version = entry.extract_version = 45
        entry.extra = struct.pack("<HHQ", 1, 8, declared)
        z.writestr(entry, b"x")
    data = bytearray(path.read_bytes())
    for offset in [22, data.index(b"PK\x01\x02") + 24]:
        struct.pack_into("<L", data, offset, 0xFFFFFFFF)
    path.write_bytes(data)


def large_files(count):
    for i in range(count - 1):
        yield f"文書 {i:06d}.txt", str(i).encode()
    yield "资料/日本語/目标说明.txt", ("安全なテキスト • Taba 说明\n" * 200).encode()


def make_zip(path, files):
    with zipfile.ZipFile(path, "x", zipfile.ZIP_DEFLATED, allowZip64=True) as z:
        for name, data in files:
            info = zipfile.ZipInfo(name, (2026, 1, 2, 3, 4, 6))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)


def warning_zip(path):
    """Inert ZIP containing an unset DOS day and month, with an intact payload."""
    with zipfile.ZipFile(path, "x") as z:
        z.writestr(zipfile.ZipInfo("核对.txt", (2026, 0, 0, 14, 2, 6)), b"Taba text")


def route(d, src, big, size):
    d.mkdir()
    for s in ("输出", "第二次", "素材/空目录", "素材/日本語", "素材/更多/分支"):
        (d / s).mkdir(parents=True)
    for name in ("打印机驱动.zip", "删除副本.zip"):
        shutil.copyfile(src, d / name)
    (d / "说明.txt").write_text("交付包附带说明\n", encoding="utf8")
    for f in (
        "-中文.txt",
        "@文書.txt",
        "日本語/こんにちは.txt",
        "更多/分支/1 & [2].txt",
        "空 文件.txt",
        "e\u0301-😀.txt",
    ):
        (d / "素材" / f).write_bytes(b"" if f.startswith("空") else f.encode())
    if big:
        shutil.copyfile(big, d / "大型.zip")
    if size:
        with (d / "随机数据.bin").open("xb") as stream:
            for _ in range(size):
                stream.write(os.urandom(1 << 20))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument(
        "--routes",
        nargs="+",
        default=["gui-mouse", "gui-keys", "tui-mouse", "tui-keys", "cli"],
    )
    ap.add_argument("--large", type=int, default=0)
    ap.add_argument("--mib", type=int, default=0)
    a = ap.parse_args()
    for v in [a.name] + a.routes:
        if not v or not all(c.isalnum() or c in "_- " for c in v):
            ap.error("invalid test directory")
    root = BASE / a.name
    root.mkdir(parents=True, exist_ok=False)
    src = root / "打印机驱动.zip"
    make_zip(src, DRIVER.items())
    (root / "expected.json").write_text(
        json.dumps(
            {
                k.split("/")[-1]: hashlib.sha256(v).hexdigest()
                for k, v in DRIVER.items()
                if k.startswith("Drivers/x64/") and not k.endswith("txt")
            },
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf8",
    )
    big = None
    if a.large:
        big = root / "大型.zip"
        make_zip(big, large_files(a.large))
    for r in a.routes:
        route(root / r, src, big, a.mib)
    print(root)


if __name__ == "__main__":
    main()
