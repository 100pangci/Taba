"""Exercise the F4 viewer through isolated Linux terminal input."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import termios
import time
import zipfile

sys.dont_write_bytecode = True

from PIL import Image


DRIVER = Path(__file__).with_name("pty_linux.py")
SPEC = importlib.util.spec_from_file_location("viewer_pty_linux", DRIVER)
UI = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(UI)

READ_BLOCK = 64 * 1024
QUERY = "cross-block-marker"


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def clean(text, root, executable, output):
    value = str(text)
    for old, new in (
        (str(root), "<sample>"),
        (Path(root).name, "<sample>"),
        (str(executable), "<executable>"),
        (str(output), "<evidence>"),
        (str(Path.home()), "<home>"),
    ):
        if old:
            value = value.replace(old, new)
    return re.sub(r"/(?:tmp|var/tmp)/[^ \n]+", "<temporary>", value)


def screen_wait(terminal, needle, root, executable, output, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        screen = terminal.read(0.1)
        if needle in screen:
            return screen
    raise AssertionError(
        f"screen did not show {needle!r}\n"
        f"{clean(terminal.text_screen(), root, executable, output)}"
    )


def require_screen(terminal, needle, root, executable, output):
    screen = terminal.read(0.2)
    if needle not in screen:
        raise AssertionError(f"screen did not contain {needle!r}")
    return screen


def raw_key(terminal, sequence):
    terminal.counts["keys"] += 1
    os.write(terminal.fd, sequence)
    terminal.read(0.12)


def control_arrow(terminal, direction):
    code = b"C" if direction == "right" else b"D"
    raw_key(terminal, b"\x1b[1;5" + code)


def private_environment(root):
    home = root / "home"
    config = root / "config"
    state = root / "state"
    cache = root / "cache"
    runtime = root / "runtime"
    temporary = root / "tmp"
    for folder in (home, config, state, cache, runtime, temporary):
        folder.mkdir(parents=True)
    runtime.chmod(0o700)
    return {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(config),
        "XDG_STATE_HOME": str(state),
        "XDG_CACHE_HOME": str(cache),
        "XDG_RUNTIME_DIR": str(runtime),
        "TMPDIR": str(temporary),
        "TERM": "xterm-256color",
        "LANG": "C.UTF-8",
        "LC_MESSAGES": "zh_CN.UTF-8",
        "PATH": os.defpath,
        "EDITOR": "__taba_pty_no_external_editor__",
        "VISUAL": "__taba_pty_no_external_editor__",
    }


def disk_text():
    lines = [f"line-{index:05d}-data\n".encode() for index in range(1, 4001)]
    prefix = b"".join(lines) + b"p\n" * 764
    if len(prefix) != READ_BLOCK - 8:
        raise AssertionError("synthetic cross-block prefix has an invalid size")
    first = b"first " + QUERY.encode() + b" first-hit"
    if len(prefix) + len(b"first ") != READ_BLOCK - 2:
        raise AssertionError("synthetic query does not cross the read boundary")
    return (
        prefix
        + first
        + b"\n"
        + b"q\n" * 1500
        + b"second "
        + QUERY.encode()
        + b" second-hit\n"
    )


def packed_text():
    return "".join(
        "archive-page-one\n" if index == 1
        else "archive-page-two\n" if index == 260
        else f"archive-line-{index:05d}\n"
        for index in range(1, 601)
    ).encode()


def make_fixture(work):
    work.mkdir(parents=True)
    disk = work / "01-disk.txt"
    disk.write_bytes(disk_text())
    legacy = work / "02-legacy.txt"
    legacy.write_bytes("GBK-编码样本\n第二行内容\n".encode("gbk"))

    first = work / "03-first.png"
    Image.new("RGB", (3, 2), (220, 30, 40)).save(first, format="PNG")
    second = work / "04-second.png"
    Image.new("RGB", (5, 4), (20, 80, 220)).save(second, format="PNG")

    archive_path = work / "05-bundle.zip"
    archive_body = packed_text()
    with zipfile.ZipFile(archive_path, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("packed.txt", archive_body)
        archive.writestr("sentinel.bin", b"synthetic-sentinel")

    source_hashes = {
        path.name: digest(path)
        for path in (disk, legacy, first, second, archive_path)
    }
    return source_hashes


def launch(work, root, route, counts):
    environment = private_environment(root)
    terminal = UI.Terminal(
        work,
        env=environment,
        root=root,
        prefix=f"viewer-{route}",
        counts=counts,
    )
    screen_wait(terminal, "Taba", root, UI.exe, UI.output)
    return terminal, environment


def assert_no_edit_copies(root):
    edit_store = root / "state" / "taba" / "edits"
    if edit_store.exists() and any(edit_store.iterdir()):
        raise AssertionError("viewer created an edit copy")


def assert_staging_clean(root):
    staging = root / "tmp" / f"taba-layers-{os.geteuid()}"
    if staging.exists():
        if staging.stat().st_mode & 0o077:
            raise AssertionError("private staging directory has broad permissions")
        if any(staging.iterdir()):
            raise AssertionError("viewer left staged member data behind")


def finish_terminal(terminal):
    if terminal.process.poll() is None:
        terminal.process.kill()
        terminal.process.wait(timeout=5)
    try:
        os.close(terminal.fd)
    except OSError:
        pass


def exit_cleanly(terminal):
    terminal.key("f10")
    code = terminal.process.wait(timeout=8)
    if code != 0:
        raise AssertionError(f"terminal exited with status {code}")
    if termios.tcgetattr(terminal.fd) != terminal.initial_termios:
        raise AssertionError("terminal settings were not restored")
    os.close(terminal.fd)


def keyboard_route(root, work, initial_hashes, evidence):
    counts = {"keys": 0, "mouse": 0, "text": 0}
    terminal, _ = launch(work, root, "keys", counts)
    try:
        if not terminal.at_path(str(work)) or terminal.at_path(str(root / "other" / work.name)):
            raise AssertionError("full path and breadcrumb do not identify the current directory")
        evidence.append("keyboard_path_requires_parent_match")
        terminal.move_to("01-disk.txt")
        terminal.key("f4")
        screen_wait(terminal, "line-00001-data", root, UI.exe, UI.output)
        evidence.append("keyboard_f4_disk_open")

        control_arrow(terminal, "right")
        screen_wait(terminal, "line-00260-data", root, UI.exe, UI.output)
        control_arrow(terminal, "left")
        screen_wait(terminal, "line-00001-data", root, UI.exe, UI.output)
        evidence.append("keyboard_disk_paging")

        terminal.key("ctrl-f")
        screen_wait(terminal, "查找文本", root, UI.exe, UI.output)
        terminal.paste(QUERY)
        terminal.key("enter")
        screen_wait(terminal, "cross-block-marker first-hit", root, UI.exe, UI.output)
        terminal.key("f3")
        screen_wait(terminal, "cross-block-marker second-hit", root, UI.exe, UI.output)
        evidence.append("keyboard_cross_block_search_next")

        terminal.key("ctrl-g")
        screen_wait(terminal, "跳至行号", root, UI.exe, UI.output)
        terminal.paste("3200")
        terminal.key("enter")
        screen_wait(terminal, "line-03200-data", root, UI.exe, UI.output)
        evidence.append("keyboard_ctrl_g_line_jump")

        terminal.key("esc")
        terminal.key("f4")
        screen_wait(terminal, "line-00001-data", root, UI.exe, UI.output)
        terminal.key("esc")
        evidence.append("keyboard_list_selection_preserved")

        terminal.move_to("02-legacy.txt")
        terminal.key("f4")
        screen_wait(terminal, "GBK-编码样本", root, UI.exe, UI.output)
        terminal.key("f2", "right", "tab", "right", "right", "tab", "tab", "enter")
        screen_wait(terminal, "GBK", root, UI.exe, UI.output)
        screen_wait(terminal, "GBK-编码样本", root, UI.exe, UI.output)
        evidence.append("keyboard_f2_encoding")

        terminal.key("h")
        screen_wait(terminal, "十六进制", root, UI.exe, UI.output)
        terminal.key("h")
        screen_wait(terminal, "GBK-编码样本", root, UI.exe, UI.output)
        evidence.append("keyboard_hex_toggle")

        terminal.key("f6")
        checksums = screen_wait(terminal, "SHA-256", root, UI.exe, UI.output)
        if initial_hashes["02-legacy.txt"] not in checksums:
            raise AssertionError("F6 SHA-256 does not match the disk sample")
        terminal.key("tab", "enter")
        screen_wait(terminal, "已复制到 Taba 内部缓冲区", root, UI.exe, UI.output)
        terminal.key("esc")
        evidence.append("keyboard_f6_checksum_copy")

        terminal.key("esc")
        assert_no_edit_copies(root)
        assert_staging_clean(root)
        if {path.name: digest(path) for path in work.iterdir() if path.is_file()} != initial_hashes:
            raise AssertionError("disk samples or archive changed during viewing")
        evidence.append("keyboard_no_edit_copy_or_source_change")

        exit_cleanly(terminal)
        evidence.append("keyboard_terminal_restored")
    finally:
        finish_terminal(terminal)
    return counts


def mouse_route(root, work, initial_hashes, evidence):
    counts = {"keys": 0, "mouse": 0, "text": 0}
    terminal, _ = launch(work, root, "mouse", counts)
    try:
        terminal.click_text("03-first.png", min_y=6)
        terminal.key("f4")
        screen_wait(terminal, "3 × 2", root, UI.exe, UI.output)
        require_screen(terminal, "PNG", root, UI.exe, UI.output)
        terminal.click_button("下一项")
        screen_wait(terminal, "5 × 4", root, UI.exe, UI.output)
        terminal.click_button("上一项")
        screen_wait(terminal, "3 × 2", root, UI.exe, UI.output)
        evidence.append("mouse_image_metadata_previous_next")

        terminal.click_button("关闭")
        terminal.key("f4")
        screen_wait(terminal, "3 × 2", root, UI.exe, UI.output)
        terminal.click_button("关闭")
        evidence.append("mouse_image_selection_preserved")

        terminal.click_text("05-bundle.zip", min_y=6)
        terminal.open_row("05-bundle.zip")
        screen_wait(terminal, "packed.txt", root, UI.exe, UI.output)
        terminal.click_text("packed.txt", min_y=6)
        terminal.key("f4")
        screen_wait(terminal, "archive-page-one", root, UI.exe, UI.output)
        terminal.click_button("下一项")
        screen_wait(terminal, "archive-page-two", root, UI.exe, UI.output)
        terminal.click_button("上一项")
        screen_wait(terminal, "archive-page-one", root, UI.exe, UI.output)
        terminal.click_button("关闭")
        terminal.key("back")
        screen_wait(terminal, "05-bundle.zip", root, UI.exe, UI.output)
        assert_no_edit_copies(root)
        assert_staging_clean(root)
        if {path.name: digest(path) for path in work.iterdir() if path.is_file()} != initial_hashes:
            raise AssertionError("disk samples or archive changed during mouse viewing")
        evidence.append("mouse_archive_text_paging_and_cleanup")

        exit_cleanly(terminal)
        evidence.append("mouse_terminal_restored")
    finally:
        finish_terminal(terminal)
    return counts


def write_evidence(output, executable, evidence, failure):
    output.mkdir(mode=0o700, parents=True, exist_ok=True)
    payload = {
        "status": "failed" if failure else "passed",
        "executable_sha256": digest(executable),
        "checks": evidence,
        "failure": failure,
    }
    candidate = output / "viewer-pty.json"
    index = 2
    while candidate.exists():
        candidate = output / f"viewer-pty-{index}.json"
        index += 1
    with candidate.open("x", encoding="utf-8") as stream:
        json.dump(payload, stream, ensure_ascii=False, indent=2)
        stream.write("\n")
    return candidate


def main():
    if len(sys.argv) != 3:
        raise SystemExit("usage: verify_viewer_pty.py <exe> <output>")

    executable = Path(sys.argv[1]).resolve(strict=True)
    output = Path(sys.argv[2]).resolve()
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise SystemExit("executable is not runnable")

    UI.exe = executable
    UI.output = output
    evidence = []
    failure = None
    try:
        with tempfile.TemporaryDirectory(prefix="viewer-pty-") as temporary:
            parent = Path(temporary)
            keyboard_root = parent / "keys"
            keyboard_root.mkdir()
            keyboard_work = keyboard_root / "work"
            keyboard_hashes = make_fixture(keyboard_work)
            keyboard_counts = keyboard_route(
                keyboard_root, keyboard_work, keyboard_hashes, evidence
            )

            mouse_root = parent / "mouse"
            mouse_root.mkdir()
            mouse_work = mouse_root / "work"
            mouse_hashes = make_fixture(mouse_work)
            mouse_counts = mouse_route(
                mouse_root, mouse_work, mouse_hashes, evidence
            )
            if keyboard_counts["keys"] == 0 or keyboard_counts["mouse"] != 0:
                raise AssertionError("keyboard route did not stay keyboard-only")
            if mouse_counts["mouse"] == 0 or mouse_counts["keys"] == 0:
                raise AssertionError("mouse route did not exercise both input paths")
            evidence.append("real_pty_key_and_mouse_counts")
    except Exception as error:
        failure = clean(
            f"{type(error).__name__}: {error}",
            Path(temporary) if "temporary" in locals() else output,
            executable,
            output,
        )

    evidence_path = write_evidence(output, executable, evidence, failure)
    summary = {
        "status": "failed" if failure else "passed",
        "evidence": evidence_path.name,
        "checks": len(evidence),
    }
    print(json.dumps(summary, ensure_ascii=False))
    if failure:
        print(failure, file=sys.stderr)
        raise SystemExit(1)


if __name__ == "__main__":
    main()
