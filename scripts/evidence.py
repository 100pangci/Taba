"""Check that this acceptance run belongs to the delivered Windows binaries.

Use only local manifests and inert output data. Never replay terminal output or
print input values from a failed test. This is a consistency check, not signing.
"""

import argparse
import hashlib
import json
import re
import struct
import zipfile
from pathlib import Path

from distribution import PACKAGES
from fixtures import DRIVER, digest

ROOT = Path(__file__).resolve().parents[1]
EVIDENCE = ROOT / "evidence"
BUILD = EVIDENCE / "build"
ACCEPT = EVIDENCE / "accept"
NAME = PACKAGES["windows"].stem()
BINS = {
    "完整 Taba/taba.exe": "target/release/taba.exe",
    "完整 Taba/taba_explorer.dll": "target/release/taba_explorer.dll",
    "完整 Taba/engine/7z.dll": "engine/7z.dll",
    "完整 Taba/engine/7z2606-src.tar.xz": "engine/7z2606-src.tar.xz",
}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def load(filename):
    return json.loads(filename.read_text(encoding="utf-8-sig"))


def write(filename, data):
    filename.write_text(
        json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf8"
    )


def hashes(files, base=ROOT):
    return {p.relative_to(base).as_posix(): digest(p) for p in sorted(files)}


def source_hashes():
    files = [
        ROOT / s
        for s in [
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            ".cargo/config.toml",
        ]
    ]
    for name in ("crates", "build"):
        files += [
            p
            for p in (ROOT / name).rglob("*")
            if p.is_file()
            and p.suffix
            in {".rs", ".cpp", ".h", ".zip", ".rar", ".toml", ".ico", ".rc"}
        ]
    for pattern in (
        "crates/taba-core/resources/i18n/*.json",
        "crates/taba-classic/resources/themes/*.json",
        "crates/taba-desktop/resources/fluent/manifest.json",
        "crates/taba-desktop/resources/fluent/ic_fluent_*.svg",
        "packaging/windows/action-*.xml",
        "packaging/windows/README.md",
    ):
        files.extend(ROOT.glob(pattern))
    return hashes(files)


def complete(path):
    data = path.read_text(encoding="utf-8")
    require(
        re.search(r"\nexit=0 elapsed_ms=\d+\s*\Z", data), f"未通过或未结束 {path.name}"
    )
    return data


def record_build(skip_render):
    logs = []
    for n in (1, 2, 3, 4, 7, 8, 10, 11, 12, 13, 14, 15):
        if n == 11 and skip_render:
            continue
        candidates = [
            p for p in BUILD.glob(f"{n:02d}-*.log") if not p.stem.endswith("-clean")
        ]
        require(len(candidates) == 1, f"缺少或重复的构建步骤 {n}")
        logs.append(candidates[0])
    logs.extend(BUILD / name for name in ("02b-clippy-gui.log", "03b-tests-gui.log", "fixtures.log"))
    for path in logs:
        complete(path)
    files = logs + [BUILD / "environment.txt", BUILD / "isolation.txt"]
    if not skip_render:
        for width, height in ((1000, 660), (800, 520)):
            log = complete(BUILD / "11-d3d11.log")
            require(
                f"7 toolbar icons present at {width}x{height}" in log, "未核对首帧图标"
            )
            for state in "main folder extract add advanced layout progress error delete preview menu conflict seven info search help settings retry tasks task-record overwrite history".split():
                image = EVIDENCE / "gpui-d3d11" / f"{state}-{width}.png"
                with image.open("rb") as stream:
                    header = stream.read(24)
                require(
                    header.startswith(b"\x89PNG\r\n\x1a\n"), f"图像损坏 {image.name}"
                )
                pw, ph = struct.unpack(">II", header[16:])
                require(
                    f"{state} {width}x{height}, {pw}x{ph} pixels" in log,
                    f"图像和渲染记录不一致 {image.name}",
                )
                files.append(image)
    write(
        BUILD / "manifest.json",
        dict(
            render=not skip_render,
            source=source_hashes(),
            binaries={part: digest(ROOT / p) for part, p in BINS.items()},
            evidence=hashes(files, EVIDENCE),
        ),
    )
    print("构建证据核对通过，已绑定源码、日志和二进制文件")


def verify_package(pkg):
    file = ROOT / "dist" / f"{NAME}.zip"
    checksum = digest(file)
    require(
        checksum == pkg["sha256"] and file.stat().st_size == pkg["bytes"],
        "便携 ZIP 与验收版本不一致",
    )
    require(
        file.with_suffix(".zip.sha256").read_text(encoding="ascii").strip()
        == f"{checksum}  {file.name}",
        "SHA-256 文件不一致",
    )
    parts = {p["path"]: p["sha256"] for p in pkg["files"]}
    with zipfile.ZipFile(file) as z:
        names = z.namelist()
        require(
            len(set(names)) == len(names) and len(names) >= 17, "ZIP 清单不完整或有重复"
        )
        hashes_in_zip = {}
        for name in names:
            require(
                re.fullmatch(r"[a-zA-Z0-9_./-]+", name)
                and not name.startswith("/")
                and ".." not in name
                and not name.endswith(("settings.json", ".log", ".cast")),
                "ZIP 有未授权路径",
            )
            with z.open(name) as stream:
                sha = hashlib.file_digest(stream, "sha256").hexdigest()
            hashes_in_zip[name] = sha
            require(
                sha == digest(ROOT / "dist" / NAME / name), f"解压版内容不同 {name}"
            )
            if name.endswith((".exe", ".dll", ".tar.xz")):
                require(
                    sha == parts.get("完整 Taba/" + name),
                    f"打包文件未在验收程序清单 {name}",
                )
            else:
                require(
                    sha == digest(ROOT / name), f"便携文档或许可证与源码不同 {name}"
                )
        require(
            set(hashes_in_zip).issuperset(
                [
                    "README.md",
                    "engine/License.txt",
                    "engine/7z2606-src.tar.xz",
                    "taba.exe",
                    "taba_explorer.dll",
                    "engine/7z.dll",
                    "third-party/cargo-licenses.tsv",
                ]
            ),
            "便携文件缺失",
        )
    return parts, hashes_in_zip


def verify_cast(path):
    count = 0
    with path.open(encoding="utf8") as stream:
        header = json.loads(next(stream))
        require(header["version"] == 2 and "ConPTY" in header["title"], "录屏头部错误")
        last = 0
        for line in stream:
            t, kind, payload = json.loads(line)
            require(
                kind in ("o", "r") and isinstance(payload, str),
                f"录屏包含输入事件 {path.name}",
            )
            require(t >= last - 0.03, f"录屏时间倒序 {path.name}")
            last = t
            count += 1
    require(count > 2, f"录屏过短 {path.name}")
    return count


def verify_routes(path, sha, pair):
    runs = load(path)
    require(
        {r["route"] for r in runs} == {"mouse", "keys", "basic"} and len(runs) == 3,
        "缺少终端路线",
    )
    for r in runs:
        require(
            r["program_sha256"] == sha and [r["columns"], r["rows"]] == [80, 24],
            "终端验证版本或尺寸不符",
        )
        mouse = r["route"] == "mouse"
        require(
            (r["keyboard_commands"] == 0) == mouse and (r["mouse_events"] > 0) == mouse,
            "路线混入其他输入",
        )
        require(r["output"] == pair, "终端输出与驱动样本不一致")
        scenarios = (1,) if r["route"] == "basic" else (1, 2, 3, 4)
        for n in scenarios:
            require(any(f"场景 {n}" in s for s in r["actions"]), f"缺少场景 {n}")


def verify_cli(path):
    rows = load(path)
    require(
        len(rows) >= 41 and {0, 1, 2, 3, 4} <= {r["exit"] for r in rows},
        f"CLI 用例不足 {path.name}",
    )
    for r in rows:
        if "--json" in r["arguments"]:
            result = r["result"]
            require(
                {"command", "schema_version", "status", "data", "error"}
                <= result.keys()
                and result["schema_version"] == 1,
                "CLI JSON 契约不符",
            )
            require(
                result["status"]
                == {0: "ok", 4: "partial", 130: "cancelled"}.get(r["exit"], "error"),
                "CLI 状态与退出码不符",
            )
    return len(rows)


def gpui_input(lines, run):
    cases = set(
        "zip64_limits driver desktop_workflow protected_delivery menu_and_edit overwrite_dialog ordinary_seven_and_zip_aes rar_read_only pause_read_tasks zip_header_warning recovery_notice address_history large_scope implicit_parents changed_target_and_cancelled_conflict".split()
    )
    rows = {key: {} for key in ("mouse", "keys")}
    for name, route, keys, mouse, edits, pickers in re.findall(
        r"TABA_INPUT (\w+) (mouse|keys) keyboard=(\d+) mouse=(\d+) edits=(\d+) pickers=(\d+)",
        lines,
    ):
        require(name in cases and name not in rows[route], "桌面输入路线缺少名称或重复")
        keys, mouse, edits, pickers = map(int, (keys, mouse, edits, pickers))
        require(
            (route == "keys" and keys > 0 and mouse == 0)
            or (route == "mouse" and keys == 0 and mouse > 0),
            "桌面单一输入路线混用了其他设备",
        )
        if name == "driver":
            require(pickers == 1, "桌面驱动包路径未经过选择器边界")
        rows[route][name] = dict(
            keyboard=keys, mouse=mouse, text_edits=edits, picker_callbacks=pickers
        )
    for group in rows.values():
        require(set(group) == cases, "桌面输入记录不完整")
    return dict(run=run, host="GPUI TestPlatform", cases=rows)


def acceptance(record):
    pkg = load(ACCEPT / "package.json")
    run = pkg["run"]
    require(record or pkg.get("finished"), "验收未结束")
    parts, zip_hashes = verify_package(pkg)
    manifest = load(BUILD / "manifest.json")
    require(
        manifest["source"] == source_hashes(), "构建后的源码或锁文件已变更，应重新构建"
    )
    require(parts == manifest["binaries"], "验收二进制文件和构建不一致")
    for path, sha in manifest["evidence"].items():
        require(digest(EVIDENCE / path) == sha, f"构建证据不一致 {path}")
    files = [BUILD / "manifest.json", EVIDENCE / "pe-imports.json"]
    for path in load(EVIDENCE / "pe-imports.json"):
        require(
            path["sha256"]
            == zip_hashes.get(
                "engine/7z.dll" if path["name"] == "7z.dll" else path["name"]
            ),
            "PE 检查版本错误",
        )
    logs = "pe gate-full tui-benchmark range-benchmark tui cli-full cross-prepare gpui-cross cross list-large manual-check security crypto console-probes disconnect terminal-edges extra-routes task-routes partial independent independent-crypto".split()
    if not pkg["probe_skipped"]:
        logs.append("desktop")
        desk = EVIDENCE / "desktop-benchmark.json"
        files.append(desk)
        require(
            load(desk)["exe_sha256"] == parts["完整 Taba/taba.exe"]
            and load(desk)["large"]["rows"] == 100000,
            "桌面计时版本或行数错误",
        )
    for stem in logs:
        path = ACCEPT / (stem + ".log")
        lines = complete(path)
        if stem != "gpui-cross":
            require(run in lines.splitlines()[0], f"日志不属于本次验收 {path.name}")
        else:
            require(
                "test result: ok." in lines
                and "desktop_pointer_route" in lines
                and "desktop_keyboard_route" in lines
                and "keyboard_zip_header_warning" in lines
                and "pointer_zip_header_warning" in lines
                and "pointer_stage_recovery" in lines
                and "keyboard_stage_recovery" in lines
                and "pointer_address_history" in lines
                and "keyboard_address_history" in lines
                and "pointer_large_scope" in lines
                and "keyboard_large_scope" in lines
                and "pointer_implicit_parents" in lines
                and "keyboard_implicit_parents" in lines
                and "help_reports_pointer_delivery_and_size" in lines
                and "keyboard_changed_target_and_cancelled_conflict" in lines
                and "pointer_changed_target_and_cancelled_conflict" in lines
                and "mixed_keyboard_marks_and_pointer_confirmation" in lines
                and "pointer_drag_wheel_scale_and_release" in lines
                and "native_close_callback_while_backend_paused" in lines
                and "returned to same paused task" in lines
                and lines.count("paused 180 ms") >= 12,
                "缺少 GPUI 路线",
            )
            audit = gpui_input(lines, run)
            target = ACCEPT / "gpui-input.json"
            if record:
                write(target, audit)
            else:
                require(load(target) == audit, "GPUI 输入数量与日志不一致")
            files.append(target)
        if stem == "disconnect":
            require(
                lines.count("Remaining staging directories 0") == 3
                and "Direct and recursive creates blocked" in lines,
                "缺少宿主断开或强制结束后的暂存检查",
            )
        if stem == "security":
            require(
                "Confirmed implicit parent inventory" in lines,
                "缺少 CLI 隐式父目录核对",
            )
            require(
                "ZIP64 declared 1099511627777 actual 1 byte: limit" in lines
                and lines.count("actual 1 byte: corrupt") == 2
                and (
                    "actual 1 byte: space" in lines or "Free capacity >= 1 TiB" in lines
                ),
                "缺少长度异常和磁盘空间检查",
            )
        if stem in ("crypto", "independent-crypto"):
            require(
                "Rejected empty encrypted input without creating destination parents"
                in lines,
                "缺少失败建包目录验证",
            )
        if stem == "terminal-edges":
            require(
                all(f"右键 {n}/{n}" in lines for n in (0, 1, 4))
                and "双击行 3" in lines
                and "滚轮 3" in lines
                and "事件计数 100 × 28" in lines
                and "帮助保持打开时尺寸更新" in lines
                and "Ctrl-click on same row without opening" in lines,
                "缺少帮助页宿主事件核对",
            )
        if stem == "extra-routes":
            require(
                lines.count("ZIP64 单次展开上限") == 2, "缺少终端 ZIP64 安全限制检查"
            )
            require(lines.count("显式空目录仍可访问") == 2, "缺少多层目录移除复测")
            require(
                lines.count("清单保留先前跳过的 CAT") == 2
                and lines.count("拒绝覆盖新版本") == 2,
                "缺少冲突后取消和等长改写的双路线核对",
            )
        if stem == "partial":
            require(
                "CLI cancelled with exit 130" in lines
                and lines.count("Review list matches") == 2,
                "未核对中断交付清单",
            )
        if stem == "task-routes":
            require(lines.count("360 ms") == 8, "缺少暂停和恢复计数")
        files.append(path)
    exe = parts["完整 Taba/taba.exe"]
    bench = EVIDENCE / "tui-benchmark.json"
    files.append(bench)
    require(load(bench)["exe_sha256"] == exe, "终端计时版本错误")
    timing = ACCEPT / "range-times.json"
    values = load(timing)
    require(
        values["program_sha256"] == exe
        and values["entries"] == 100000
        and values["trials"] >= 5
        and all(
            len(values["timing"][name]["ms"]) == values["trials"]
            for name in ("all_checked", "folder", "subset")
        )
        and values["switched_scope"] == "文書 000000.txt"
        and not values["unexpected_files"],
        "范围切换或计时校验失败",
    )
    files.append(timing)
    pair = {
        Path(k).name: hashlib.sha256(b).hexdigest()
        for k, b in DRIVER.items()
        if k.startswith("Drivers/x64/") and k.endswith((".cat", ".inf"))
    }
    cross = load(EVIDENCE / "cross.json")
    files.append(EVIDENCE / "cross.json")
    require(cross["program_sha256"] == exe, "跨入口验证版本错误")
    require(
        set(cross["driver_pairs"])
        == {"cli", "gpui-keys", "gpui-mouse", "tui-mouse", "tui-keys", "tui-basic"}
        and all(v == pair for v in cross["driver_pairs"].values()),
        "驱动提取结果不一致",
    )
    require(
        len(cross["archives"]) == 10
        and all(len(r["readers"]) >= 2 for r in cross["archives"].values()),
        "缺少互操作测试",
    )
    for path, version in [
        (EVIDENCE / "conpty/routes.json", exe),
        (ACCEPT / "independent.json", exe),
    ]:
        verify_routes(path, version, pair)
        files.append(path)
    cli = {}
    for mode in ["full"]:
        path = ACCEPT / f"cli-{mode}.json"
        cli[mode] = verify_cli(path)
        files.append(path)
    cast_events = {}
    for name in "tui-mouse tui-keys tui-basic mixed resize open-picker preview cancel-exit extra-mouse extra-keys task-mouse task-keys partial-mouse partial-keys".split():
        path = EVIDENCE / "conpty" / (name + ".cast")
        cast_events[name] = verify_cast(path)
        files.append(path)
    for path in files:
        # Do not copy any personal path into a failing diagnostic.
        content = path.read_text(encoding="utf8")
        require(
            str(Path.home()).lower() not in content.replace("\\\\", "\\").lower(),
            f"发现未脱敏的用户路径 {path.name}",
        )
    summary = dict(
        run=run,
        zip=pkg["sha256"],
        render=manifest["render"],
        desktop_benchmark=not pkg["probe_skipped"],
        cli_cases=cli,
        casts=cast_events,
        archive_readbacks=sum(
            len(item["readers"]) for item in cross["archives"].values()
        ),
        driver_pair=pair,
        zip_files=zip_hashes,
        evidence=hashes(files, EVIDENCE),
    )
    result = EVIDENCE / "verified.json"
    if record:
        write(result, summary)
    else:
        require(load(result) == summary, "验收清单与文件不符")
    print(
        f"验收证据核对通过 {run}，{len(zip_hashes)} 个便携文件，{len(cast_events)} 份终端录屏，{sum(cli.values())} 项 CLI 检查，{summary['archive_readbacks']} 次交叉读回"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "action", choices=["build", "record", "verify"], nargs="?", default="verify"
    )
    parser.add_argument("--skip-render", action="store_true")
    args = parser.parse_args()
    if args.action == "build":
        record_build(args.skip_render)
    else:
        acceptance(args.action == "record")
