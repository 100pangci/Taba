"""Run under unshare -Urnm. Only fill a fresh, bounded private tmpfs."""
from concurrent.futures import ThreadPoolExecutor
import errno
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Barrier
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)


def edit(*args, reject=False):
    proc = subprocess.run([exe, 'edit', *args, '--json'], cwd=root, env=env, input=b'',
                          capture_output=True, timeout=20)
    result = json.loads(proc.stdout)
    assert not proc.stderr and (proc.returncode != 0) == reject, (args[0], result)
    return result['error' if reject else 'data']


def save(copy, value):
    path = Path(copy['file'])
    new = path.with_suffix('.new')
    new.write_bytes(value)
    new.replace(path)
    digest = edit('check', copy['id'])['sha256']
    return ('apply', copy['id'], '--sha256', digest)


def apply(args):
    gate.wait(timeout=5)
    return edit(*args)


def fill():
    assert os.statvfs(disk).f_blocks * os.statvfs(disk).f_frsize == 16 * 1024**2
    with filler.open('xb', buffering=0) as f:
        try:
            for _ in range(4097):
                f.write(b'x' * 4096)
        except OSError as e:
            assert e.errno == errno.ENOSPC
        else:
            raise AssertionError('expected ENOSPC')
    assert os.statvfs(disk).f_bavail == 0


def exercise():
    with zipfile.ZipFile(source, 'w') as z:
        for name in ('a', 'b', 'keep'):
            z.writestr(name + '.txt', name)
    original = source.read_bytes()
    a, b = [edit('checkout', source, '--entry', name + '.txt') for name in ('a', 'b')]
    record = Path(a['file']).parent / 'record.json'
    legacy = json.loads(record.read_bytes())
    for key in ('encrypted_source', 'written', 'encodings'):
        legacy.pop(key, None)
    record.write_text(json.dumps(legacy))
    assert len(edit('list')['copies']) == 2
    stale = save(a, b'early')
    first = save(a, b'latest')
    second = save(b, b'sibling')
    assert edit(*stale, reject=True)['code'] == 'changed'
    fill()
    assert edit(*first, reject=True)['code'] == 'space'
    assert edit('save', a['id'], '--output', disk/'export', reject=True)['code'] == 'space'
    assert not (disk/'export').exists()
    assert source.read_bytes() == original
    assert edit('check', a['id'])['changed'] and edit('check', b['id'])['changed']
    filler.unlink()
    with ThreadPoolExecutor(2) as pool:
        assert all(not r['changed'] for r in pool.map(apply, [first, second]))
    with zipfile.ZipFile(source) as z:
        assert z.testzip() is None and len(z.namelist()) == 3
        assert [z.read(k + '.txt') for k in ('a', 'b', 'keep')] == [b'latest', b'sibling', b'keep']
    assert all(not edit('check', c['id'])['changed'] for c in [a, b])
    print('legacy record, stale save, real ENOSPC, concurrent sibling commits and restart OK')


if not __debug__ or os.getuid() != 0 or Path('/proc/self/uid_map').read_text().split()[2:] != ['1']:
    raise RuntimeError('use unshare -Urnm')
gate = Barrier(2)
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    env = dict(os.environ, HOME=folder, XDG_STATE_HOME=folder, XDG_CONFIG_HOME=folder,
               XDG_CACHE_HOME=folder, TMPDIR=folder, XDG_RUNTIME_DIR=folder)
    disk = root/'disk'
    disk.mkdir()
    source = disk/'source.zip'
    filler = disk/'fill'
    subprocess.run(['mount', '-t', 'tmpfs', '-o', 'size=16M,mode=700', 'tmpfs', disk], check=True)
    try:
        exercise()
    finally:
        subprocess.run(['umount', disk], check=True)
