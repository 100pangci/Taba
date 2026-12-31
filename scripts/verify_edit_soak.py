"""Run a private, persistent TUI and independent edit clients. Requires pyte on Linux."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import termios
import time
import zipfile

spec = importlib.util.spec_from_file_location('pty_linux', Path(__file__).with_name('pty_linux.py'))
ui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ui)
parser = argparse.ArgumentParser()
parser.add_argument('exe', type=Path)
parser.add_argument('--seconds', type=int, default=3600)
args = parser.parse_args()
if not __debug__ or args.seconds < 10:
    parser.error('enable assertions and run at least 10 seconds')
ui.exe = args.exe.resolve(strict=True)


def stop(*_):
    raise SystemExit(143)


def used(directory):
    return sum(p.stat().st_size for p in directory.rglob('*') if not p.is_symlink() and p.is_file())


signal.signal(signal.SIGTERM, stop)
with tempfile.TemporaryDirectory(prefix='taba-soak-') as tmp:
    root = Path(tmp)
    work = root / 'work'
    work.mkdir()
    env = ui.base_env(root)
    for key in ('DBUS_SESSION_BUS_ADDRESS', 'WAYLAND_SOCKET', 'XAUTHORITY', 'SSH_AUTH_SOCK',
                'SSH_TTY', 'SSH_CONNECTION', 'TABA_RAR', 'RAR'):
        env.pop(key, None)
    for key, name in [('XDG_RUNTIME_DIR', 'run'), ('XDG_CACHE_HOME', 'cache'),
                      ('XDG_DATA_HOME', 'data'), ('TMPDIR', 'tmp')]:
        env[key] = str(root / name)
        (root / name).mkdir(mode=0o700)
    archive = work / 'docs.zip'
    with zipfile.ZipFile(archive, 'w') as z:
        for i in range(24):
            z.writestr(f'letter{i:02}.txt', 'start')

    def edit(*command):
        result = subprocess.run([ui.exe, 'edit', *command, '--json'], cwd=work, env=env,
                                input=b'', capture_output=True, check=True, timeout=30)
        return json.loads(result.stdout)['data']

    copies = [edit('checkout', archive, '--entry', f'letter{i:02}.txt') for i in range(2)]
    terminal = ui.Terminal(work, env=env, root=root)
    pid = terminal.process.pid
    proc = Path('/proc') / str(pid)
    start = time.monotonic()

    def sample(cycles):
        status = (proc / 'status').read_text().splitlines()
        values = {k: v.split()[0] for k, v in (line.split(':', 1) for line in status) if v.strip()}
        stats = (proc / 'stat').read_text().split()
        children = {child for task in (proc / 'task').iterdir()
                    for child in (task / 'children').read_text().split() if child}
        print(json.dumps(dict(elapsed=round(time.monotonic() - start, 3), cycles=cycles,
                              cpu=(int(stats[13]) + int(stats[14])) / os.sysconf('SC_CLK_TCK'),
                              rss_kib=int(values['VmRSS']), peak_kib=int(values['VmHWM']),
                              threads=int(values['Threads']), fd=len(list((proc / 'fd').iterdir())),
                              children=len(children), tmp=used(root / 'tmp'), cache=used(root / 'cache'),
                              state=used(root / 'state'),
                              plaintext=sum(Path(x['file']).stat().st_size for x in copies))), flush=True)

    try:
        terminal.wait_for('docs.zip')
        n = 0
        sample(n)
        while (elapsed := time.monotonic() - start) < args.seconds:
            if args.seconds >= 600 and (elapsed < 60 or elapsed > args.seconds - 180 or
                                        args.seconds / 3 < elapsed < args.seconds * .4):
                terminal.read(min(15, args.seconds - elapsed))
                sample(n)
                continue
            terminal.key('f5')
            terminal.read(.3)
            terminal.move_to('docs.zip')
            terminal.key('enter')
            terminal.wait_for('letter00.txt')
            terminal.key('ctrl-a', 'f6')
            terminal.wait_for('解压')
            terminal.key('esc', 'back')
            terminal.wait_for('docs.zip', absent='letter00.txt')
            doc = copies[n % 2]
            content = f'round{n}'.encode()
            Path(doc['file']).write_bytes(content)
            state = edit('check', doc['id'])
            assert state['changed']
            edit('apply', doc['id'], '--sha256', state['sha256'])
            with tempfile.TemporaryDirectory(dir=root) as out:
                path = Path(out) / 'transfer.txt'
                edit('save', doc['id'], '--output', path)
                assert path.read_bytes() == content
            with zipfile.ZipFile(archive) as z:
                assert z.read(f'letter{n % 2:02}.txt') == content
            terminal.read(1.2)
            terminal.key('esc')
            n += 1
            sample(n)
            if args.seconds >= 600:
                terminal.read(18)
        terminal.key('f10')
        assert terminal.process.wait(timeout=5) == 0
        assert termios.tcgetattr(terminal.fd) == terminal.initial_termios and n > 0
        print(json.dumps(dict(exit=0, tmp=used(root / 'tmp'), cache=used(root / 'cache'),
                              state=used(root / 'state'), elf=ui.digest(ui.exe))), flush=True)
    finally:
        terminal.close()
