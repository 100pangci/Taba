"""Exercise both private KDE launchers, including a command that fails."""
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import tempfile
import time


def check(label, script, args, expected):
    # Inspect just mktemp's result, not a snapshot of unrelated /tmp entries.
    # Capture tracing in an anonymous file. Never print the private path.
    env = dict(os.environ, TABA_TEST_PYTHON=sys.executable, PS4='+ ')
    for name in ('DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'DBUS_SESSION_BUS_ADDRESS',
                 'BASH_XTRACEFD', 'BASH_ENV'):
        env.pop(name, None)
    cmd = ['bash', '-x', Path(__file__).with_name(script), *args]
    with tempfile.TemporaryFile() as trace:
        with subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=trace, env=env) as child:
            if label == 'terminate':
                if not select.select([child.stdout], [], [], 15)[0] or child.stdout.readline() != b'ready\n':
                    child.terminate()
                    raise RuntimeError('Private display did not get ready')
                child.terminate()
            child.communicate(timeout=40)
        trace.seek(0)
        output = trace.read()
    directory = re.findall(rb'^\+ session=(/tmp/taba-(?:kwin|kde)\.[a-zA-Z0-9]{8})$',
                           output, re.MULTILINE)
    if child.returncode != expected or len(directory) != 1:
        raise RuntimeError(f'{label} failed with exit {child.returncode}')
    path = Path(os.fsdecode(directory[0]))
    # KWin and dconf can recreate their configuration after an early rm.
    for _ in range(20):
        time.sleep(.05)
        if os.path.lexists(path):
            raise RuntimeError(f'{label} left a private display directory')
    print(label, 'exit', expected, 'clean')


if __name__ == '__main__':
    check('matrix', 'verify-linux.sh', ['--phase26', '--virtual-kwin', '--help'], 0)
    check('association', 'isolated-kde.sh', ['gio', 'mime', 'text/plain'], 0)
    check('failure', 'isolated-kde.sh', [sys.executable, '-I', '-c', 'raise SystemExit(23)'], 23)
    check('terminate', 'isolated-kde.sh', [sys.executable, '-I', '-c',
          'import time; print("ready", flush=True); time.sleep(20)'], 143)
