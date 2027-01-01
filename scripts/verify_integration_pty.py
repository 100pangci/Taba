"""Run real keyboard and mouse registration in a disposable terminal profile."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile


def verify(executable, root):
    harness = runpy.run_path(str(Path(__file__).with_name("verify_viewer_pty.py")))
    ui = harness["UI"]
    ui.exe = executable
    ui.output = root
    work = root / "work"
    work.mkdir()
    env = harness["private_environment"](root)
    env["XDG_DATA_HOME"] = str(root / "data")
    defaults = Path(env["XDG_CONFIG_HOME"]) / "mimeapps.list"
    marker = b"[Default Applications]\napplication/zip=Another.desktop;\n"
    defaults.write_bytes(marker)
    term = ui.Terminal(work, width=105, height=34, env=env, root=root, prefix="integration")

    def status():
        command = [executable, "integration", "status", "--json"]
        result = subprocess.run(command, env=env, cwd=work, capture_output=True,
                                input=b"", timeout=10, check=True)
        assert defaults.read_bytes() == marker
        return json.loads(result.stdout)["data"]

    def wait(needle):
        return harness["screen_wait"](term, needle, root, executable, root)

    try:
        wait("Taba")
        term.key("f9", "right", "right", "right")
        wait("系统集成")
        term.click_text("系统集成")
        wait("尚未登记")
        term.click_button("安装")
        wait("确认登记更改")
        term.key("esc")
        wait("尚未登记")
        assert not status()["installed"]
        term.key_button("安装")
        wait("确认登记更改")
        term.click_button("安装", last=True)
        wait("所选登记已生效")
        info = status()
        assert info["installed"] and len(info["selection"]["actions"]) == 6
        assert len(info["selection"]["extensions"]) == 21
        term.click_button("撤销登记")
        wait("确认登记更改")
        term.key_button("撤销登记")
        wait("尚未登记")
        assert not status()["installed"]
        assert not (root / "data/applications/taba.desktop").exists()
        term.key("esc")
        harness["exit_cleanly"](term)
        assert term.counts["mouse"] >= 4 and term.counts["keys"] >= 8
        print("PTY registration cancelled, installed, removed and terminal restored", term.counts)
    except BaseException:
        harness["finish_terminal"](term)
        raise


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="taba-registration-") as private:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(private).resolve())
