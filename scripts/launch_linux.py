"""用同一 Linux 可执行文件检查分派、脱敏、终端恢复。仅创建私有 PTY。"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import zipfile


def terminal(exe, root, env, args, key):
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 30, 100, 0, 0))
        before = termios.tcgetattr(slave)
        proc = subprocess.Popen([exe, *args], cwd=root, env=env,
                                stdin=slave, stdout=slave, stderr=slave)
        try:
            buf = bytearray()
            sent = False
            until = time.monotonic() + 10
            while time.monotonic() < until:
                if select.select([master], [], [], .1)[0]:
                    chunk = os.read(master, 65536)
                    if b"\x1b[6n" in buf[-3:] + chunk:
                        os.write(master, b"\x1b[1;1R")
                    buf.extend(chunk)
                elif proc.poll() is not None:
                    break
                elif not sent and b'\x1b[?1049h' in buf and len(buf) > 200:
                    os.write(master, b'\x1b[B' + key)
                    sent = True
            assert sent and proc.poll() == 0, (args, proc.poll(), buf[-120:])
            assert b'\x1b[?1049l' in buf and b'\x1b[?25h' in buf
            assert termios.tcgetattr(slave) == before
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait()
    finally:
        os.close(master)
        os.close(slave)


def main():
    exe = Path(sys.argv[1]).resolve(strict=True)
    env = dict(os.environ, TERM='xterm-256color')
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET'):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix='taba-launch-') as root:
        env.update(HOME=root, XDG_CONFIG_HOME=root, XDG_STATE_HOME=root, XDG_RUNTIME_DIR=root)
        def run(*args):
            result = subprocess.run([exe, *args], cwd=root, env=env, input=b'',
                                    capture_output=True, timeout=8)
            assert b'\x1b' not in result.stdout + result.stderr
            return result
        bare = run()
        assert bare.returncode == 0 and b'--help' in bare.stdout and not bare.stderr
        # A desktop token can leak into a terminal or a script's environment.
        # Capturing stdout must still print usage, even with a display set.
        marked = dict(env, DISPLAY=':65534', XDG_ACTIVATION_TOKEN='synthetic')
        captured = subprocess.run([exe], cwd=root, env=marked, input=b'',
                                  capture_output=True, timeout=8)
        assert captured.returncode == 0 and captured.stdout == bare.stdout and not captured.stderr
        for display in [dict(DISPLAY=':65534'), dict(WAYLAND_DISPLAY=str(Path(root) / 'absent'))]:
            failed = subprocess.run([exe, '--gui'], cwd=root, env=dict(env, **display),
                                    input=b'', capture_output=True, timeout=8)
            assert failed.returncode == 1 and not failed.stdout
            assert b'DISPLAY' in failed.stderr and b'panicked' not in failed.stderr
        # An SSH session can have a forwarded display and no TTY.
        remote = subprocess.run([exe], cwd=root, env=dict(marked, SSH_CONNECTION='synthetic'),
                                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                stderr=subprocess.PIPE, timeout=8)
        assert remote.returncode == 0 and not remote.stderr
        for args in [('--tui',), ('--gui',), ('--gui', '--tui'), ('--tui', '--gui'), ('--unknown',)]:
            error = run(*args)
            assert error.returncode and error.stderr and not error.stdout, args
        for args in [('--version',), ('--help',), ('tui', '--help')]:
            help_result = run(*args)
            assert not help_result.returncode and not help_result.stderr and help_result.stdout
        invalid = run('list', '--password=forbidden-demo', '--json')
        assert invalid.returncode and not invalid.stderr and b'forbidden-demo' not in invalid.stdout
        assert json.loads(invalid.stdout)['error']
        fixture = Path(__file__).resolve().parents[1] / 'crates/taba-core/tests/data/打印机驱动.zip'
        archive = Path(root) / '打印机 驱动.zip'
        archive.write_bytes(fixture.read_bytes())
        listed = run('list', archive, '--json')
        assert listed.returncode == 0 and not listed.stderr and json.loads(listed.stdout)['data']
        # 使用独立 ZIP 写入器。浅层阳性对照可防止把样本损坏误判为深度限制。
        for depth in (4, 600):
            deep = Path(root) / '层级.zip'
            with zipfile.ZipFile(deep, 'w') as z:
                z.writestr('a/' * depth + 'ok.txt', 'hello')
            result = run('list', deep, '--json')
            doc = json.loads(result.stdout)
            if depth == 4:
                assert not result.returncode and len(doc['data']['entries']) == 1
            else:
                assert result.returncode and doc['error']['code'] == 'limit'
        for name in ['list', 'tui', '--gui', '-x', '中文 目录', os.fsdecode(b'raw-\xff')]:
            (Path(root) / name).mkdir()
            terminal(exe, root, env, ['--', name], b'q')
        for args in [[], ['.'], [archive], ['tui'], ['--tui', '.']]:
            terminal(exe, root, env, args, b'\x03' if not args else b'q')
    print(hashlib.file_digest(exe.open('rb'), 'sha256').hexdigest(), 'CLI、无显示诊断及 11 个 PTY 场景通过')


if __name__ == '__main__':
    main()
