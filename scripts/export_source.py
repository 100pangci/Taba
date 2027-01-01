"""Export a local source snapshot with the evidence from a verified build.

This has a deliberately separate allowlist from the end-user portable package.
Never recurse through the workspace, target directories, settings or test sandboxes.
"""

import argparse
import hashlib
import os
import re
import stat
import tempfile
import zipfile
from pathlib import Path

from evidence import EVIDENCE, ROOT, acceptance, digest, load, require

SCRIPTS = """
accept.ps1 backend.ps1 backend.py bench.py build.ps1 check_crypto.py check_files.py
check_partial.py common.ps1 console_probes.py console_restore_child.py cross.py
desktop_bench.py disconnect.py distribution.py evidence.py export_source.py extra_routes.py
fixtures.py gpui_data.py interactive.py list_probe.py manual.ps1 manual.py
measurements.py notices.py package.ps1 parity.py pe_audit.py pty_test.py
range_bench.py replay.html replay.js replay.py requirements.txt route1.py
task_routes.py terminal_edges.py test-replay.cjs test_manual.py verify.ps1
association.py verify_integration.py verify_integration_windows.py verify_integration_gui.py
desktop_linux.py isolated-kde.sh verify_explorer.py fixtures/explorer_receiver.rs
verify_integration_pty.py verify_viewer_pty.py pty_linux.py read_x_selection.py test_private_display.py
"""
OTHER = """
.gitattributes .gitignore
.github/engine.sha256 evidence/verified.json
evidence/terminal-replay.html evidence/accept/package.json
evidence/accept/evidence.log evidence/accept/replay.log evidence/accept/replay-check.log
tests/samples/conflict.json tests/samples/missing-entry.json tests/samples/success.json
crates/taba-core/tests/data/libarchive/COPYING
crates/taba-core/tests/data/libarchive/README.md
crates/taba-core/tests/data/libarchive/test_read_format_rar.LICENSE
crates/taba-core/tests/data/libarchive/test_read_format_rar5.LICENSE
"""
HISTORY = """
build/05-terminal-clean.log build/06-cli-clean.log
cli-before-streaming.jsonl initial-gui-extract.jpg initial-gui-keyboard.jpg
initial-gui-result.jpg initial-gui-return.jpg initial-gui-selection.jpg
initial-tui-keys.cast initial-tui-mouse.cast
source-build/clean-release.log source-build/clean-tests.log
source-build/clean-tests-cli.log source-build/smoke.log
source-build/clean-files.log source-build/clean-crypto.log
"""


def local_file(name):
    p = Path(name)
    require(
        p.as_posix() == name
        and not p.anchor
        and ".." not in p.parts
        and ":" not in name,
        "无效的归档路径",
    )
    require(
        p.parts
        and p.parts[0]
        in {
            ".cargo",
            ".github",
            ".gitattributes",
            ".gitignore",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "README.md",
            "build",
            "crates",
            "docs",
            "engine",
            "evidence",
            "packaging",
            "scripts",
            "third-party",
            "tests",
        },
        f"未授权的源码目录 {name}",
    )
    require(
        p.suffix.lower() not in (".exe", ".pdb", ".pyc", ".tmp")
        and p.name != "taba.settings.json",
        f"禁止加入 {name}",
    )
    f = ROOT
    for part in p.parts:
        f = f / part
        entry = f.lstat()
        require(
            not f.is_symlink()
            and not getattr(entry, "st_file_attributes", 0)
            & stat.FILE_ATTRIBUTE_REPARSE_POINT,
            f"跳过链接或重解析点 {name}",
        )
    require(f.is_file() and f.resolve().is_relative_to(ROOT), f"源码文件缺失 {name}")
    return f


def source_files():
    acceptance(False)
    run = load(EVIDENCE / "verified.json")
    build = load(EVIDENCE / "build/manifest.json")
    wanted = dict(build["source"])
    for name, sha in run["zip_files"].items():
        if name not in ("taba.exe", "taba_explorer.dll"):
            wanted[name] = sha
    for group in (build, run):
        for name, sha in group["evidence"].items():
            wanted["evidence/" + name] = sha
    for name in OTHER.split():
        wanted[name] = None
    for name in SCRIPTS.split():
        wanted["scripts/" + name] = None
    for name in HISTORY.split():
        if (EVIDENCE / name).is_file():
            wanted["evidence/" + name] = None
    for key, sha in wanted.items():
        actual = digest(local_file(key))
        require(not sha or actual == sha, f"归档来源与验收版本不一致 {key}")
        wanted[key] = actual
    return dict(sorted(wanted.items()))


def verify(file, files):
    with zipfile.ZipFile(file) as z:
        require(z.namelist() == list(files), "源码包清单不一致")
        for name, sha in files.items():
            require(
                hashlib.sha256(z.read(name)).hexdigest() == sha,
                f"源码包内容不一致 {name}",
            )


def pack(file, files):
    # Generate and read back the complete local ZIP before making it visible.
    # Creating a hardlink on the same NTFS volume fails for existing names.
    with tempfile.TemporaryDirectory(dir=file.parent, prefix=".taba-src-") as tmp:
        temp = Path(tmp) / "source.zip"
        with zipfile.ZipFile(temp, mode="x") as bundle:
            for name in files:
                entry = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
                entry.create_system = 0
                entry.external_attr = 0x20
                bundle.writestr(
                    entry,
                    local_file(name).read_bytes(),
                    compress_type=zipfile.ZIP_DEFLATED,
                    compresslevel=9,
                )
        verify(temp, files)
        signature = digest(temp)
        check = temp.with_suffix(".sha256")
        check.write_bytes(f"{signature}  {file.name}\n".encode("utf-8"))
        os.link(temp, file)
        os.link(check, Path(str(file) + ".sha256"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="只读核对现有源码 ZIP")
    parser.add_argument(
        "--tag", help="可选的额外文件名标识，仅限英文字母、数字、下划线和短横线"
    )
    args = parser.parse_args()
    if args.tag and not re.fullmatch("[A-Za-z0-9][A-Za-z0-9_-]{0,31}", args.tag):
        parser.error("无效的归档标识")
    tag = "-" + args.tag if args.tag else ""
    dist = ROOT / "dist"
    require(
        dist.resolve() == dist
        and not getattr(dist.lstat(), "st_file_attributes", 0)
        & stat.FILE_ATTRIBUTE_REPARSE_POINT,
        "输出目录禁止使用链接",
    )
    output = dist / f"Taba-source{tag}.zip"
    check = Path(str(output) + ".sha256")
    files = source_files()
    if not args.check:
        require(
            not os.path.lexists(output) and not os.path.lexists(check),
            "存在同名文件，请用 --check 核对或用 --tag 指定另一个名称",
        )
        pack(output, files)
    verify(output, files)
    sha = digest(output)
    require(
        check.read_text("utf-8").strip() == f"{sha}  {output.name}", "源码包摘要不符"
    )
    print(output, len(files), "个文件", output.stat().st_size, "字节")
    print("SHA-256", sha)


if __name__ == "__main__":
    main()
