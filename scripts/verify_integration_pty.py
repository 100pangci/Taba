"""Run real registration in a disposable terminal profile.

On Linux, --interrupt also exercises recovery with strace fault injection.
"""
import argparse
import json
from pathlib import Path
import runpy
import subprocess
import tempfile


def verify(executable, root, interrupt=False):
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

    def stop_registration(*args, step=3):
        command = ["strace", "-qq", "-e", "trace=renameat2", "-e",
                   f"inject=renameat2:signal=SIGKILL:when={step}",
                   executable, "integration", *args, "--json"]
        result = subprocess.run(command, env=env, cwd=work, capture_output=True,
                                input=b"", timeout=12)
        assert result.returncode == -9 and status()["interrupted"]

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
        if interrupt:
            # Stop during the first deletion after the durable intent. The
            # target selection is now empty, but prior entries remain live.
            stop_registration("uninstall")
            assert (root / "data/applications/taba.desktop").exists()
            assert len(list((root / "data/nautilus/scripts/Taba").iterdir())) == 6
            term.click_button("刷新")
            wait("中断")
        term.click_button("撤销登记")
        text = wait("确认登记更改")
        assert "21 个扩展名" in text and "6 个菜单项" in text, "wrong removal scope"
        if interrupt:
            term.key("esc")
            wait("中断")
            assert status()["interrupted"] and (root / "data/applications/taba.desktop").exists()
            term.click_button("撤销登记")
            wait("确认登记更改")
        term.key_button("撤销登记")
        wait("尚未登记")
        assert not status()["installed"]
        assert not (root / "data/applications/taba.desktop").exists()
        if interrupt:
            # A new registration can itself be interrupted. The next removal
            # must cover both selections even if it is also interrupted.
            subprocess.run([executable, "integration", "install", "--extensions", ".zip",
                            "--menus", "open", "--json"], env=env, cwd=work,
                           input=b"", capture_output=True, check=True, timeout=12)
            stop_registration("install", "--extensions", ".7z", "--menus", "add", step=4)
            desktop = root / "data/applications/taba.desktop"
            assert "application/x-7z-compressed" in desktop.read_text()
            assert (root / "data/nautilus/scripts/Taba/1 Open with Taba").exists()
            stop_registration("uninstall")
            term.click_button("刷新")
            wait("中断")
            term.click_button("撤销登记")
            text = wait("确认登记更改")
            assert "2 个扩展名" in text and "2 个菜单项" in text, "missing prior scope"
            assert ".7z" in text and ".zip" in text
            term.key_button("撤销登记")
            wait("尚未登记")
            assert not status()["registered"] and not desktop.exists()
            assert not list((root / "data/nautilus/scripts/Taba").glob("*"))
        term.key("esc")
        harness["exit_cleanly"](term)
        assert term.counts["mouse"] >= 4 and term.counts["keys"] >= 8
        print("PTY registration cancelled, installed, removed and terminal restored",
              term.counts, "interrupted", interrupt)
    except BaseException:
        harness["finish_terminal"](term)
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--interrupt", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="taba-registration-") as private:
        verify(args.executable.resolve(strict=True), Path(private).resolve(), args.interrupt)
