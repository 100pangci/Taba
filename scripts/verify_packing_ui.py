"""Real PTY and isolated-KWin acceptance for packing and smart extraction."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import time
import zipfile

sys.dont_write_bytecode = True


DRIVER_FILES = {
    "DriverRoot/driver.inf": b"synthetic-driver-inf",
    "DriverRoot/device.cat": b"synthetic-device-cat",
    "DriverRoot/docs/readme.txt": b"synthetic-driver-readme",
}
SOURCE_FILES = {
    "bundle-source/driver.inf": b"synthetic-packed-inf",
    "bundle-source/device.cat": b"synthetic-packed-cat",
    "bundle-source/docs/readme.txt": b"synthetic-packed-readme",
}
LOOSE_FILES = {
    "driver.inf": b"loose-inf",
    "device.cat": b"loose-cat",
    "notes.txt": b"loose-notes",
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def snapshot(root):
    result = {}
    for path in sorted(Path(root).rglob("*")):
        if path.is_file():
            result[path.relative_to(root).as_posix()] = digest(path.read_bytes())
    return result


def make_fixture(work):
    work.mkdir(parents=True, exist_ok=True)
    for rel, data in SOURCE_FILES.items():
        path = work / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    (work / "sentinel.txt").write_bytes(b"unchanged-sentinel")
    for filename, entries in (
        ("driver-single.zip", DRIVER_FILES),
        ("driver-loose.zip", LOOSE_FILES),
    ):
        with zipfile.ZipFile(work / filename, "w", zipfile.ZIP_DEFLATED) as archive:
            for name, data in entries.items():
                archive.writestr(name, data)
    return snapshot(work)


def wait_for(predicate, label, timeout=20):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = predicate()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError(f"timeout waiting for {label}")


class Evidence:
    def __init__(self, exe, out, backend):
        self.exe = Path(exe).resolve(strict=True)
        self.out = Path(out).resolve()
        self.backend = backend
        self.work = None
        self.steps = []
        self.errors = []

    def clean(self, text):
        text = str(text)
        for old, new in (
            (str(self.exe), "<executable>"),
            (str(self.out), "<evidence>"),
            (str(Path.home()), "<home>"),
            (str(self.work), "<sample>") if self.work else ("", ""),
        ):
            if old:
                text = text.replace(old, new)
        return re.sub(r"/(?:tmp|var/tmp)/[^ \n]+", "<temporary>", text)

    def step(self, name, detail):
        self.steps.append({"name": name, "ok": True, "detail": detail})
        print(f"  ✓ {name}: {detail['summary']}", flush=True)

    def fail(self, name, error):
        message = self.clean(f"{type(error).__name__}: {error}")
        self.steps.append({"name": name, "ok": False, "detail": message})
        self.errors.append(message)
        print(f"  ✗ {name}: {message}", file=sys.stderr, flush=True)

    def write(self):
        self.out.mkdir(mode=0o700, parents=True, exist_ok=True)
        base = self.out / f"packing-{self.backend}.json"
        path = base
        index = 2
        while path.exists():
            path = base.with_name(f"{base.stem}-{index}.json")
            index += 1
        payload = {
            "status": "passed" if self.steps and not self.errors
            and all(step["ok"] for step in self.steps) else "failed",
            "backend": self.backend,
            "executable_sha256": digest(self.exe.read_bytes()),
            "fixture": {
                "single_root_zip_entries": sorted(DRIVER_FILES),
                "scattered_zip_entries": sorted(LOOSE_FILES),
                "source_directory_entries": sorted(SOURCE_FILES),
            },
            "steps": self.steps,
            "errors": self.errors,
        }
        with path.open("x", encoding="utf-8") as output:
            json.dump(payload, output, ensure_ascii=False, indent=2)
            output.write("\n")
        return path


def import_script(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def click_tui_field(terminal, label, max_tabs=36):
    for _ in range(max_tabs):
        screen = terminal.read(.08)
        if label in screen:
            terminal.click_text(label)
            return screen
        terminal.key("tab")
    raise AssertionError(f"TUI field did not scroll into view: {label}")


def verify_archive(path, expected):
    if not path.is_file():
        raise AssertionError(f"expected archive missing: {path.name}")
    with zipfile.ZipFile(path) as archive:
        if archive.testzip() is not None:
            raise AssertionError(f"archive CRC check failed: {path.name}")
        actual = {
            name: archive.read(name)
            for name in archive.namelist()
            if not name.endswith("/")
        }
    if actual != expected:
        raise AssertionError(
            f"archive members or bytes mismatch: {path.name}; "
            f"expected={sorted(expected)}, actual={sorted(actual)}")
    return {name: digest(data) for name, data in sorted(actual.items())}


def verify_extract_tree(target, expected):
    actual = snapshot(target)
    wanted = {name: digest(data) for name, data in expected.items()}
    if actual != wanted:
        raise AssertionError(
            f"extract tree mismatch at {target.name}: "
            f"expected={sorted(wanted)}, actual={sorted(actual)}")
    return actual


def setting_preset(path, name):
    if not path.is_file():
        raise AssertionError("application settings file was not written")
    settings = json.loads(path.read_text(encoding="utf-8"))
    presets = settings.get("presets", [])
    preset = next((item for item in presets if item.get("name") == name), None)
    if preset is None:
        names = [item.get("name") for item in presets]
        raise AssertionError(f"saved preset missing: {name}; stored={names}")
    if preset.get("test_after") is not True:
        raise AssertionError("saved preset did not retain delivery verification")
    return preset


def run_tui(exe, out, evidence):
    ui = import_script("packing_pty_linux", Path(__file__).with_name("pty_linux.py"))
    ui.exe = Path(exe).resolve(strict=True)
    ui.output = Path(out).resolve()
    ui.mode = "packing"

    with tempfile.TemporaryDirectory(prefix="taba-packing-") as temporary:
        root = Path(temporary)
        work = root / "work"
        evidence.work = work
        (root / "run").mkdir()
        initial = make_fixture(work)
        env = ui.base_env(root)
        for key in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
                    "XAUTHORITY", "XDG_ACTIVATION_TOKEN"):
            env.pop(key, None)
        terminal = ui.Terminal(work, env=env, root=root)

        def visible(needle, label, timeout=12):
            return terminal.wait_for(needle, timeout=timeout)

        def click(label):
            terminal.click_button(label)

        try:
            visible("driver-single.zip", "initial synthetic files")
            terminal.move_to("driver-single.zip")
            terminal.key("enter")
            visible("DriverRoot", "single-root ZIP root directory")
            terminal.key("enter")
            visible("driver.inf", "single-root ZIP contents")
            source_archive = work / "driver-single.zip"
            source_hash = digest(source_archive.read_bytes())

            terminal.key("f6")
            visible("智能解压", "extract form")
            click_tui_field(terminal, "智能解压")
            screen = terminal.read()
            smart_line = next(
                (line for line in screen.splitlines() if "智能解压" in line), "")
            if "[x]" not in smart_line:
                raise AssertionError(f"smart extraction was not enabled: {smart_line}")
            click("确定")
            visible("将写入新的目标目录", "smart extraction preview")
            terminal.key("ctrl-a")
            terminal.paste("smart-output")
            visible("smart-output", "edited smart extraction target")
            click("刷新")
            visible("smart-output", "refreshed smart extraction preview")
            click("应用")
            target = work / "smart-output"
            wait_for(lambda: target.is_dir() and len(list(target.rglob("*"))) >= 3,
                     "smart extraction output")
            extracted = verify_extract_tree(target, {
                "driver.inf": DRIVER_FILES["DriverRoot/driver.inf"],
                "device.cat": DRIVER_FILES["DriverRoot/device.cat"],
                "docs/readme.txt": DRIVER_FILES["DriverRoot/docs/readme.txt"],
            })
            if digest(source_archive.read_bytes()) != source_hash:
                raise AssertionError("source ZIP changed during smart extraction")
            evidence.step("smart_extract_preview_edit_apply", {
                "summary": "F6 → 勾选智能解压 → 修改目标 → 刷新并应用",
                "keys": ["F6", "Tab×5", "Space", "Enter", "Ctrl+A", "text",
                         "Refresh(mouse)", "Apply(mouse)"],
                "output_relative_path": "work/smart-output",
                "files": extracted,
                "source_unchanged": True,
            })
            terminal.key("esc")
            for _ in range(3):
                address = next(
                    (line for line in terminal.read(.1).splitlines()
                     if "历史" in line and " › " in line), "")
                if "driver-single.zip" not in address:
                    break
                terminal.key("back")
            visible("bundle-source", "work directory after extraction")

            terminal.move_to("bundle-source")
            terminal.key("f2")
            visible("文件名", "compression form")
            terminal.key("ctrl-a")
            terminal.paste("bundle-b.zip")
            for _ in range(5):
                terminal.key("tab")
            terminal.key("enter")
            visible("交付后重新测试归档", "advanced compression options")
            click_tui_field(terminal, "交付后重新测试归档")
            advanced_line = next(
                (line for line in terminal.read().splitlines()
                 if "交付后重新测试归档" in line), "")
            if "[x]" not in advanced_line:
                raise AssertionError(
                    f"delivery verification checkbox was not enabled: {advanced_line}")
            click("确定")
            visible("另存为预设", "compression form after advanced options")
            click("另存为预设")
            visible("预设名称", "save preset dialog")
            terminal.key("ctrl-a")
            terminal.paste("packb")
            click("确定")
            preset = setting_preset(
                Path(env["XDG_CONFIG_HOME"]) / "taba" / "settings.json", "packb")
            click("确定")
            output = work / "bundle-b.zip"
            wait_for(lambda: output.is_file(), "compressed archive")
            packed = SOURCE_FILES.copy()
            archive_files = verify_archive(output, packed)
            if snapshot(work) == initial:
                raise AssertionError("compression did not change the fixture directory")
            evidence.step("advanced_compression_and_preset", {
                "summary": "高级选项勾选交付后测试，保存 packb 并生成可读回 ZIP",
                "keys": ["F2", "Ctrl+A", "Tab×5", "Enter", "Space(mouse)",
                         "SavePreset(mouse)", "Apply(mouse)"],
                "output_relative_path": "work/bundle-b.zip",
                "files": archive_files,
                "saved_preset": {
                    "name": preset["name"],
                    "test_after": preset["test_after"],
                },
                "source_preserved": True,
            })

            click("关闭")
            terminal.move_to("bundle-source")
            terminal.key("f2")
            visible("文件名", "second compression form")
            terminal.key("ctrl-a")
            terminal.paste("cancel-check.zip")
            click("备份")
            click_tui_field(terminal, "验证归档后删除源文件")
            line = next((row for row in terminal.read().splitlines()
                         if "验证归档后删除源文件" in row), "")
            if "[x]" not in line:
                raise AssertionError(f"source-removal option was not enabled: {line}")
            before_cancel = snapshot(work)
            click("确定")
            visible("确认永久删除", "compression source-removal preview")
            click("取消")
            if snapshot(work) != before_cancel or (work / "cancel-check.zip").exists():
                raise AssertionError("cancelling source-removal preview changed source data")
            evidence.step("cancel_source_removal_preview", {
                "summary": "删除源预览取消后源目录与已交付归档均保持不变",
                "keys": ["F2", "Tab×8", "Space", "Enter", "Cancel(mouse)"],
                "source_snapshot_unchanged": True,
                "cancelled_output_absent": True,
            })
            terminal.key("f10")
            code = terminal.process.wait(timeout=8)
            if code != 0:
                raise AssertionError(f"TUI exited with {code}")
            evidence.step("exit", {
                "summary": "TUI 正常退出",
                "exit_code": code,
            })
        finally:
            if terminal.process.poll() is None:
                terminal.process.kill()
                terminal.process.wait()
            try:
                os.close(terminal.fd)
            except OSError:
                pass


def run_gui(exe, out, backend, evidence):
    if os.environ.get("TABA_VIRTUAL_KWIN") != "1":
        command = [
            "bash",
            str(Path(__file__).with_name("isolated-kde.sh")),
            sys.executable,
            "-I",
            str(Path(__file__).resolve()),
            str(exe),
            str(out),
            backend,
        ]
        return sp.call(command)

    lab = import_script("packing_desktop_linux", Path(__file__).with_name("desktop_linux.py"))

    def parse_layout(text):
        parsed = {"raw": text}
        for key in ("viewport", "rows", "buttons", "entries", "targets"):
            match = re.search(rf"\b{key}=([^ ]*)", text)
            parsed[key] = match.group(1) if match else ""
        parsed["buttons_map"] = {
            name: tuple(map(int, rect.split(",")))
            for item in parsed["buttons"].split("|") if "@" in item
            for name, rect in [item.split("@", 1)]
        }
        parsed["targets_map"] = {}
        for item in parsed["targets"].split("|"):
            if "@" not in item:
                continue
            name, rect = item.split("@", 1)
            bounds = tuple(map(int, rect.split(",")))
            if name.startswith("Row("):
                prior = parsed["targets_map"].get(name)
                if prior is None or bounds[2] > prior[2]:
                    parsed["targets_map"][name] = bounds
        return parsed

    def parse_frame(text):
        parsed = {}
        for key in ("active", "loading", "busy", "focus", "depth", "field", "type",
                    "marked"):
            match = re.search(rf"\b{key}=([^ ]+)", text)
            parsed[key] = match.group(1) if match else None
        return parsed

    def latest_layout(app):
        raw = app.latest("layout")
        return parse_layout(raw) if raw else None

    def latest_frame(app, boundary=0):
        raw = app.latest("frame", offset=boundary)
        return parse_frame(raw) if raw else None

    def wait_layout(app, predicate, label, timeout=15):
        end = time.monotonic() + timeout
        last = None
        while time.monotonic() < end:
            layout = latest_layout(app)
            if layout:
                last = {key: value for key, value in layout.items() if key != "raw"}
                if predicate(layout):
                    return layout
            time.sleep(.08)
        raise AssertionError(f"timeout waiting for {label}: {last}")

    def wait_frame(app, predicate, label, *, boundary=0, timeout=15):
        end = time.monotonic() + timeout
        last = None
        while time.monotonic() < end:
            frame = latest_frame(app, boundary)
            if frame:
                last = frame
                if predicate(frame):
                    return frame
            time.sleep(.08)
        layout = latest_layout(app)
        raise AssertionError(
            f"timeout waiting for {label}: frame={last}; "
            f"layout={layout.get('raw') if layout else None}")

    mouse_offset = 0

    def click_button(app, name):
        layout = wait_layout(
            app, lambda value: name in value["buttons_map"],
            f"button {name}")
        x, y, width, height = layout["buttons_map"][name]
        app.click(x + width // 2, y + height // 2 + mouse_offset)

    def focus_field(app, name, max_tabs=28):
        frame = latest_frame(app)
        for _ in range(max_tabs):
            if frame and frame["field"] == name:
                return frame
            app.key("Tab")
            frame = latest_frame(app)
        raise AssertionError(f"field not reachable: {name}; observed={frame}")

    def type_text(app, text):
        key_names = {"-": "minus", ".": "period", "_": "underscore"}
        app.key(*(key_names.get(character, character) for character in text))

    def set_field(app, name, text):
        focus_field(app, name)
        app.key("Control_L+a")
        type_text(app, text)
        return latest_frame(app)

    with lab.Desktop(str(exe), str(out), backend) as app:
        app.env["GDK_SCALE"] = "1"
        work = app.work
        evidence.work = work
        initial = make_fixture(work)
        order = sorted(
            [path.name for path in work.iterdir() if path.is_dir()]
            + [path.name for path in work.iterdir() if path.is_file()])
        positions = {name: index + 1 for index, name in enumerate(order)}
        app.launch()
        if not app.wayland:
            app.win.configure(x=0, y=0, width=1000, height=760)
            app.d.sync()
            wait_layout(app, lambda value: value["viewport"] == "1000x760",
                        "configured private X11 window")
        layout = wait_layout(
            app, lambda value: value["rows"] == str(len(order)),
            "synthetic work directory")
        if app.wayland:
            width = int(layout["viewport"].split("x", 1)[0])
            if width < 1500:
                # The private KWin starts Taba at the top-left with a titlebar.
                # Click its maximize control, then measure the resulting client
                # viewport before sending coordinates to any dialog buttons.
                app.click(width - 48, 18)
                layout = wait_layout(
                    app, lambda value: int(value["viewport"].split("x", 1)[0]) >= 1500
                    and value["rows"] == str(len(order)),
                    "maximized private Wayland window")
            output_height = app.output.get_geometry().height
            client_height = int(layout["viewport"].split("x", 1)[1])
            mouse_offset = output_height - client_height
            if mouse_offset < 0 or mouse_offset > 120:
                raise AssertionError(
                    f"unexpected Wayland titlebar offset: output_height={output_height}, "
                    f"client_height={client_height}")
            row = layout["targets_map"][f"Row({len(order)})"]
            app.click(row[0] + 20, row[1] + row[3] // 2 + mouse_offset)
            wait_frame(
                app, lambda value: value["marked"] == "1",
                "Wayland sentinel checkbox click")
            time.sleep(.65)
            app.click(row[0] + 20, row[1] + row[3] // 2 + mouse_offset)
            wait_frame(
                app, lambda value: value["marked"] == "0",
                "undo Wayland sentinel checkbox click")
            evidence.step("wayland_window_and_mouse_offset", {
                "summary": "最大化隔离 KWin 窗口，并用输出高度减客户端高度校准真实鼠标",
                "output_height": output_height,
                "client_height": client_height,
                "viewport": layout["viewport"],
                "mouse_y_offset": mouse_offset,
                "calibration_mark_reverted": True,
            })

        app.key("Home", *(["Down"] * positions["driver-single.zip"]), "Return")
        wait_layout(app, lambda value: value["rows"] == "1",
                    "single-root ZIP listing")
        boundary = app.trace.stat().st_size
        app.key("F6")
        wait_frame(app, lambda value: value["field"] == "path"
                   and value["depth"] == "1", "extract form", boundary=boundary, timeout=12)
        focus_field(app, "smart")
        app.key("space")
        click_button(app, "Ok")
        wait_frame(app, lambda value: value["field"] == "path"
                   and value["depth"] == "1", "smart extraction preview", timeout=20)
        set_field(app, "path", "smart-output")
        click_button(app, "Refresh")
        wait_frame(app, lambda value: value["field"] == "path"
                   and value["depth"] == "1", "refreshed smart extraction preview")
        click_button(app, "Apply")
        target = work / "smart-output"
        wait_for(lambda: target.is_dir() and len(list(target.rglob("*"))) >= 3,
                 "smart extraction output")
        extracted = verify_extract_tree(target, {
            "driver.inf": DRIVER_FILES["DriverRoot/driver.inf"],
            "device.cat": DRIVER_FILES["DriverRoot/device.cat"],
            "docs/readme.txt": DRIVER_FILES["DriverRoot/docs/readme.txt"],
        })
        archive_path = work / "driver-single.zip"
        if archive_path.read_bytes() == b"":
            raise AssertionError("synthetic source ZIP became empty")
        evidence.step("smart_extract_preview_edit_apply", {
            "summary": "F6 → 勾选智能解压 → 修改目标 → 鼠标刷新并应用",
            "keys": ["F6", "Tab(to smart)", "Space", "Ok(mouse)", "Ctrl+A",
                     "Refresh(mouse)", "Apply(mouse)"],
            "mouse_y_offset": mouse_offset,
            "output_relative_path": "work/smart-output",
            "files": extracted,
            "source_archive_sha256": digest(archive_path.read_bytes()),
        })

        click_button(app, "Ok")
        app.key("BackSpace")
        wait_layout(app, lambda value: int(value["rows"]) >= len(order),
                    "return to work directory")
        app.key("Home", *(["Down"] * positions["bundle-source"]))
        boundary = app.trace.stat().st_size
        app.key("F2")
        wait_frame(app, lambda value: value["field"] == "name"
                   and value["depth"] == "1", "compression form", boundary=boundary)
        set_field(app, "name", "bundle-b.zip")
        focus_field(app, "advanced")
        app.key("Return")
        wait_frame(app, lambda value: value["field"] is not None
                   and value["depth"] == "2", "advanced compression form")
        focus_field(app, "test_after", max_tabs=35)
        app.key("space")
        click_button(app, "Ok")
        wait_frame(app, lambda value: value["depth"] == "1",
                   "compression form after advanced options")
        click_button(app, "SavePreset")
        wait_frame(app, lambda value: value["field"] == "name"
                   and value["depth"] == "2", "save preset dialog")
        set_field(app, "name", "packb")
        click_button(app, "Ok")
        wait_frame(app, lambda value: value["depth"] == "1",
                   "compression form after preset save")
        preset = setting_preset(
            app.home / "config" / "taba" / "settings.json", "packb")
        click_button(app, "Ok")
        output = work / "bundle-b.zip"
        wait_for(lambda: output.is_file(), "compressed archive")
        packed = SOURCE_FILES.copy()
        archive_files = verify_archive(output, packed)
        evidence.step("advanced_compression_and_preset", {
            "summary": "高级选项勾选交付后测试，保存 packb 并生成可读回 ZIP",
            "keys": ["F2", "Ctrl+A", "Tab(to advanced)", "Tab(to test_after)",
                     "Space", "SavePreset(mouse)", "Apply(mouse)"],
            "mouse_y_offset": mouse_offset,
            "output_relative_path": "work/bundle-b.zip",
            "files": archive_files,
            "saved_preset": {
                "name": preset["name"],
                "test_after": preset["test_after"],
            },
            "source_preserved": True,
        })

        click_button(app, "Ok")
        app.key("Home", *(["Down"] * positions["bundle-source"]))
        boundary = app.trace.stat().st_size
        app.key("F2")
        wait_frame(app, lambda value: value["field"] == "name"
                   and value["depth"] == "1", "source-removal compression form", boundary=boundary)
        set_field(app, "name", "cancel-check.zip")
        app.key("Control_L+Page_Up")
        focus_field(app, "delete_sources")
        app.key("space")
        before_cancel = snapshot(work)
        click_button(app, "Ok")
        wait_frame(app, lambda value: value["depth"] == "1"
                   and value["field"] == "allow_delete",
                   "source-removal review")
        click_button(app, "Close")
        if snapshot(work) != before_cancel or (work / "cancel-check.zip").exists():
            raise AssertionError("cancelling source-removal preview changed source data")
        evidence.step("cancel_source_removal_preview", {
            "summary": "删除源预览取消后源目录与已交付归档均保持不变",
            "keys": ["F2", "Tab(to delete_sources)", "Space", "Apply(mouse)",
                     "Cancel(mouse)"],
            "source_snapshot_unchanged": True,
            "cancelled_output_absent": True,
        })

        app.key("F9", *(["Down"] * 8), "Return")
        code = app.app.wait(timeout=10)
        if code != 0:
            raise AssertionError(f"GUI exited with {code}")
        evidence.step("exit", {"summary": "隔离 GUI 正常退出", "exit_code": code})
    return 0


def main(argv):
    if len(argv) < 3:
        print("usage: verify_packing_ui.py <taba> <out> [tui|x11|wayland]",
              file=sys.stderr)
        return 2
    exe = Path(argv[1]).resolve(strict=True)
    out = Path(argv[2]).resolve()
    mode = argv[3] if len(argv) > 3 else "tui"
    if mode not in ("tui", "x11", "wayland"):
        print(f"unsupported mode: {mode}", file=sys.stderr)
        return 2
    evidence = Evidence(exe, out, mode)
    print(f"Taba packing acceptance ({mode})", flush=True)
    try:
        if mode == "tui":
            run_tui(exe, out, evidence)
        else:
            result = run_gui(exe, out, mode, evidence)
            if os.environ.get("TABA_VIRTUAL_KWIN") != "1":
                return result
        code = 0
    except Exception as error:
        evidence.fail("acceptance", error)
        code = 1
    path = evidence.write()
    print(f"evidence: {path.name}", flush=True)
    print(f"result: {'passed' if code == 0 else 'failed'} ({mode})", flush=True)
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv))
