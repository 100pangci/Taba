"""Interrupt only a disposable Taba process. Reopen twice after each fault."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)


def scenario(fault, external=False, new_save=False):
    with tempfile.TemporaryDirectory(prefix='taba-restart-') as folder:
        root = Path(folder)
        env = dict(os.environ, HOME=folder, TMPDIR=folder, XDG_STATE_HOME=folder,
                   XDG_CONFIG_HOME=folder, XDG_CACHE_HOME=folder, XDG_RUNTIME_DIR=folder)
        source = root / 'outer.zip'
        with zipfile.ZipFile(source, 'w') as z:
            z.writestr('a.txt', 'initial')
            z.writestr('b.txt', 'untouched')
            z.writestr('empty/', '')
        original = source.read_bytes()

        def edit(*args, code=0):
            p = subprocess.run([exe, 'edit', *args, '--json'], env=env, cwd=root,
                               input=b'', capture_output=True, timeout=15)
            assert p.returncode == code and not p.stderr, (args[0], p.returncode, p.stderr)
            return json.loads(p.stdout)

        copy = edit('checkout', source, '--entry', 'a.txt')['data']
        document = Path(copy['file'])
        document.write_bytes(b'saved')
        digest = edit('check', copy['id'])['data']['sha256']
        args = ['apply', copy['id'], '--sha256', digest]
        trace = root / 'trace'
        p = subprocess.run(['strace', '-qq', '--kill-on-exit', '-o', trace,
                            '-e', 'trace=renameat2', '-e', 'inject=renameat2:' + fault,
                            exe, 'edit', *args, '--json'], cwd=root, env=env,
                           input=b'', capture_output=True, timeout=20)
        step = int(fault.split('when=')[1])
        target = ['outer.zip', 'restore.archive', 'history-', 'record.json'][step-1]
        assert target in trace.read_text().splitlines()[step-1]
        before = step == 1 or (step == 2 and 'ENOSPC' in fault)
        unproven = not before and step < 4
        if 'ENOSPC' in fault:
            assert 'ENOSPC' in trace.read_text()
            if before:
                assert p.returncode == 1 and json.loads(p.stdout)['error']['code'] == 'space'
            else:
                assert p.returncode == 4 and json.loads(p.stdout)['status'] == 'partial'
        else:
            assert p.returncode == -signal.SIGKILL, (p.returncode, trace.read_text())
        assert (source.read_bytes() == original) == before
        with zipfile.ZipFile(source) as z:
            assert z.testzip() is None and z.read('b.txt') == b'untouched'
            assert z.read('a.txt') == (b'initial' if before else b'saved') and 'empty/' in z.namelist()
        if external:
            replacement = root / 'external.zip'
            replacement.write_bytes(source.read_bytes())
            replacement.replace(source)
        if new_save:
            document.write_bytes(b'later')
            args[-1] = edit('check', copy['id'])['data']['sha256']
        version = source.stat()
        session = root / 'another-session'
        session.mkdir(mode=0o755)
        for runtime in (str(session), ''):
            env['XDG_RUNTIME_DIR'] = runtime
            assert edit('list')['data']['copies'][0]['id'] == copy['id']
            if unproven or external or new_save:
                assert edit(*args, code=3)['error']['code'] == 'changed'
            elif before:
                assert edit('check', copy['id'])['data']['changed']
            else:
                assert not edit(*args)['data']['changed']
            assert source.stat().st_ino == version.st_ino and source.stat().st_ctime_ns == version.st_ctime_ns
            assert document.read_bytes() == (b'later' if new_save else b'saved')
        if unproven:
            # Without the published digest there is no authority to rebase.
            # Preserve the editor's bytes and allow independent recovery.
            export = root/'rescued.txt'
            edit('save', copy['id'], '--output', export)
            assert export.read_bytes() == document.read_bytes()
            assert source.stat().st_ctime_ns == version.st_ctime_ns
        if before:
            assert not edit(*args)['data']['changed']
        print(fault, external, new_save, 'OK')


if not __debug__:
    raise RuntimeError('assertions required')
for fault in ('signal=SIGKILL', 'error=ENOSPC'):
    for index in range(1, 5):
        scenario(f'{fault}:when={index}')
scenario('error=ENOSPC:when=4', external=True)
scenario('error=ENOSPC:when=4', new_save=True)
