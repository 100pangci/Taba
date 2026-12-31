"""Verify the packaged `taba view` JSON contract using synthetic private files."""
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import zlib


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def zip_bytes(entries):
    local = bytearray()
    central = bytearray()
    for raw_name, body in entries:
        offset = len(local)
        checksum = zlib.crc32(body) & 0xFFFFFFFF
        local.extend(struct.pack(
            "<IHHHHHIIIHH", 0x04034B50, 20, 0, 0, 0, 0, checksum,
            len(body), len(body), len(raw_name), 0,
        ))
        local.extend(raw_name)
        local.extend(body)
        central.extend(struct.pack(
            "<IHHHHHHIIIHHHHHII", 0x02014B50, 20, 20, 0, 0, 0, 0,
            checksum, len(body), len(body), len(raw_name), 0, 0, 0, 0, 0,
            offset,
        ))
        central.extend(raw_name)
    directory_offset = len(local)
    local.extend(central)
    local.extend(struct.pack(
        "<IHHHHIIH", 0x06054B50, 0, 0, len(entries), len(entries),
        len(central), directory_offset, 0,
    ))
    return bytes(local)


def png_bytes(width, height):
    def chunk(kind, body):
        payload = kind + body
        return struct.pack(">I", len(body)) + payload + struct.pack(
            ">I", zlib.crc32(payload) & 0xFFFFFFFF
        )

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IEND", b"")


def jpeg_bytes(width, height):
    frame = bytes((8,)) + struct.pack(">HH", height, width) + bytes((3,))
    frame += b"\x01\x11\x00\x02\x11\x00\x03\x11\x00"
    return b"\xff\xd8\xff\xc0" + struct.pack(">H", len(frame) + 2) + frame + b"\xff\xd9"


def webp_bytes(width, height):
    extension = b"\x00\x00\x00\x00"
    extension += (width - 1).to_bytes(3, "little")
    extension += (height - 1).to_bytes(3, "little")
    chunk = b"VP8X" + struct.pack("<I", len(extension)) + extension
    body = b"WEBP" + chunk
    return b"RIFF" + struct.pack("<I", len(body)) + body


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def inventory(folder):
    result = {}
    for path in folder.rglob("*"):
        relative = path.relative_to(folder).as_posix()
        if path.is_symlink():
            result[relative] = "symlink"
        elif path.is_dir():
            result[relative] = "directory"
        else:
            result[relative] = sha256(path)
    return result


def clean_environment(root):
    home = root / "home"
    local = root / "local"
    appdata = root / "appdata"
    state = root / "state"
    config = root / "config"
    cache = root / "cache"
    runtime = root / "runtime"
    temporary = root / "tmp"
    for folder in (home, local, appdata, state, config, cache, runtime, temporary):
        folder.mkdir()
    runtime.chmod(0o700)

    if sys.platform == "win32":
        system_root = os.environ.get("SystemRoot", r"C:\Windows")
        environment = {
            "SystemRoot": system_root,
            "WINDIR": system_root,
            "COMSPEC": str(Path(system_root) / "System32" / "cmd.exe"),
            "PATH": os.pathsep.join((system_root, str(Path(system_root) / "System32"))),
            "USERPROFILE": str(home),
            "LOCALAPPDATA": str(local),
            "APPDATA": str(appdata),
            "TEMP": str(temporary),
            "TMP": str(temporary),
        }
    else:
        environment = {
            "PATH": os.defpath,
            "HOME": str(home),
            "TMPDIR": str(temporary),
            "LANG": "C",
            "LC_ALL": "C",
            "XDG_CONFIG_HOME": str(config),
            "XDG_STATE_HOME": str(state),
            "XDG_CACHE_HOME": str(cache),
            "XDG_RUNTIME_DIR": str(runtime),
        }
    return environment, temporary, runtime, state, local


def package_flavor(executable, environment, cwd):
    process = subprocess.run(
        [str(executable), "--build-features"],
        cwd=cwd,
        env=environment,
        input=b"",
        capture_output=True,
        timeout=8,
    )
    require(process.returncode == 0 and not process.stderr, "无法读取构建功能")
    try:
        features = json.loads(process.stdout)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise AssertionError("构建功能输出不是 JSON") from error
    require(
        isinstance(features, dict)
        and isinstance(features.get("gui"), bool)
        and isinstance(features.get("tui"), bool),
        "构建功能字段无效",
    )
    pair = features["gui"], features["tui"]
    if sys.platform == "linux":
        flavors = {
            (False, False): "Linux 精简 CLI",
            (False, True): "Linux 终端包",
            (True, True): "Linux 完整包",
        }
    elif sys.platform == "win32":
        flavors = {(True, True): "Windows 完整包"}
    else:
        raise AssertionError("此脚本只支持 Linux 与 Windows")
    require(pair in flavors, "二进制功能组合不属于受测包型")
    return flavors[pair]


class Viewer:
    def __init__(self, executable, cwd, environment, inputs, temporary, runtime):
        self.executable = executable
        self.cwd = cwd
        self.environment = environment
        self.inputs = inputs
        self.original_inputs = inventory(inputs)
        self.temporary = temporary
        self.runtime = runtime

    def invoke(self, label, path, *options, succeeds=True, timeout=12):
        process = subprocess.run(
            [str(self.executable), "view", str(path), *map(str, options), "--json"],
            cwd=self.cwd,
            env=self.environment,
            input=b"",
            capture_output=True,
            timeout=timeout,
        )
        require(not process.stderr, f"{label}: JSON 调用写入 stderr")
        try:
            document = json.loads(process.stdout)
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise AssertionError(
                f"{label}: stdout 不是 JSON，退出码 {process.returncode}"
            ) from error
        require(
            isinstance(document, dict)
            and document.get("schema_version") == 1
            and document.get("command") == "view",
            f"{label}: JSON 顶层契约无效",
        )
        if succeeds:
            require(
                process.returncode == 0 and document.get("status") == "ok",
                f"{label}: 成功用例被拒绝",
            )
            data = document.get("data")
            require(isinstance(data, dict), f"{label}: data 不是对象")
            required = {
                "name", "size", "staged", "encoding", "replacements",
                "offset", "next", "hit", "lines", "image", "checksums",
                "matches",
            }
            require(required <= data.keys(), f"{label}: data 缺少字段")
            require(isinstance(data["name"], str), f"{label}: name 类型无效")
            require(
                isinstance(data["size"], int) and not isinstance(data["size"], bool),
                f"{label}: size 类型无效",
            )
            require(isinstance(data["staged"], bool), f"{label}: staged 类型无效")
            require(isinstance(data["encoding"], str), f"{label}: encoding 类型无效")
            require(isinstance(data["replacements"], bool), f"{label}: replacements 类型无效")
            for field in ("offset", "next"):
                require(
                    isinstance(data[field], int) and not isinstance(data[field], bool),
                    f"{label}: {field} 类型无效",
                )
            require(
                data["hit"] is None
                or (isinstance(data["hit"], int) and not isinstance(data["hit"], bool)),
                f"{label}: hit 类型无效",
            )
            require(isinstance(data["lines"], list), f"{label}: lines 类型无效")
            require(
                all(isinstance(line, str) for line in data["lines"]),
                f"{label}: lines 元素类型无效",
            )
            require(
                data["image"] is None or isinstance(data["image"], dict),
                f"{label}: image 类型无效",
            )
            require(
                data["checksums"] is None or isinstance(data["checksums"], dict),
                f"{label}: checksums 类型无效",
            )
            require(
                data["matches"] is None or isinstance(data["matches"], bool),
                f"{label}: matches 类型无效",
            )
        else:
            require(
                process.returncode != 0 and document.get("status") == "error",
                f"{label}: 错误用例未被拒绝",
            )
            data = document.get("data")
        # The per-user scratch root is shared by all live readers. It may
        # persist, but not a single stage directory, pin, record or payload.
        root = f"taba-layers-{os.geteuid()}" if sys.platform == "linux" else "Taba-Layers"
        require(inventory(self.temporary) in ({}, {root: "directory"}), f"{label}: 临时目录有残留")
        if sys.platform == "linux" and (self.temporary / root).exists():
            require((self.temporary / root).stat().st_mode & 0o077 == 0, f"{label}: 暂存根目录非私有")
        require(not any(self.runtime.iterdir()), f"{label}: 运行时目录有残留")
        require(inventory(self.inputs) == self.original_inputs, f"{label}: 输入样本被改写")
        return data


def line_dump(data):
    return json.dumps(data["lines"], ensure_ascii=False)


def verify_checksums(data, body):
    checksums = data["checksums"]
    require(isinstance(checksums, dict), "checksum: checksums 缺失")
    expected_crc = f"{zlib.crc32(body) & 0xFFFFFFFF:08x}"
    actual_crc = checksums.get("crc32")
    if isinstance(actual_crc, int):
        require(actual_crc == int(expected_crc, 16), "checksum: CRC-32 不匹配")
    else:
        require(
            isinstance(actual_crc, str)
            and actual_crc.lower().removeprefix("0x").zfill(8) == expected_crc,
            "checksum: CRC-32 不匹配",
        )
    require(
        str(checksums.get("md5", "")).lower() == hashlib.md5(body).hexdigest(),
        "checksum: MD5 不匹配",
    )
    require(
        str(checksums.get("sha256", "")).lower() == hashlib.sha256(body).hexdigest(),
        "checksum: SHA-256 不匹配",
    )


def verify_images(viewer, cases):
    for path, body, format_name, width, height in cases:
        data = viewer.invoke(f"image {format_name}", path)
        image = data["image"]
        require(isinstance(image, dict), f"image {format_name}: 元数据缺失")
        require(
            isinstance(image.get("format"), str)
            and image["format"].casefold() == format_name,
            f"image {format_name}: 格式错误",
        )
        require(image.get("width") == width, f"image {format_name}: 宽度错误")
        require(image.get("height") == height, f"image {format_name}: 高度错误")
        require("detail" in image, f"image {format_name}: detail 缺失")
        require(data["size"] == len(body), f"image {format_name}: size 错误")


def verify_viewer(executable):
    with tempfile.TemporaryDirectory(prefix="tv-") as temporary_root:
        root = Path(temporary_root)
        inputs = root / "in"
        inputs.mkdir()
        environment, temporary, runtime, state, local = clean_environment(root)
        flavor = package_flavor(executable, environment, root)

        text = "alpha\nβeta\nfinal needle\n".encode("utf-8")
        text_path = inputs / "text.txt"
        text_path.write_bytes(text)
        binary = b"\x00\xff\x01TABA\x7f"
        binary_path = inputs / "sample.bin"
        binary_path.write_bytes(binary)
        bad_utf8 = inputs / "bad-utf8.txt"
        bad_utf8.write_bytes(b"valid-\xff-end\n")
        unknown = inputs / "unknown.bin"
        unknown.write_bytes(b"\x00\x91\x02\xfe\x7f")
        cross = inputs / "cross.txt"
        cross.write_bytes(b"A" * 65534 + b"cross-block-marker\nend\n")
        long_line = inputs / "long.txt"
        long_line.write_bytes(b"Z" * (512 * 1024) + b"tail-marker\n")

        payload = "中文编码独立\n".encode("gb18030")
        leaf = zip_bytes([("日本note.txt".encode("cp932"), payload)])
        middle = zip_bytes([(b"payload.zip", leaf)])
        outer = inputs / "outer.zip"
        outer.write_bytes(zip_bytes([("内层.zip".encode("gbk"), middle)]))
        images = (
            ("sample.png", png_bytes(17, 9), "png", 17, 9),
            ("sample.jpg", jpeg_bytes(23, 11), "jpeg", 23, 11),
            ("sample.webp", webp_bytes(31, 13), "webp", 31, 13),
        )
        for name, body, _, _, _ in images:
            (inputs / name).write_bytes(body)
        image_cases = tuple(
            (inputs / name, body, format_name, width, height)
            for name, body, format_name, width, height in images
        )

        viewer = Viewer(executable, root, environment, inputs, temporary, runtime)

        basic = viewer.invoke("plain text", text_path, "--rows", 4)
        require(basic["size"] == len(text) and not basic["staged"], "plain text: metadata 错误")
        require("alpha" in line_dump(basic) and "βeta" in line_dump(basic), "plain text: 内容缺失")
        require(basic["checksums"] is None and basic["matches"] is None, "plain text: 意外计算摘要")

        second_line = viewer.invoke("one-based line", text_path, "--line", 2, "--rows", 1)
        require(second_line["offset"] == len("alpha\n".encode()), "line: 起始字节错误")
        require("βeta" in line_dump(second_line), "line: 未返回第二行")
        require(len(second_line["lines"]) <= 1, "line: rows 限制失效")

        by_offset = viewer.invoke("byte offset", text_path, "--offset", 6, "--rows", 1)
        require(by_offset["offset"] == 6 and "βeta" in line_dump(by_offset), "offset: 定位错误")
        require(by_offset["next"] >= by_offset["offset"], "offset: next 倒退")

        found = viewer.invoke("text search", text_path, "--find", "needle")
        require(found["hit"] is not None and "needle" in line_dump(found), "find: 未命中")
        cross_hit = viewer.invoke("cross-block search", cross, "--find", "cross-block-marker")
        require(
            cross_hit["hit"] is not None and "cross-block-marker" in line_dump(cross_hit),
            "跨块查找未命中",
        )
        long_result = viewer.invoke(
            "long line bounds", long_line, "--find", "tail-marker", "--wrap", 80, "--rows", 3
        )
        require(long_result["hit"] is not None, "long line: 未命中末尾")
        require(len(long_result["lines"]) <= 3, "long line: rows 限制失效")
        require(len(json.dumps(long_result, ensure_ascii=False)) < 16384, "long line: 输出未受限")

        default_hex = viewer.invoke("binary default hex", binary_path)
        require(default_hex["image"] is None, "binary: 意外识别为图片")
        default_hex_text = line_dump(default_hex).lower().replace(" ", "")
        require("00ff01" in default_hex_text, "binary: 默认十六进制缺失")
        forced_hex = viewer.invoke("explicit hex", text_path, "--hex")
        forced_hex_text = line_dump(forced_hex).lower().replace(" ", "")
        require("616c706861" in forced_hex_text, "hex: 未输出文本字节")

        checksummed = viewer.invoke("checksums", text_path, "--checksum")
        verify_checksums(checksummed, text)
        comparisons = (
            hashlib.sha256(text).hexdigest(),
            hashlib.md5(text).hexdigest(),
            f"{zlib.crc32(text) & 0xFFFFFFFF:08x}",
        )
        wrong_body = b"different synthetic data"
        wrong_comparisons = (
            hashlib.sha256(wrong_body).hexdigest(),
            hashlib.md5(wrong_body).hexdigest(),
            f"{zlib.crc32(wrong_body) & 0xFFFFFFFF:08x}",
        )
        for index, (expected, mismatch_value) in enumerate(
            zip(comparisons, wrong_comparisons), start=1
        ):
            matching = viewer.invoke(
                f"matching compare {index}", text_path, "--compare", expected
            )
            require(matching["matches"] is True, f"compare {index}: 正确摘要未匹配")
            verify_checksums(matching, text)
            mismatch = viewer.invoke(
                f"mismatching compare {index}",
                text_path,
                "--compare",
                mismatch_value,
            )
            require(mismatch["matches"] is False, f"compare {index}: 错误摘要未返回 false")

        decoded = viewer.invoke(
            "content encoding",
            bad_utf8,
            "--content-encoding",
            "utf-8",
        )
        require(decoded["replacements"] is True, "encoding: replacement 标记缺失")
        require("\ufffd" in line_dump(decoded), "encoding: 替换字符缺失")

        nested = viewer.invoke(
            "nested ZIP with separate encodings",
            outer,
            "--inner-encoding",
            "gbk",
            "--inner",
            "内层.zip",
            "--inner",
            "payload.zip",
            "--encoding",
            "cp932",
            "--entry",
            "日本note.txt",
            "--content-encoding",
            "gb18030",
        )
        require(nested["staged"] and nested["size"] == len(payload), "nested: 暂存或大小错误")
        require(nested["name"].endswith("note.txt"), "nested: 成员名称错误")
        require("中文编码独立" in line_dump(nested), "nested: 内容编码错误")
        require(
            isinstance(nested["encoding"], str)
            and nested["encoding"].casefold().replace("-", "") == "gb18030",
            "nested: 内容编码字段错误",
        )

        independently_decoded = viewer.invoke(
            "ZIP name and content encodings remain independent",
            outer,
            "--inner-encoding",
            "cp936",
            "--inner",
            "内层.zip",
            "--inner",
            "payload.zip",
            "--encoding",
            "cp932",
            "--entry",
            "日本note.txt",
            "--content-encoding",
            "utf-8",
        )
        require(independently_decoded["name"].endswith("note.txt"), "independent encoding: ZIP 名称解码失败")
        require(independently_decoded["replacements"], "independent encoding: 内容替换标记缺失")
        viewer.invoke(
            "wrong ZIP name encoding",
            outer,
            "--inner-encoding",
            "cp437",
            "--inner",
            "内层.zip",
            "--inner",
            "payload.zip",
            "--encoding",
            "cp932",
            "--entry",
            "日本note.txt",
            "--content-encoding",
            "gb18030",
            succeeds=False,
        )

        verify_images(viewer, image_cases)

        viewer.invoke("unsupported compare format", text_path, "--compare", "unknown-format", succeeds=False)
        viewer.invoke("invalid content encoding", text_path, "--content-encoding", "no-such-codec", succeeds=False)
        viewer.invoke("conflicting selectors", text_path, "--line", 1, "--offset", 0, succeeds=False)
        viewer.invoke("zero line", text_path, "--line", 0, succeeds=False)
        viewer.invoke("zero rows", text_path, "--rows", 0, succeeds=False)
        viewer.invoke("zero wrap", text_path, "--wrap", 0, succeeds=False)
        viewer.invoke("row limit", text_path, "--rows", 1000000, succeeds=False)
        viewer.invoke("wrap limit", text_path, "--wrap", 1000000, succeeds=False)
        viewer.invoke("missing file", inputs / "missing.txt", succeeds=False)

        edit_directories = (
            state / "taba" / "edits",
            local / "taba" / "edits",
        )
        for folder in edit_directories:
            require(
                not folder.exists() or not any(folder.rglob("*")),
                "view: 生成了编辑记录",
            )
        return flavor


def main():
    if len(sys.argv) != 2:
        raise SystemExit("用法：python3 -I scripts/verify_viewer.py <taba>")
    executable = Path(sys.argv[1]).resolve(strict=True)
    require(executable.is_file(), "taba 路径不是文件")
    flavor = verify_viewer(executable)
    print(f"通过：{flavor} 的 view JSON、编码、边界、摘要和图片元数据回归")


if __name__ == "__main__":
    # Windows CI redirects both streams and may default to a legacy code page.
    # Keep the package label and failure diagnostics readable in the job log.
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    try:
        main()
    except (AssertionError, OSError, subprocess.SubprocessError) as error:
        print(f"失败：{error}", file=sys.stderr)
        raise SystemExit(1) from None
