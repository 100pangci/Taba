"""Exercise the installed Linux binary against a private XDG root only."""
import fcntl
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    legacy = Path(__file__).with_name("association.py").resolve()
    with tempfile.TemporaryDirectory(prefix="taba-test-") as home:
        root = Path(home)
        paths = {}
        for name in ("RUNTIME_DIR", "CONFIG_HOME", "STATE_HOME", "DATA_HOME", "CACHE_HOME"):
            path = root / name
            path.mkdir(mode=0o700)
            paths["XDG_" + name] = str(path)
        env = dict(paths, HOME=home, PATH="/usr/bin:/bin", LC_ALL="C.UTF-8")
        defaults = root / "CONFIG_HOME/mimeapps.list"
        sentinel = b"[Default Applications]\napplication/zip=Another.desktop;\n"
        defaults.write_bytes(sentinel)
        data = root / "DATA_HOME"
        desktop = data / "applications/taba.desktop"
        service = data / "kio/servicemenus/taba.desktop"
        scripts = data / "nautilus/scripts/Taba"
        state = root / "STATE_HOME/taba/integration.json"
        program = root / "安装路径 ' $() & 100% /taba"
        program.parent.mkdir()
        shutil.copy(source, program)

        def run(*argv, ok=0, input=b""):
            proc = subprocess.run(argv, cwd=root, env=env, input=input, capture_output=True, timeout=20)
            assert defaults.read_bytes() == sentinel
            assert proc.returncode == ok, (argv, proc.returncode, proc.stdout[:400], proc.stderr[:400])
            return proc.stdout

        def op(*args, ok=0):
            doc = json.loads(run(program, "integration", *args, "--json", ok=ok))
            assert doc["command"] == "integration" and doc["schema_version"] == 1
            assert doc["status"] == {0: "ok", 1: "error", 2: "error", 3: "error", 4: "partial"}[ok], doc
            return doc["data"] if ok in (0, 4) else doc["error"]

        assert not op("status")["installed"]
        assert not list(data.iterdir()) and not list(state.parent.parent.iterdir())
        for args in [("status", "--extensions", ".zip"), ("install", "--extensions", ".unknown"),
                     ("install", "--menus", "add,add"), ("install", "--menus", "here"),
                     ("install", "--menus", "none", "--extensions", "none")]:
            op(*args, ok=2)
        assert not list(data.iterdir())
        old = json.loads(run(sys.executable, "-I", legacy, "install", "--exe", program))
        assert old["exe"] == str(program) and old["platform"] == "linux"
        assert json.loads(program.with_name("taba.association.json").read_bytes())["version"] == 1
        desktop.chmod(0o600)
        assert op("status")["legacy"] and not state.exists()
        previous = program
        program = previous.parent.rename(root / "升级 100%") / "taba"
        assert op("status")["moved"] and not op("status")["installed"]
        repaired = op("repair")
        assert repaired["installed"] and not repaired["legacy"]
        assert set(repaired["selection"]["extensions"]) == {".rar", ".rar5", ".zip", ".7z"}
        assert not scripts.exists() and not service.exists()
        assert "升级 100%%" in desktop.read_text() and " -- %F" in desktop.read_text()
        assert state.stat().st_mode & 0o077 == 0
        assert not op("uninstall")["installed"] and not desktop.exists()
        assert not op("status")["legacy"]
        first = op("install")
        assert len(first["selection"]["actions"]) == 6 and first["installed"]
        assert len(list(scripts.iterdir())) == 6
        files = [desktop, service, *sorted(scripts.iterdir())]
        for path in files:
            assert stat.S_IMODE(path.stat().st_mode) == (0o644 if path == desktop else 0o755)
        if shutil.which("desktop-file-validate", path=env["PATH"]):
            run("desktop-file-validate", desktop)
        snapshot = [(p.read_bytes(), p.stat().st_ino) for p in [*files, state]]
        assert op("install")["changed"] == 0
        assert snapshot == [(p.read_bytes(), p.stat().st_ino) for p in [*files, state]]
        service.unlink()
        assert op("status")["missing"] and not op("status")["installed"]
        assert op("repair")["changed"] == 1 and service.exists()
        program = program.parent.rename(root / "moved") / "taba"
        assert op("status")["moved"]
        assert op("repair")["installed"]
        assert all(str(program).encode() in path.read_bytes() for path in files)
        op("install", "--extensions", ".ZIP,.7z", "--menus", "add,quick-add")
        assert "application/zip;" in desktop.read_text() and "application/vnd.rar;" not in desktop.read_text()
        assert len(list(scripts.iterdir())) == 2
        op("repair", "--extensions", "none")
        assert not desktop.exists() and len(list(scripts.iterdir())) == 2
        op("repair", "--extensions", ".zip", "--menus", "none")
        assert desktop.exists() and not service.exists()
        assert not scripts.exists() or not list(scripts.iterdir())
        op("repair", "--menus", "open")
        other = b"[Desktop Entry]\nName=Other\n"
        desktop.write_bytes(other)
        assert op("status")["foreign"]
        op("repair", ok=3)
        assert desktop.read_bytes() == other and service.exists()
        assert op("uninstall", ok=4)["foreign"]
        assert desktop.read_bytes() == other and not service.exists()
        op("install", ok=3)
        assert desktop.read_bytes() == other and not service.exists()
        desktop.unlink()
        desktop.symlink_to(defaults)
        op("install", ok=3)
        assert desktop.is_symlink() and not service.exists()
        desktop.unlink()
        lock = state.with_suffix(".lock")
        with lock.open("rb") as handle:
            fcntl.flock(handle, fcntl.LOCK_EX)
            op("install", ok=3)
        # A substituted lock must not redirect writes, even before the first
        # registration file is created.
        record = state.read_bytes()
        lock.unlink()
        lock.symlink_to(defaults)
        assert op("install", ok=1)["code"] == "io"
        assert lock.is_symlink() and state.read_bytes() == record
        assert not desktop.exists() and not service.exists()
        lock.unlink()
        op("install")
        raw = state.read_bytes()
        state.write_bytes(raw[:-1])
        op("uninstall", ok=1)
        assert desktop.exists() and service.exists()
        state.write_bytes(raw)
        assert not op("uninstall")["installed"] and not desktop.exists()
        assert not op("uninstall")["changed"]
        assert defaults.read_bytes() == sentinel
        print("Linux integration: legacy migration, selection, move, repair, ownership, lock, corruption and defaults OK")


if __name__ == "__main__":
    main()
