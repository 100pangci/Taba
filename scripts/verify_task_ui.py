"""Exercise a real disposable worker from GPUI, two PTYs and the CLI."""
from contextlib import contextmanager
import hashlib
from importlib import util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import termios
import time


def load(name):
    spec = util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    module = util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


worker = load("verify_smart_worker")
pty_lab = load("pty_linux")


def wait(probe, label, timeout=12):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        if value := probe():
            return value
        time.sleep(.06)
    raise AssertionError("Timed out waiting for " + label)


def worker_for(exe, work, root, app):
    env, paths = worker.isolated_environment(root)
    if app is not None:
        for var, name in [("XDG_STATE_HOME", "state"), ("XDG_RUNTIME_DIR", "runtime"),
                          ("XDG_CONFIG_HOME", "config")]:
            paths[name] = Path(app.env[var])
            env[var] = app.env[var]
    cfg = paths["config"] / "taba"
    cfg.mkdir(exist_ok=True)
    (cfg / "settings.json").write_text(json.dumps({"language": "zh-CN", "theme": "light"}))
    env.update(TERM="xterm-256color", LANG="C.UTF-8", LC_MESSAGES="zh_CN.UTF-8")
    return worker.Runner(exe, work, env, paths)


@contextmanager
def terminal(runner, out, counts, *, empty=False):
    pty_lab.exe = runner.executable
    pty_lab.output = out
    term = pty_lab.Terminal(runner.root, width=116, height=34, env=runner.env, prefix="tasks",
                            root=runner.root, counts=counts)
    try:
        term.wait_for("driver.zip")
        term.key("f8")
        term.wait_for("任务列表" if empty else "后台任务")
        yield term
    finally:
        if term.process.poll() is None:
            term.close()
        else:
            os.close(term.fd)


def capture(term, runner, out, name):
    text = term.text_screen().replace(str(runner.root), "<sample>")
    for path in runner.paths.values():
        text = text.replace(str(path), "<private>")
    text = re.sub(r"(?:/| › )(?:var/)?tmp(?: › |/)[^\s]+", "<private>", text)
    text = re.sub(r"taba-(?:tasks-|work\.|kde\.)[A-Za-z0-9_.-]+", "<private>", text)
    text = re.sub(r"[a-f0-9]{32,}", "<job>", text)
    (out / (name + ".txt")).write_text(text + "\n", encoding="utf-8")


def picture(app, name):
    layout = app.latest("layout")
    x, y, w, h = map(int, layout.split("modal=")[1].split()[0].split(","))
    if app.wayland:
        y += app.output.get_geometry().height - int(layout.split("viewport=")[1].split()[0].split("x")[1])
    assert x >= 0 and y >= 0 and w >= 128 and h >= 64
    app.capture(name, f"{w}x{h}+{x}+{y}")


def button(app, name):
    layout = app.frame(name + "@", kind="layout")
    box = layout.split("buttons=")[1].split()[0].split(name + "@")[1].split("|")[0]
    x, y, w, h = map(int, box.split(","))
    if app.wayland:
        y += app.output.get_geometry().height - int(layout.split("viewport=")[1].split()[0].split("x")[1])
    app.click(x + w // 2, y + h // 2)


def launch_gui(app):
    app.launch()
    if app.wayland:
        layout = app.frame("rows=", kind="layout")
        width = int(layout.split("viewport=")[1].split("x")[0])
        if width < 1500:
            app.click(width - 48, 18)
            wait(lambda: int(app.frame("rows=", kind="layout").split("viewport=")[1].split("x")[0]) >= 1500,
                 "maximized GPUI window")
    else:
        app.win.configure(x=0, y=0, width=1050, height=760)
        app.d.sync()
        app.frame("viewport=1050x760", kind="layout")
    app.key("F8")
    app.frame("depth=1 ")
    app.frame("ViewOptions@", "Refresh@", kind="layout")
    # Detail is only available after the async dashboard read.
    wait(lambda: "Details@" in app.latest("layout"), "dashboard buttons")
    picture(app, "task-manager")
    button(app, "ViewOptions")
    app.frame("depth=2 ")
    app.frame("Inspect@", kind="layout")
    picture(app, "task-commands")
    button(app, "Inspect")
    app.frame("depth=3 ")
    picture(app, "task-limit")
    app.key("Shift_L+Tab", "Left")
    button(app, "Ok")


def queued_controls(runner, term, out, archive):
    """Keep a second request queued behind the active conflict."""
    queued = runner.call("extract", archive, "--dest", "never",
                         "--background", "--request-id", "queued-fixture")["job_id"]
    term.wait_for(queued[:8])
    term.wait_for("排队中")
    term.key("home", "a")
    term.wait_for("完成后")
    term.click_button("完成后")
    term.wait_for("请选择完成动作")
    capture(term, runner, out, "completion-default")
    # Even clicking OK must leave the worker unarmed without a choice.
    term.click_button("确定")
    term.wait_for("请先选择完成动作")
    term.key("esc")
    assert runner.call("jobs", "status")["completion"] is None
    term.wait_for("后台任务")
    term.key("a")
    term.click_button("暂停")
    term.wait_for("已暂停")
    assert runner.show(queued)["status"] == "paused"
    term.key("space")
    term.wait_for("排队中", absent="已暂停")
    assert runner.show(queued)["status"] == "queued"
    term.key("a")
    term.click_button("取消任务")
    term.wait_for("已取消")
    runner.wait(queued, "cancelled", codes=(130,))
    assert not (runner.root / "never").exists()
    exported = runner.root / "failure.json"
    for attempt in (1, 2):
        term.key("home", "a")
        term.wait_for("导出失败项")
        term.click_button("导出失败项")
        term.wait_for("导出路径")
        term.paste(exported.name)
        term.click_button("确定")
        if attempt == 1:
            term.wait_for("后台任务", absent="导出路径")
            wait(exported.exists, "failed entry export")
            first = exported.read_bytes()
            doc = json.loads(first)
            assert doc["job_id"] == queued and doc["failures"][0]["status"] == "cancelled"
        else:
            term.wait_for("目标已存在或已变化")
            assert exported.read_bytes() == first
            capture(term, runner, out, "export-refused")
            term.key("esc")
    runner.call("jobs", "clear", queued)
    term.wait_for("后台任务", absent=queued[:8])


def run(exe, out, app=None):
    out.mkdir(parents=True, exist_ok=True)
    assert not list(out.iterdir())
    with tempfile.TemporaryDirectory(prefix="taba-tasks-") as temp:
        root = Path(temp)
        work = app.work if app else root / "work"
        work.mkdir(exist_ok=True)
        runner = worker_for(exe, work, root, app)
        counts = dict(keys=0, mouse=0, text=0)
        archive = work / "driver.zip"
        worker.write_zip(archive, {"driver.inf": b"new-driver"})
        original = hashlib.sha256(archive.read_bytes()).digest()
        (work / "out").mkdir()
        dest = work / "out/driver.inf"
        dest.write_bytes(b"old-driver")
        try:
            with terminal(runner, out, counts, empty=True) as fresh:
                fresh.read(.7)
                assert not (runner.paths["state"] / "taba/jobs-v1").exists()
                assert not list(runner.paths["runtime"].rglob("*.sock"))
                fresh.key("enter", "f10")
                assert fresh.process.wait(timeout=7) == 0
                assert termios.tcgetattr(fresh.fd) == fresh.initial_termios
            job = runner.call("extract", archive, "--dest", "out", "--on-conflict", "ask",
                              "--background", "--request-id", "driver-fixture")["job_id"]
            pid = runner.worker()
            initial = runner.wait(job, "conflict", codes=(4,))
            request = initial["children"][0]["request_id"]
            with terminal(runner, out, counts) as term:
                term.wait_for(job[:8])
                term.wait_for("等待处理冲突")
                capture(term, runner, out, "conflict")
                term.key("s")
                term.wait_for("状态")
                capture(term, runner, out, "sorted")
                if app:
                    launch_gui(app)
                    wait(lambda: runner.call("jobs", "status")["parallelism"] == 1,
                         "GUI concurrency change")
                    term.wait_for("并发", predicate=lambda s: any("1" in line and "并发" in line
                                                            for line in s.splitlines()))
                    assert runner.show(job)["children"][0]["request_id"] == request
                else:
                    runner.call("jobs", "limit", "--parallel", "1")
                term.key("s", "s")
                term.wait_for("时间排序")
                queued_controls(runner, term, out, archive)
                assert runner.show(job)["children"][0]["request_id"] == request
                term.key("m")
                term.wait_for("任务列表", absent="后台任务 · F8")
                term.read(.62)
                assert "后台任务 · F8" not in term.text_screen()
                # Deliberately detach with no answer to the worker.
            assert runner.worker() == pid and runner.show(job)["children"][0]["request_id"] == request
            assert dest.read_bytes() == b"old-driver"
            with terminal(runner, out, counts) as term:
                term.wait_for(job[:8])
                term.wait_for("等待处理冲突")
                term.key("v")
                term.wait_for("请先选择等待答复的子项", absent="冲突请求已过期")
                assert runner.show(job)["children"][0]["request_id"] == request
                term.key("down", "v")
                term.wait_for("后台任务冲突")
                term.wait_for("driver.inf")
                capture(term, runner, out, "resolve")
                term.click_button("自动改名")
                final = runner.wait(job, "completed")
                assert final["children"][0]["request_id"] is None
                term.wait_for("已完成")
                capture(term, runner, out, "finished")
                assert dest.read_bytes() == b"old-driver"
                copies = [p for p in dest.parent.iterdir() if p != dest]
                assert len(copies) == 1 and copies[0].read_bytes() == b"new-driver"
                term.key("m", "esc", "f10")
                assert term.process.wait(timeout=7) == 0
                assert termios.tcgetattr(term.fd) == term.initial_termios
            if app:
                if "depth=2 " in app.latest():
                    app.key("Escape")
                app.frame("depth=1 ")
                button(app, "Refresh")
                picture(app, "task-finished")
                button(app, "Ok")
                app.frame("depth=0 ")
                app.quit()
            assert runner.worker() == pid
            assert runner.show(job)["status"] == "completed"
            assert hashlib.sha256(archive.read_bytes()).digest() == original
            assert not list(work.rglob(".taba-*"))
            summary = dict(frontends=["cli", "tui", "gpui"] if app else ["cli", "tui"],
                           observers=2 if app else 1, same_worker=True, pty_reconnected=True,
                           paused_and_resumed=True, action_explicit=True, cancellation_verified=True,
                           failure_export_verified=True, export_no_clobber=True,
                           original_preserved=True, renamed_file_verified=True,
                           executable=hashlib.sha256(exe.read_bytes()).hexdigest(), counts=counts)
            (out / "task-ui.json").write_text(json.dumps(summary, indent=2) + "\n")
            print(json.dumps(summary))
        finally:
            runner.stop_worker_safely()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions are required")
    os.umask(0o077)
    exe = Path(sys.argv[1]).resolve(strict=True)
    out = Path(sys.argv[2]).resolve()
    backend = sys.argv[3]
    if backend == "tui":
        run(exe, out)
    elif backend == "xvfb":
        with tempfile.TemporaryDirectory(prefix="task-gui-") as temp:
            with load("desktop_linux").Desktop(exe, out, "x11", xvfb_root=temp) as app:
                run(exe, out, app)
    else:
        assert backend in ("x11", "wayland")
        if os.environ.get("TABA_VIRTUAL_KWIN") != "1":
            sys.exit(subprocess.call(["bash", Path(__file__).with_name("isolated-kde.sh"),
                                      sys.executable, "-I", Path(__file__).resolve(), exe, out, backend]))
        with load("desktop_linux").Desktop(exe, out, backend) as app:
            run(exe, out, app)
