"""Exercise desktop registration, exact file selections and GPUI forwarding."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import struct
import subprocess
import sys
import tempfile
import time
import zipfile

lab = runpy.run_path(str(Path(__file__).with_name("desktop_linux.py")))
wait = lab["wait"]


def window_layout(trace, offset, tabs):
    """Match a ready, focused frame and its layout from a single GPUI render."""
    match = None
    ready = False
    with trace.open("rb") as stream:
        stream.seek(offset)
        for line in stream:
            if not line.endswith(b"\n"):
                break
            if line.startswith(b"TABA_UI frame "):
                ready = all(token in line.split() for token in
                            (b"active=true", b"loading=false", b"busy=false", b"depth=0"))
                continue
            if not line.startswith(b"TABA_UI layout "):
                continue
            fields = dict(item.split(b"=", 1) for item in line.split()[2:] if b"=" in item)
            if fields.get(b"tabs") == str(tabs).encode():
                match = (tuple(int(fields[key]) for key in (b"rows", b"cursor", b"top", b"active_tab"))
                         if ready else None)
            ready = False
    return match


def packet(paths):
    entries = [bytes(path) for path in paths]
    return b"TABAPTH1" + struct.pack("<I", len(entries)) + b"".join(
        struct.pack("<I", len(entry)) + entry for entry in entries)


def run(exe, out, backend, xvfb=None):
    with lab["Desktop"](exe, out, backend, xvfb_root=xvfb) as app:
        assert not list(out.iterdir())
        for name in ("HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR"):
            assert Path(app.env[name]).is_relative_to(app.home)
        for name in ("SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"):
            app.env.pop(name, None)
        app.env.update(TMPDIR=str(app.home), GDK_SCALE="1")
        names = ["-one.zip", "中文 100%.zip", """写真 " & ' # %u.zip""", "line\ntwo.zip"]
        paths = [app.work / name for name in names]
        for i, path in enumerate(paths):
            with zipfile.ZipFile(path, "w") as archive:
                for j in range(i + 1):
                    archive.writestr(f"driver{j}.inf", f"Device={i}-{j}")
        before = [hashlib.sha256(path.read_bytes()).digest() for path in paths]
        data = Path(app.env["XDG_DATA_HOME"])
        desktop = data / "applications/taba.desktop"
        default = Path(app.env["XDG_CONFIG_HOME"]) / "mimeapps.list"
        marker = b"[Default Applications]\napplication/zip=another.desktop;\n"
        default.write_bytes(marker)
        app.launch()
        layout = app.frame("rows=4 ", kind="layout")
        offset_y = 0
        if app.wayland:
            width = int(layout.split("viewport=")[1].split("x")[0])
            if width < 1500:
                app.click(width - 48, 18)
                layout = wait(lambda: (s if (s := app.latest("layout")) and
                    int(s.split("viewport=")[1].split("x")[0]) >= 1500 else None), "maximize")
            offset_y = app.output.get_geometry().height - int(layout.split("viewport=")[1].split()[0].split("x")[1])
            assert 0 <= offset_y <= 120
        else:
            app.win.configure(x=0, y=0, width=1050, height=760)
            app.d.sync()
            app.frame("viewport=1050x760", kind="layout")

        def click(token):
            layout = app.frame(token + "@", kind="layout")
            x, y, width, height = map(int, layout.split(token + "@")[1].split("|")[0].split(","))
            app.click(x + width // 2, y + offset_y + height // 2)

        def capture(name, private=False):
            layout = app.latest("layout")
            x, y, width, height = map(int, layout.split("modal=")[1].split()[0].split(","))
            assert x >= 0 and y >= 0 and width >= 128 and height >= 64
            app.capture(name, f"{width}x{height}+{x}+{y + offset_y}", private=private)

        def invoke(*args, code=0, raw=b""):
            result = subprocess.run([exe, *args], input=raw, cwd=app.work, env=app.env,
                                    timeout=12, capture_output=True)
            assert result.returncode == code, (args[:3], result.returncode, result.stderr[:100])
            assert app.app.poll() is None
            return result.stdout

        def status():
            assert default.read_bytes() == marker
            return json.loads(invoke("integration", "status", "--json"))["data"]

        app.key("F9", "Right", "Right", "Right")
        click("Integration")
        app.frame("Install@", "Field(open)@", kind="layout")
        capture("integration-panel")
        click("Field(open)")
        click("Install")
        app.frame("depth=2 ")
        app.frame("Install@", kind="layout")
        capture("integration-confirm")
        app.key("Escape")
        app.frame("Install@", kind="layout")
        assert not desktop.exists() and not status()["installed"]
        def confirm(button):
            click(button)
            app.frame("depth=2 ")
            click(button)
            app.frame("depth=1 ")

        confirm("Install")
        app.frame("Uninstall@", "RepairIntegration@", kind="layout")
        info = status()
        assert info["installed"] and "open" not in info["selection"]["actions"]
        assert len(info["selection"]["actions"]) == 5 and len(info["selection"]["extensions"]) == 21
        assert desktop.exists() and len(list((data / "nautilus/scripts/Taba").iterdir())) == 5
        desktop.unlink()
        confirm("RepairIntegration")
        app.frame("Uninstall@", kind="layout")
        assert desktop.exists() and status()["installed"]
        # A second process changes the selection while the old form is open.
        invoke("integration", "install", "--menus", "open", "--json")
        confirm("Uninstall")
        app.frame("Refresh@", kind="layout")
        assert status()["selection"]["actions"] == ["open"]
        click("Refresh")
        app.frame("Uninstall@", kind="layout")
        confirm("Uninstall")
        app.frame("Install@", kind="layout")
        assert not desktop.exists() and not status()["installed"]
        app.key("Escape")
        app.frame("depth=0 ", "loading=false")
        print("registration confirmed, cancelled, repaired and removed, rejected stale panel", flush=True)

        invoke("--gui", "--action", "open", "--", paths[0], "missing.zip", code=1)
        binary = packet(paths)
        for invalid in (binary[:-1], binary + b"x"):
            invoke("--gui", "--action", "open", "--paths-stdin", code=2, raw=invalid)
        app.frame("tabs=1 ", "rows=4 ", kind="layout")
        start = app.trace.stat().st_size
        invoke("--gui", "--new-tab", "--action", "open", "--paths-stdin", raw=binary)
        for i in range(1, len(paths) + 1):
            app.frame("loading=false", "depth=0 ", offset=start)
            app.frame("tabs=5 ", f"rows={i} ", kind="layout", offset=start)
            start = app.trace.stat().st_size
            app.key("Alt_L+n")
        app.frame("tabs=5 ", "rows=4 ", kind="layout", offset=start)
        print("forwarded special names in order, rejected incomplete selections", flush=True)
        for i, action in enumerate(("add", "quick-add", "extract-here", "extract-named", "extract")):
            start = app.trace.stat().st_size
            chosen = paths[:2]
            invoke("--gui", "--action", action, "--", *chosen)
            app.frame("loading=false", "depth=1 ", offset=start)
            expected = "Field(name)@" if action in ("add", "quick-add") else "Field(conflict)@"
            layout = app.frame(f"tabs={6 + i} ", expected, kind="layout", offset=start)
            if action.startswith("extract"):
                assert ("Field(path)@" in layout) == (action == "extract"), action
            if action == "quick-add":
                # This view includes the absolute private profile path.
                capture("quick-add", private=True)
            app.key("Escape")
            app.frame("loading=false", "depth=0 ")
        assert set(app.work.iterdir()) == set(paths)
        assert [hashlib.sha256(path.read_bytes()).digest() for path in paths] == before
        print("five action forms verified, cancellation preserved every input", flush=True)
        previous_windows = {w.id for w in app.windows()} if not app.wayland else set()
        primary = wait(lambda: window_layout(app.trace, 0, 10), "focused primary window")
        assert primary and primary[0] == 4
        start = app.trace.stat().st_size
        invoke("--gui", "--new-window", "--", paths[0])
        # A blur redraw of the original window can follow the new window's
        # first complete frame. Check the latest state of each separately.
        def opened():
            state = window_layout(app.trace, start, 1)
            return state and state[0] == state[3] == 1

        if not app.wayland:
            window = wait(lambda: next((w for w in app.windows()
                if w.id not in previous_windows and w.get_geometry().width >= 700), None), "second GPUI window")
            app.activate(window)
        wait(opened, "one archive in the focused new window")
        app.key("Home")
        wait(lambda: window_layout(app.trace, start, 1) == (1, 0, 0, 1), "new window at Home")
        start = app.trace.stat().st_size
        app.key("End")
        wait(lambda: window_layout(app.trace, start, 1) == (1, 1, 0, 1), "new window handles End")
        start = app.trace.stat().st_size
        app.key("F9", *(["Down"] * 8), "Return")
        if not app.wayland:
            wait(lambda: not any(w.id == window.id for w in app.windows()), "second window closed")
            app.activate(app.win)
        app.frame("active=true", "depth=0 ", "loading=false", offset=start)
        app.frame("tabs=10 ", "rows=4 ", kind="layout", offset=start)
        restored = wait(lambda: window_layout(app.trace, start, 10), "focused original window")
        assert restored == primary, ("primary window position changed", primary, restored)
        time.sleep(.2)
        # Commit the same five forms through their actual default buttons.
        # Each source has a distinct payload, so a misdirected action cannot
        # pass by producing an unrelated file with the expected name.
        for i, action in enumerate(("quick-add", "extract-here", "extract-named", "extract", "add")):
            source = app.work / f"-包 {i}%.zip"
            entry = f"driver{i}.inf"
            payload = f"Device={i}".encode()
            with zipfile.ZipFile(source, "w") as archive:
                archive.writestr(entry, payload)
            original = source.read_bytes()
            start = app.trace.stat().st_size
            invoke("--gui", "--action", action, "--", source)
            app.frame("depth=1 ", "loading=false", offset=start)
            expected = "Field(conflict)@" if action.startswith("extract") else "Field(name)@"
            app.frame(f"tabs={11 + i} ", expected, "Ok@", kind="layout", offset=start)
            if action.startswith("extract"):
                parent = app.work if action == "extract-here" else source.with_suffix("")
                delivered = parent / entry
            else:
                delivered = source.with_name(source.name + ".zip")
            assert not delivered.exists()
            time.sleep(.35)
            start = app.trace.stat().st_size
            click("Ok")
            wait(delivered.is_file, action + " published output")
            app.frame("busy=false", "depth=1 ", "field=- ", offset=start)
            app.frame("Ok@", kind="layout", offset=start)
            assert source.read_bytes() == original
            if action.startswith("extract"):
                assert delivered.read_bytes() == payload
            else:
                with zipfile.ZipFile(delivered) as archive:
                    assert archive.namelist() == [source.name]
                    assert archive.read(source.name) == original
            app.key("Escape")
            app.frame("depth=0 ", "loading=false")
        assert [hashlib.sha256(path.read_bytes()).digest() for path in paths] == before
        print("five confirmed actions delivered and independently read back", flush=True)
        app.quit()
        assert default.read_bytes() == marker
        print("detached window closed without terminating the primary, desktop defaults unchanged")


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    out = Path(sys.argv[2]).resolve()
    backend = sys.argv[3]
    if backend == "xvfb":
        with tempfile.TemporaryDirectory(prefix="taba-integration-") as private:
            run(exe, out, "x11", private)
        sys.exit(0)
    assert backend in ("x11", "wayland")
    if os.environ.get("TABA_VIRTUAL_KWIN") != "1":
        sys.exit(subprocess.call(["bash", Path(__file__).with_name("isolated-kde.sh"),
                                  sys.executable, "-I", Path(__file__).resolve(), exe, out, backend]))
    run(exe, out, backend)
