"""Verify durable edits across fresh Taba processes. Real Vim, no user startup files."""
import hashlib
import io
import json
import os
from pathlib import Path
import stat
import subprocess as sp
import sys
import tempfile
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)


def call(*args, error=None, secret=None):
    argv = [exe, *args, '--json']
    if secret:
        argv.append('--password-stdin')
    p = sp.run(argv, env=env, cwd=root, input=secret or b'', capture_output=True, timeout=60)
    assert not p.stderr
    value = json.loads(p.stdout)
    assert value['command'] == args[0] and value['schema_version'] == 1
    if error:
        assert p.returncode and value['error']['code'] in error, value['error']
    else:
        assert p.returncode == 0, value['error']
        return value['data']


def text_zip(data):
    b = io.BytesIO()
    with zipfile.ZipFile(b, 'w') as z:
        z.writestr('a/doc.txt', data)
        z.writestr('b/doc.txt', b'do not change')
    return b.getvalue()


def vim(path, replace):
    before = path.stat()
    option = 'no' if replace else 'yes'
    sp.run(['/usr/bin/vim', '-Nu', 'NONE', '-n', '-i', 'NONE', '-es', '--cmd', 'set nomodeline',
            '-c', 'set writebackup nobackup backupskip= backupdir=. backupcopy=' + option,
            '-c', 'normal! gg0r' + ('B' if replace else 'A'), '-c', 'wq', '--', path],
           input=b'', check=True, env=env, cwd=root, timeout=10)
    after = path.stat()
    assert after.st_size == before.st_size and (after.st_ino != before.st_ino) == replace
    os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))


def edit(archive, layer):
    args = ['edit', 'checkout', archive, '--entry', 'a/doc.txt']
    if layer:
        args.extend(['--inner', 'inside.zip'])
    first = call(*args)
    second = call(*args)
    assert second['id'] != first['id']
    copy = Path(first['file'])
    assert stat.S_IMODE(copy.parent.stat().st_mode) == 0o700
    assert not first['changed'] and first['writable']
    for replace in (False, True):
        vim(copy, replace)
        latest = call('edit', 'check', first['id'])
        assert latest['changed'] and latest['sha256'] == hashlib.sha256(copy.read_bytes()).hexdigest()
        before = archive.read_bytes()
        call('edit', 'apply', first['id'], '--sha256', first['sha256'], error={'changed'})
        call('edit', 'discard', first['id'], '--sha256', first['sha256'], error={'changed'})
        assert copy.exists() and archive.read_bytes() == before
        assert first['id'] in [e['id'] for e in call('edit', 'list')['copies']]
        current = call('edit', 'apply', first['id'], '--sha256', latest['sha256'])
        assert not current['changed'] and copy.exists()
        with zipfile.ZipFile(archive) as outer:
            assert outer.testzip() is None
            contents = outer.read('inside.zip') if layer else archive.read_bytes()
        with zipfile.ZipFile(io.BytesIO(contents)) as inner:
            assert inner.namelist() == ['a/doc.txt', 'b/doc.txt']
            assert inner.read('a/doc.txt') == (b'Bello\n' if replace else b'Aello\n')
            assert inner.read('b/doc.txt') == b'do not change'
    before = archive.read_bytes()
    vim(Path(second['file']), False)
    pending = call('edit', 'check', second['id'])
    call('edit', 'apply', pending['id'], '--sha256', pending['sha256'], error={'changed'})
    assert archive.read_bytes() == before
    for data in (current, pending):
        call('edit', 'discard', data['id'], '--sha256', data['sha256'])
        assert not Path(data['file']).parent.exists()


with tempfile.TemporaryDirectory(prefix='taba-editor-') as work:
    root = Path(work)
    env = dict(os.environ, HOME=work, XDG_STATE_HOME=work, XDG_RUNTIME_DIR=work, TMPDIR=work,
               XDG_CONFIG_HOME=work, XDG_CACHE_HOME=work, XDG_DATA_HOME=work)
    for key in ('VIMINIT', 'EXINIT', 'RAR', 'DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS'):
        env.pop(key, None)
    plain = root / 'inside.zip'
    plain.write_bytes(text_zip(b'hello\n'))
    nested = root / 'outer.zip'
    call('create', nested, plain)
    edit(plain, False)
    edit(nested, True)
    print('Vim in-place and replacement, same size and timestamp, ZIP and ZIP → ZIP, rebase and concurrent refusal OK')
    old = call('edit', 'checkout', plain, '--entry', 'a/doc.txt')
    disk = Path(old['file'])
    disk.write_bytes(b'edited')
    plain.write_bytes(text_zip(b'outside'))
    latest = call('edit', 'check', old['id'])
    call('edit', 'apply', old['id'], '--sha256', latest['sha256'], error={'changed'})
    assert plain.read_bytes() != b'edited' and disk.read_bytes() == b'edited'
    with zipfile.ZipFile(plain) as z:
        assert z.read('a/doc.txt') == b'outside'
    wrapper = root / 'readonly.rar'
    sp.run(['rar', 'a', '-cfg-', '-idq', '-ep', wrapper, plain], cwd=root, env=env, input=b'', check=True)
    before = wrapper.read_bytes()
    copy = call('edit', 'checkout', wrapper, '--inner', 'inside.zip', '--entry', 'a/doc.txt')
    assert not copy['writable']
    Path(copy['file']).write_bytes(b'exported')
    state = call('edit', 'check', copy['id'])
    call('edit', 'apply', state['id'], '--sha256', state['sha256'], error={'read_only'})
    target = root / 'separate.txt'
    call('edit', 'save', state['id'], '--output', target)
    call('edit', 'save', state['id'], '--output', target, error={'conflict'})
    assert target.read_bytes() == b'exported' and wrapper.read_bytes() == before
    print('external archive change, RAR → ZIP read-only fallback and repeated save-as refusal OK')
    locked = root / 'locked.7z'
    secret = os.urandom(16).hex().encode() + b'\n'
    call('create', locked, target, '--encrypt-names', secret=secret)
    secure = call('edit', 'checkout', locked, '--entry', target.name, secret=secret)
    assert not secure['writable']
    assert secret.strip() not in (Path(secure['file']).parent / 'record.json').read_bytes()
    other = Path(secure['file']).with_name('backup')
    other.write_bytes(b'not owned')
    call('edit', 'discard', secure['id'], '--sha256', secure['sha256'], error={'conflict'})
    assert other.read_bytes() == b'not owned' and Path(secure['file']).exists()
    disk.rename(root / 'previous.txt')
    disk.symlink_to(target)
    call('edit', 'check', old['id'], error={'unsafe_path', 'changed'})
    assert target.read_bytes() == b'exported'
    print('no password retained, foreign backup preserved, replaced link rejected OK')
