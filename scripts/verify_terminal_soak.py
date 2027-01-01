"""使用私有 Linux PTY 对合成 ZIP 运行终端稳定性测试。

调用方式为 python -I scripts/verify_terminal_soak.py exe output seconds。
通过 --self-test 运行脚本自身的回归，不启动 Taba。
output 必须为空，写入 samples.jsonl、actions.jsonl、summary.json 与屏幕证据。
每秒采集 RSS、CPU 时间及区间占用、文件描述符、线程和临时空间。
操作延时包含 pty_linux.py 的输入及读屏等待，不代表单帧渲染耗时。
仅检查本次私有目录与子会话，不读取桌面或用户配置，不使用加密样本。
正常退出后要求 termios 恢复、无子进程、无临时文件或编辑副本残留。
配置及导航状态作为预期持久数据单独报告，不视为临时泄漏。
"""

import argparse
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import re
import signal
import subprocess
import stat
import sys
import tempfile
import termios
import time
import zipfile


def positive_seconds(value):
    try:
        seconds = float(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError("seconds 必须为有限正数") from error
    if not math.isfinite(seconds) or seconds <= 0:
        raise argparse.ArgumentTypeError("seconds 必须为有限正数")
    return seconds


def private_environment(root):
    environment = {
        "TERM": "xterm-256color", "COLORTERM": "truecolor",
        "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "PATH": os.defpath,
        "EDITOR": "__taba_soak_no_external_editor__",
        "VISUAL": "__taba_soak_no_external_editor__",
    }
    for name, directory in (
        ("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"), ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"), ("XDG_RUNTIME_DIR", "runtime"),
        ("TMPDIR", "tmp"), ("XDG_CONFIG_DIRS", "config-dirs"),
        ("XDG_DATA_DIRS", "data-dirs"),
    ):
        path = root / directory
        path.mkdir(mode=0o700)
        environment[name] = str(path)
    environment["TMP"] = environment["TEMP"] = environment["TMPDIR"]
    return environment


def walk_private(root):
    pending = [root]
    while pending:
        parent = pending.pop()
        try:
            with os.scandir(parent) as entries:
                for entry in entries:
                    try:
                        metadata = entry.stat(follow_symlinks=False)
                    except FileNotFoundError:
                        continue
                    path = Path(entry.path)
                    yield path, metadata
                    if stat.S_ISDIR(metadata.st_mode):
                        pending.append(path)
        except FileNotFoundError:
            continue


def disk_usage(root):
    result = dict(logical_bytes=0, allocated_bytes=0, files=0, directories=0, symlinks=0)
    for _, metadata in walk_private(root):
        result["allocated_bytes"] += metadata.st_blocks * 512
        if stat.S_ISREG(metadata.st_mode):
            result["files"] += 1
            result["logical_bytes"] += metadata.st_size
        elif stat.S_ISDIR(metadata.st_mode):
            result["directories"] += 1
        elif stat.S_ISLNK(metadata.st_mode):
            result["symlinks"] += 1
    return result


def scratch_residue(root):
    residue = []
    staging = root / "tmp" / f"taba-layers-{os.geteuid()}"
    for base in (root / "tmp", root / "runtime", root / "state/taba/edits"):
        for path, metadata in walk_private(base):
            if path == staging and stat.S_ISDIR(metadata.st_mode):
                if stat.S_IMODE(metadata.st_mode) != 0o700:
                    residue.append(str(path.relative_to(root)) + " [权限异常]")
                continue
            suffix = "/" if stat.S_ISDIR(metadata.st_mode) else ""
            residue.append(str(path.relative_to(root)) + suffix)
    return sorted(residue)


def parse_proc_stat(text, ticks):
    prefix, fields = text.rsplit(") ", 1)
    fields = fields.split()
    return {
        "pid": int(prefix.split(" (", 1)[0]), "parent": int(fields[1]),
        "group": int(fields[2]), "session": int(fields[3]),
        "start_ticks": int(fields[19]),
        "cpu_seconds": (int(fields[11]) + int(fields[12])) / ticks,
    }


def process_stat(pid):
    return parse_proc_stat(
        (Path("/proc") / str(pid) / "stat").read_text(), os.sysconf("SC_CLK_TCK")
    )


class Latencies:
    def __init__(self):
        self.values = {}

    def add(self, name, seconds):
        value = self.values.setdefault(name, dict(count=0, total=0, minimum=seconds, maximum=seconds))
        value["count"] += 1
        value["total"] += seconds
        value["minimum"] = min(value["minimum"], seconds)
        value["maximum"] = max(value["maximum"], seconds)

    def summary(self):
        return {
            name: dict(
                count=value["count"], min_ms=round(value["minimum"] * 1000, 3),
                mean_ms=round(value["total"] * 1000 / value["count"], 3),
                max_ms=round(value["maximum"] * 1000, 3),
            )
            for name, value in self.values.items()
        }


def write_json(stream, value):
    stream.write(json.dumps(value, ensure_ascii=False) + "\n")
    stream.flush()


class Monitor:
    def __init__(self, terminal, root, stream, started):
        self.terminal, self.root, self.stream, self.started = terminal, root, stream, started
        self.known = {}
        self.first = self.last = None
        self.peaks = {}
        self.samples = 0
        self.next_sample = started
        self.cycle = 0
        self.phase = "startup"

    def remember_children(self):
        pending = [self.terminal.process.pid]
        seen = set(pending)
        while pending:
            parent = pending.pop()
            for task in (Path("/proc") / str(parent) / "task").glob("*/children"):
                try:
                    children = task.read_text().split()
                except (FileNotFoundError, ProcessLookupError):
                    continue
                for child in map(int, children):
                    if child in seen:
                        continue
                    try:
                        identity = process_stat(child)
                    except (FileNotFoundError, ProcessLookupError):
                        continue
                    seen.add(child)
                    self.known[child] = identity["start_ticks"]
                    pending.append(child)
        return len(seen) - 1

    def sample(self, force=False):
        now = time.monotonic()
        if not force and now < self.next_sample:
            return
        if self.terminal.process.poll() is not None:
            raise RuntimeError(f"TUI 提前退出，状态码 {self.terminal.process.returncode}")
        proc = Path("/proc") / str(self.terminal.process.pid)
        identity = process_stat(self.terminal.process.pid)
        status = dict(line.split(":", 1) for line in (proc / "status").read_text().splitlines())
        values = {
            "elapsed_seconds": round(now - self.started, 6),
            "cpu_seconds": identity["cpu_seconds"],
            "rss_kib": int(status["VmRSS"].split()[0]),
            "rss_high_water_kib": int(status["VmHWM"].split()[0]),
            "threads": int(status["Threads"]), "fd": len(list((proc / "fd").iterdir())),
            "children": self.remember_children(),
        }
        for name in ("tmp", "runtime", "cache", "state", "config", "work"):
            for field, value in disk_usage(self.root / name).items():
                values[f"{name}_{field}"] = value
        previous = self.last
        values["cpu_percent"] = (
            round(100 * (values["cpu_seconds"] - previous["cpu_seconds"])
                  / (values["elapsed_seconds"] - previous["elapsed_seconds"]), 3)
            if previous and values["elapsed_seconds"] > previous["elapsed_seconds"] else None
        )
        self.first = self.first or values
        self.last = values
        for name, value in values.items():
            if value is not None:
                self.peaks[name] = max(self.peaks.get(name, value), value)
        self.samples += 1
        self.next_sample = now + 1
        write_json(self.stream, dict(cycle=self.cycle, phase=self.phase, **values))

    def residual_processes(self):
        residue = []
        for directory in Path("/proc").iterdir():
            if not directory.name.isdecimal():
                continue
            try:
                identity = process_stat(int(directory.name))
            except (FileNotFoundError, ProcessLookupError, PermissionError):
                continue
            if (identity["session"] == self.terminal.process.pid
                    or self.known.get(identity["pid"]) == identity["start_ticks"]):
                residue.append(identity)
        return residue

    def summary(self):
        return dict(
            samples=self.samples, first=self.first, last=self.last, peaks=self.peaks,
            delta={name: value - self.first[name] for name, value in self.last.items()
                   if value is not None and self.first[name] is not None}
            if self.last else {},
            cpu_scope="TUI 进程，100% 表示占用一个逻辑 CPU，子进程单独计数",
        )


class WindowFinished(Exception):
    pass


class Probe:
    def __init__(self, terminal, root, output, seconds, monitor, actions):
        self.terminal, self.root, self.output = terminal, root, output
        self.monitor, self.actions = monitor, actions
        self.started = monitor.started
        self.deadline = self.started + seconds
        self.latencies = Latencies()

    def step(self, name, action, ready, timeout=5):
        if time.monotonic() >= self.deadline:
            raise WindowFinished
        self.monitor.phase = name
        started = time.monotonic()
        status = "failed"
        try:
            action()
            while True:
                self.monitor.sample()
                if ready():
                    status = "passed"
                    self.latencies.add(name, time.monotonic() - started)
                    return
                now = time.monotonic()
                if now >= self.deadline:
                    status = "interrupted_at_duration"
                    raise WindowFinished
                if now - started >= timeout:
                    raise RuntimeError(f"操作 {name} 等待屏幕响应超时")
                self.terminal.read(min(0.05, self.deadline - now))
        finally:
            write_json(self.actions, dict(
                cycle=self.monitor.cycle, action=name, status=status,
                elapsed_seconds=round(started - self.started, 6),
                duration_ms=round((time.monotonic() - started) * 1000, 3),
            ))

    def idle(self, seconds):
        self.monitor.phase = "idle"
        started = time.monotonic()
        before = process_stat(self.terminal.process.pid)["cpu_seconds"]
        until = min(self.deadline, started + seconds)
        counts = dict(self.terminal.counts)
        while time.monotonic() < until:
            self.terminal.read(min(0.1, until - time.monotonic()))
            self.monitor.sample()
        elapsed = time.monotonic() - started
        after = process_stat(self.terminal.process.pid)["cpu_seconds"]
        if self.terminal.counts != counts:
            raise RuntimeError("空闲期间出现了测试按键")
        write_json(self.actions, dict(
            cycle=self.monitor.cycle, action="idle", status="passed",
            elapsed_seconds=round(started - self.started, 6),
            duration_ms=round(elapsed * 1000, 3), cpu_seconds=round(after - before, 6),
            cpu_percent=round(100 * (after - before) / elapsed, 3) if elapsed else 0,
        ))

    def capture(self, name):
        text = self.terminal.text_screen().replace(str(self.root), "<sample>")
        (self.output / f"{name}.txt").write_text(text + "\n", encoding="utf-8")


def force_cleanup(terminal, monitor):
    forced = False
    for number in (signal.SIGTERM, signal.SIGKILL):
        alive = terminal.process.poll() is None
        residue = monitor.residual_processes() if monitor else []
        if not alive and not residue:
            break
        forced = True
        if alive or any(item["group"] == terminal.process.pid for item in residue):
            try:
                os.killpg(terminal.process.pid, number)
            except ProcessLookupError:
                pass
        for identity in residue:
            if identity["group"] == terminal.process.pid:
                continue
            try:
                if process_stat(identity["pid"])["start_ticks"] == identity["start_ticks"]:
                    os.kill(identity["pid"], number)
            except ProcessLookupError:
                pass
        if alive:
            try:
                terminal.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                pass
        else:
            time.sleep(0.05)
    if terminal.process.poll() is None:
        terminal.process.wait(timeout=2)
    os.close(terminal.fd)
    return forced


def verify(executable, output, seconds):
    spec = importlib.util.spec_from_file_location(
        "terminal_soak_pty_linux", Path(__file__).with_name("pty_linux.py")
    )
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    driver.exe = executable

    class Recorder(driver.Terminal):
        def __init__(self, *arguments, **keywords):
            self.output_bytes = 0
            self.tail = b""
            self.modes = {25: True, 1049: False, 1000: False, 1002: False,
                          1003: False, 1004: False, 1006: False, 2004: False}
            self.entered_alternate_screen = False
            super().__init__(*arguments, **keywords)

        def record_output(self, payload):
            self.output_bytes += len(payload)
            buffered = self.tail + payload
            for match in re.finditer(rb"\x1b\[\?([0-9;]+)([hl])", buffered):
                for mode in map(int, match[1].split(b";")):
                    self.modes[mode] = match[2] == b"h"
                    if mode == 1049 and match[2] == b"h":
                        self.entered_alternate_screen = True
            self.tail = buffered[-128:]

    summary = dict(
        schema=1, status="failed", requested_seconds=seconds,
        executable_sha256=hashlib.sha256(executable.read_bytes()).hexdigest(),
        cycles=0, checks={},
        limitations=["操作延时包含 PTY 驱动等待", "短测不能代替长时间稳定性验收",
                     "资源只按实际采样报告，未设置未经约定的增长阈值"],
    )
    terminal = monitor = probe = None
    root = None
    started = time.monotonic()
    with (output / "samples.jsonl").open("x", encoding="utf-8") as samples, (
        output / "actions.jsonl"
    ).open("x", encoding="utf-8") as actions:
        with tempfile.TemporaryDirectory(prefix="taba-terminal-soak-") as private:
            root = Path(private)
            environment = private_environment(root)
            work = root / "work"
            work.mkdir(mode=0o700)
            configuration = root / "config/taba/settings.json"
            configuration.parent.mkdir(mode=0o700)
            configuration.write_text(json.dumps(dict(
                language="zh-CN", theme="light", terminal_theme="light",
            )), encoding="utf-8")
            archive = work / "01-soak.zip"
            marker = "TABA-SOAK-VIEW-0000"
            with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as fixture:
                fixture.writestr("00-view.txt", "\n".join(
                    f"TABA-SOAK-VIEW-{index:04d} synthetic text" for index in range(512)
                ) + "\n")
                for index in range(127):
                    fixture.writestr(f"document-{index:04d}.txt", f"synthetic {index}\n")
                fixture.writestr("资料/合成.txt", "纯合成数据\n")
            initial_hash = hashlib.sha256(archive.read_bytes()).hexdigest()
            try:
                terminal = Recorder.__new__(Recorder)
                terminal.__init__(work, width=100, height=32, env=environment, root=root)
                started = time.monotonic()
                monitor = Monitor(terminal, root, samples, started)
                probe = Probe(terminal, root, output, seconds, monitor, actions)
                monitor.sample(force=True)
                probe.step("startup", lambda: None, lambda: archive.name in terminal.text_screen())
                probe.capture("startup")
                probe.step("select_archive", lambda: terminal.move_to(archive.name), lambda: True)
                languages = ["system", "zh-CN", "en", "zh-TW", "ja"]
                themes = ["system", "light", "dark"]
                language, theme = "zh-CN", "light"
                sizes = [(80, 24), (57, 15), (65, 19), (120, 40)]

                def contains(needle):
                    return needle in terminal.text_screen()

                def preference(name, expected):
                    try:
                        return json.loads(configuration.read_text())[name] == expected
                    except (FileNotFoundError, json.JSONDecodeError, KeyError):
                        return False

                def style_signature():
                    return tuple(
                        (cell.fg, cell.bg, cell.bold, cell.reverse)
                        for row in range(min(5, terminal.screen.lines))
                        for cell in (terminal.screen.buffer[row][column]
                                     for column in range(terminal.screen.columns))
                    )

                try:
                    while time.monotonic() < probe.deadline:
                        monitor.cycle = summary["cycles"] + 1
                        cycle_started = time.monotonic()
                        probe.step("archive_open", lambda: terminal.key("enter"),
                                   lambda: contains("00-view.txt"))
                        probe.step("viewer_open", lambda: (terminal.move_to("00-view.txt"), terminal.key("f4")),
                                   lambda: contains(marker))
                        previous_style = style_signature()
                        theme = themes[(themes.index(theme) + 1) % len(themes)]
                        probe.step("theme_switch", lambda: terminal.key("f11"),
                                   lambda: preference("terminal_theme", theme)
                                   and style_signature() != previous_style and contains(marker))
                        # C.UTF-8 falls back to Chinese. System → zh-CN changes
                        # the saved preference while retaining the rendered title.
                        titles = {"system": "纯文本", "zh-CN": "纯文本", "en": "Text",
                                  "zh-TW": "純文字", "ja": "プレーンテキスト"}
                        language = languages[(languages.index(language) + 1) % len(languages)]
                        probe.step("language_switch", lambda: terminal.key("f12"),
                                   lambda: preference("language", language)
                                   and contains(titles[language] + " · 00-view.txt") and contains(marker))
                        width, height = sizes[(monitor.cycle - 1) % len(sizes)]
                        previous_bytes = terminal.output_bytes
                        probe.step("resize", lambda: terminal.resize(width, height),
                                   lambda: terminal.output_bytes > previous_bytes and contains(marker))
                        if monitor.cycle <= len(sizes):
                            probe.capture(f"viewer-{width}x{height}")
                        previous_bytes = terminal.output_bytes
                        probe.step("resize_restore", lambda: terminal.resize(100, 32),
                                   lambda: terminal.output_bytes > previous_bytes and contains(marker))
                        probe.step("viewer_close", lambda: terminal.key("esc"),
                                   lambda: contains("00-view.txt") and not contains(marker))
                        probe.step("archive_return", lambda: terminal.key("back"),
                                   lambda: contains(archive.name) and not contains("00-view.txt"))
                        summary["cycles"] += 1
                        probe.latencies.add("cycle", time.monotonic() - cycle_started)
                        probe.idle(4 if monitor.cycle % 3 == 0 else 1)
                except WindowFinished:
                    summary["partial_cycle_at_deadline"] = monitor.cycle > summary["cycles"]
                monitor.sample(force=True)
                summary["observed_seconds"] = round(time.monotonic() - started, 6)
                probe.capture("last")
                terminal.key("esc", "esc", "f10")
                terminal.read(0.2)
                summary["exit_code"] = terminal.process.wait(timeout=8)
                terminal.read(0.05)
                summary["checks"]["normal_exit"] = summary["exit_code"] == 0
                summary["checks"]["termios_restored"] = (
                    termios.tcgetattr(terminal.fd) == terminal.initial_termios
                )
                summary["terminal_modes"] = terminal.modes
                summary["checks"]["terminal_modes_restored"] = (
                    terminal.entered_alternate_screen and terminal.modes[25]
                    and not any(enabled for mode, enabled in terminal.modes.items() if mode != 25)
                )
                summary["residual_processes"] = monitor.residual_processes()
                summary["checks"]["no_process_residue"] = not summary["residual_processes"]
                summary["scratch_residue"] = scratch_residue(root)
                summary["checks"]["no_scratch_residue"] = not summary["scratch_residue"]
                summary["checks"]["work_unchanged"] = (
                    list(work.iterdir()) == [archive]
                    and hashlib.sha256(archive.read_bytes()).hexdigest() == initial_hash
                )
                summary["checks"]["cycles_completed"] = summary["cycles"] > 0
            except (Exception, KeyboardInterrupt) as error:
                summary["error"] = f"{type(error).__name__} {error}".replace(str(root), "<sample>")
                if probe:
                    probe.capture("failure")
            finally:
                if monitor:
                    summary["resources"] = monitor.summary()
                if probe:
                    summary["latency"] = probe.latencies.summary()
                if terminal and hasattr(terminal, "process"):
                    summary["counts"] = terminal.counts
                    summary["output_bytes"] = terminal.output_bytes
                    summary["forced_cleanup"] = force_cleanup(terminal, monitor)
                summary["persistent_usage"] = {
                    name: disk_usage(root / name) for name in ("config", "state", "cache", "data")
                }
        summary["checks"]["private_root_removed"] = not root.exists()
    summary["total_seconds"] = round(time.monotonic() - started, 6)
    if (not summary.get("error") and not summary.get("forced_cleanup")
            and summary["checks"] and all(summary["checks"].values())):
        summary["status"] = "passed"
    (output / "summary.json").write_text(
        json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    print(json.dumps(summary, ensure_ascii=False), flush=True)
    return 0 if summary["status"] == "passed" else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("seconds", type=positive_seconds)
    arguments = parser.parse_args()
    if sys.platform != "linux":
        parser.error("此测试需要 Linux /proc 和 PTY")
    executable = arguments.exe.resolve(strict=True)
    if not executable.is_file() or not os.access(executable, os.X_OK):
        parser.error("exe 必须为可执行文件")
    output = arguments.output.resolve()
    output.mkdir(mode=0o700, parents=True, exist_ok=True)
    if any(output.iterdir()):
        parser.error("output 必须为空，已有证据不会覆盖")

    def interrupted(number, _frame):
        raise InterruptedError(f"收到信号 {number}")

    previous = {number: signal.signal(number, interrupted) for number in (signal.SIGTERM, signal.SIGINT)}
    try:
        return verify(executable, output, arguments.seconds)
    except ModuleNotFoundError as error:
        parser.exit(2, f"缺少现有依赖 {error.name}，未安装任何工具或包\n")
    finally:
        for number, handler in previous.items():
            signal.signal(number, handler)


def self_test():
    import unittest

    class Regression(unittest.TestCase):
        def test_environment_is_private(self):
            with tempfile.TemporaryDirectory(prefix="taba-soak-regression-") as private:
                root = Path(private)
                environment = private_environment(root)
                for name in (
                    "HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                    "XDG_CACHE_HOME", "XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP",
                    "XDG_CONFIG_DIRS", "XDG_DATA_DIRS",
                ):
                    directory = Path(environment[name])
                    self.assertTrue(directory.is_relative_to(root))
                    self.assertTrue(directory.is_dir())
                    self.assertEqual(stat.S_IMODE(directory.stat().st_mode), 0o700)
                for name in (
                    "DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
                    "SSH_AUTH_SOCK", "TABA_PORTABLE", "TABA_RAR", "RAR",
                ):
                    self.assertNotIn(name, environment)

        def test_proc_stat_handles_spaces_and_parentheses(self):
            fields = ["0"] * 22
            fields[0:4] = ["S", "7", "42", "42"]
            fields[11:13] = ["100", "50"]
            fields[19] = "987"
            result = parse_proc_stat("42 (name ) with spaces) " + " ".join(fields), 100)
            self.assertEqual(result["pid"], 42)
            self.assertEqual(result["parent"], 7)
            self.assertEqual(result["group"], 42)
            self.assertEqual(result["session"], 42)
            self.assertEqual(result["start_ticks"], 987)
            self.assertEqual(result["cpu_seconds"], 1.5)

        def test_disk_usage_does_not_follow_symlinks(self):
            with tempfile.TemporaryDirectory(prefix="taba-soak-regression-") as private:
                root = Path(private)
                (root / "inside").mkdir()
                (root / "inside/file").write_bytes(b"synthetic")
                (root / "loop").symlink_to(root, target_is_directory=True)
                result = disk_usage(root)
                self.assertEqual(result["files"], 1)
                self.assertEqual(result["directories"], 1)
                self.assertEqual(result["symlinks"], 1)
                self.assertEqual(result["logical_bytes"], 9)
                self.assertGreaterEqual(result["allocated_bytes"], 0)

        def test_missing_directory_uses_no_space(self):
            with tempfile.TemporaryDirectory(prefix="taba-soak-regression-") as private:
                self.assertEqual(disk_usage(Path(private) / "missing")["files"], 0)

        def test_latency_aggregation(self):
            timings = Latencies()
            timings.add("open", 0.1)
            timings.add("open", 0.3)
            result = timings.summary()["open"]
            self.assertEqual(result["count"], 2)
            self.assertAlmostEqual(result["min_ms"], 100)
            self.assertAlmostEqual(result["mean_ms"], 200)
            self.assertAlmostEqual(result["max_ms"], 300)

        def test_duration_rejects_nonpositive_and_nonfinite_values(self):
            self.assertEqual(positive_seconds("60"), 60)
            for value in ("0", "-1", "nan", "inf", "invalid"):
                with self.subTest(value=value):
                    with self.assertRaises(argparse.ArgumentTypeError):
                        positive_seconds(value)

        def test_staging_root_may_be_empty_but_not_contain_a_lease(self):
            with tempfile.TemporaryDirectory(prefix="taba-soak-regression-") as private:
                root = Path(private)
                environment = private_environment(root)
                staging = Path(environment["TMPDIR"]) / f"taba-layers-{os.geteuid()}"
                staging.mkdir(mode=0o700)
                self.assertEqual(scratch_residue(root), [])
                (staging / "lease").mkdir()
                self.assertEqual(scratch_residue(root), [f"tmp/{staging.name}/lease/"])

    result = unittest.TextTestRunner(verbosity=2).run(
        unittest.defaultTestLoader.loadTestsFromTestCase(Regression)
    )
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    sys.dont_write_bytecode = True
    if sys.argv[1:] == ["--self-test"]:
        raise SystemExit(self_test())
    raise SystemExit(main())
