"""Fedora/Linux live storage faults, synthetic data only. No host mounts.
Use the public rar binary for the fixture and actual recovery runs. The two
faults inside the private mount run the embedded SDK or space preflight only.
"""
import errno
import hashlib
import json
import os
from pathlib import Path
import random
import signal
import subprocess as sp
import sys
import tempfile
import time
import zipfile


def sha(p):
    with p.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def snapshot(folder):
    return {p.name: sha(p) for p in folder.iterdir() if p.is_file()}


def environment(folder):
    env = dict(os.environ)
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', 'RAR'):
        env.pop(key, None)
    for key in ('HOME', 'XDG_CONFIG_HOME', 'XDG_STATE_HOME', 'XDG_RUNTIME_DIR', 'TMPDIR'):
        env[key] = str(folder)
    return env


def checked(p, action, error):
    doc = json.loads(p.stdout)
    assert not p.stderr and doc['schema_version'] == 1 and doc['command'] == action
    code = (doc.get('error') or {}).get('code')
    assert code == error and bool(p.returncode) == bool(error), (action, code, error, p.returncode)
    return doc['data']


def cli(*args, error=None, prefix=()):
    p = sp.run([*prefix, exe, *args, '--json'], cwd=root, env=env,
               input=b'', capture_output=True, timeout=55)
    return checked(p, args[0], error)


def fixture():
    engine = cli('engines')['rar']
    assert engine['reconstruct_multiple']
    rar = Path(engine['path']).resolve(strict=True)
    group.mkdir()
    raw = random.Random(41).randbytes(5 * MiB + 4096)
    (group/'payload').write_bytes(raw)
    for name, flags in [('source.rar', []), ('group.rar', ['-v512k', '-rv3'])]:
        sp.run([rar, 'a', '-cfg-', '-idq', '-m0', *flags, '--', name, 'payload'], cwd=group,
               env=env, input=b'', capture_output=True, timeout=45, check=True)
    parts = sorted(group.glob('group.part*.rar'))
    assert len(parts) == 11 and len(list(group.glob('*.rev'))) == 3
    originals = {p.name: sha(p) for p in parts}
    for i in (0, 4):
        parts[i].unlink()
    return originals


def publication(originals):
    target = root/'recovered'
    before = snapshot(group)
    log = root/'calls'
    args = ('repair', group/'group.part02.rev', '--group', '--output', target)
    trace = ['strace', '-qq', '-o', log, '-e', 'trace=renameat2']
    cli(*args, prefix=trace)
    assert snapshot(target) == originals and snapshot(group) == before
    lines = [line for line in log.read_bytes().splitlines() if line.startswith(b'renameat2(')]
    assert len(lines) >= 12 and b'"verified"' in lines[-1] and b'"recovered"' in lines[-1]
    target.rename(root/'complete')
    for when in (len(lines) - 5, len(lines)):
        inject = [*trace, '-e', f'inject=renameat2:error=ENOSPC:when={when}']
        cli(*args, prefix=inject, error='space')
        assert b'(INJECTED)' in log.read_bytes()
        assert snapshot(group) == before and not target.exists()
        assert not list(root.glob('.taba-*'))
    print('Real 11-volume recovery with two gaps: all hashes match. Injected ENOSPC on member and final publish OK', flush=True)


def interrupt_salvage():
    before = snapshot(group)
    target = root/'cancelled'
    log = root/'interrupted'
    # -D keeps the traced Taba process as our direct child. Never signal a
    # helper, process group or process discovered by a global name search.
    args = ['strace', '-D', '-qq', '-s', '0', '-o', log, '-e', 'trace=write',
            '-e', 'inject=write:delay_enter=1650ms:when=2',
            exe, 'repair', group/'source.rar', '--salvage', '--output', target, '--json']
    with sp.Popen(args, cwd=root, env=env, stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.PIPE) as child:
        deadline = time.monotonic()+20
        while not list(root.glob('.taba-*')):
            assert child.poll() is None and time.monotonic() < deadline
            time.sleep(.001)
        time.sleep(.1)
        assert Path(f'/proc/{child.pid}/exe').samefile(exe)
        child.send_signal(signal.SIGINT)
        out, err = child.communicate(timeout=20)
    assert not err and child.returncode == 130 and json.loads(out)['status'] == 'cancelled'
    assert b'(DELAYED)' in log.read_bytes()
    assert not target.exists() and not list(root.glob('.taba-*')) and snapshot(group) == before
    print('SIGINT during salvage: no published or abandoned files, source unchanged', flush=True)


def fill(limit):
    assert limit.is_mount() and limit.stat().st_dev != root.stat().st_dev
    size = os.statvfs(limit)
    assert size.f_frsize * size.f_blocks == CAPACITY
    total = 0
    with (limit/'filler').open('xb', buffering=0) as f:
        try:
            while total <= CAPACITY:
                total += f.write(bytes(64 * 1024))
        except OSError as error:
            assert error.errno == errno.ENOSPC
        else:
            raise AssertionError('volume did not reach its private limit')
    assert os.statvfs(limit).f_bavail == 0


def exhausted_during_write(limit, args):
    # Delay our own child's second write after the stage marker appears.
    # strace changes timing only. The kernel returns the actual ENOSPC.
    log = root/'delayed'
    trace = ['strace', '-qq', '-s', '0', '-o', log, '-e', 'trace=write', '-e',
             'inject=write:delay_enter=1800ms:when=2']
    with sp.Popen([*trace, exe, *args, '--json'], cwd=root, env=env, stdin=sp.DEVNULL,
                  stdout=sp.PIPE, stderr=sp.PIPE) as child:
        deadline = time.monotonic()+12
        while not list(limit.glob('.taba-*')):
            assert child.poll() is None and time.monotonic() < deadline
            time.sleep(.001)
        fill(limit)
        out, err = child.communicate(timeout=25)
    record = log.read_bytes()
    assert b'(DELAYED)' in record and b'ENOSPC' in record and b'(INJECTED)' not in record
    checked(sp.CompletedProcess([], child.returncode, out, err), args[0], 'space')
    assert not list(limit.glob('.taba-*'))
    (limit/'filler').unlink()


def live_space():
    limit = root/'limited'
    limit.mkdir()
    sp.run(['mount', '-t', 'tmpfs', '-o', f'size={CAPACITY},mode=0700', 'tmpfs', limit],
           check=True, timeout=10)
    fs = os.statvfs(limit)
    assert limit.is_mount() and limit.stat().st_dev != root.stat().st_dev
    assert fs.f_frsize * fs.f_blocks == CAPACITY
    base = limit/'source.zip'
    with zipfile.ZipFile(base, 'w') as z:
        z.writestr('notes.txt', b'old')
        z.writestr('keep.txt', b'same')
    source = snapshot(limit)
    materials = snapshot(group)
    copy = cli('edit', 'checkout', base, '--entry', 'notes.txt')
    doc = Path(copy['file'])
    assert doc.resolve().is_relative_to(root)
    doc.write_bytes(b'changed\n' * (MiB // 4))
    state = cli('edit', 'check', copy['id'])
    before = sha(doc)
    assert state['sha256'] == before
    repair = ('repair', group/'group.part02.rev', '--group', '--output', limit/'recovered')
    salvage = ('repair', group/'source.rar', '--salvage', '--output', limit/'readable')
    apply = ('edit', 'apply', state['id'], '--sha256', before)
    fill(limit)
    for args in (repair, apply):
        cli(*args, error='space')
    (limit/'filler').unlink()
    for args in (apply, salvage):
        exhausted_during_write(limit, args)
        assert snapshot(limit) == source and snapshot(group) == materials
        assert not (limit/'readable').exists() and not (limit/'recovered').exists()
        assert cli('edit', 'check', state['id'])['sha256'] == sha(doc) == before
    assert not cli(*apply)['changed']
    with zipfile.ZipFile(base) as z:
        assert z.testzip() is None and z.read('notes.txt') == doc.read_bytes()
        assert z.read('keep.txt') == b'same' and z.namelist().count('notes.txt') == 1
    cli('edit', 'discard', state['id'], '--sha256', before)
    print('Private tmpfs: RAR group and apply preflight, real ENOSPC in apply and salvage, retry and readback OK')


if not __debug__ or sys.platform != 'linux':
    raise SystemExit('Linux with assertions is required')
exe = Path(sys.argv[1]).resolve(strict=True)
MiB = 1024 * 1024
CAPACITY = 24 * MiB
os.umask(0o077)
if len(sys.argv) == 2:
    with tempfile.TemporaryDirectory(prefix='taba-space-') as temp:
        root = Path(temp)
        env = environment(root)
        group = root/'set'
        publication(fixture())
        interrupt_salvage()
        sp.run(['unshare', '-Urm', sys.executable, '-I', Path(__file__).resolve(),
                exe, root, os.readlink('/proc/self/ns/mnt'), os.readlink('/proc/self/ns/user')],
               env=env, cwd=root, timeout=80, check=True)
else:
    if (os.geteuid() != 0 or os.readlink('/proc/self/ns/mnt') == sys.argv[3]
            or os.readlink('/proc/self/ns/user') == sys.argv[4]):
        raise SystemExit('private user and mount namespaces required')
    root = Path(sys.argv[2]).resolve(strict=True)
    assert root == Path.cwd() and root.name.startswith('taba-space-')
    group = root/'set'
    env = environment(root)
    live_space()
