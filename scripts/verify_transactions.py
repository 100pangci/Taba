"""Native CLI acceptance for packaged Windows and Linux entry points.

A new process performs each step. Only non-sensitive step names and error codes
are printed. No external file associations, desktop, shell or RAR are needed.
"""
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile


def run(*args, error=None):
    process = subprocess.run([exe, *args, '--json'], env=env, cwd=root, timeout=40,
                             input=b'', capture_output=True)
    assert not process.stderr and process.stdout, (args[0], process.returncode)
    reply = json.loads(process.stdout)
    assert reply['schema_version'] == 1 and reply['command'] == args[0]
    code = (reply.get('error') or {}).get('code')
    assert code == error and bool(process.returncode) == bool(error), (args[0], code, error)
    if not error:
        assert reply['status'] == 'ok'
        return reply['data']


def zipped(files):
    out = io.BytesIO()
    with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED) as z:
        z.comment = b'archive comment'
        for name, data in files.items():
            z.writestr(name, data)
    return out.getvalue()


def inner_files():
    with zipfile.ZipFile(archive) as outer:
        assert outer.testzip() is None and outer.comment == b'archive comment'
        assert sorted(outer.namelist()) == ['a/inside.zip', 'b/inside.zip']
        assert outer.read('b/inside.zip') == original
        body = io.BytesIO(outer.read('a/inside.zip'))
    with zipfile.ZipFile(body) as child:
        assert child.testzip() is None and child.comment == b'archive comment'
        assert len(child.namelist()) == len(set(child.namelist()))
        return {name: child.read(name) for name in child.namelist()}


def changed(copy, data):
    document = Path(copy['file']).resolve(strict=True)
    assert document.is_relative_to(root)
    before = document.stat()
    assert len(data) == before.st_size
    temporary = document.with_suffix('.tmp')
    temporary.write_bytes(data)
    temporary.replace(document)
    os.utime(document, ns=(before.st_atime_ns, before.st_mtime_ns))
    saved = run('edit', 'check', copy['id'])
    assert saved['changed'] and saved['sha256'] == hashlib.sha256(data).hexdigest()
    return saved


def streamed():
    # No seek on the creation stream makes zipfile write data descriptors.
    class Stream(io.BytesIO):
        def seek(self, *args):
            raise io.UnsupportedOperation

    buf = Stream()
    items = {f'file-{i:04}.txt': i.to_bytes(4, 'little') for i in range(1200)}
    with zipfile.ZipFile(buf, 'w') as z:
        for name, data in items.items():
            info = zipfile.ZipInfo(name)
            if name == 'file-0567.txt':
                info.comment = b'c' * 65535  # larger than the central read window
            z.writestr(info, data)
    data = buf.getvalue()
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        offset = z.start_dir
        assert all(i.flag_bits & 8 for i in z.infolist())
    assert data[offset-16:offset-12] == b'PK\x07\x08'
    path = root/'streamed.zip'
    new = root/'addition.txt'
    new.write_bytes(b'after')
    # Both 16-byte and 12-byte descriptors are legal, including at the
    # precise boundary where the central directory starts.
    unsigned = data[:offset-16] + data[offset-12:-6] + (offset-4).to_bytes(4, 'little') + data[-2:]
    for source, start in [(data, offset), (unsigned, offset-4)]:
        corrupt = source[:start-1] + b'\xff' + source[start:]
        path.write_bytes(corrupt)
        run('update', path, new, '--plan', error='read_only')
        assert path.read_bytes() == corrupt
        path.write_bytes(source)
        run('update', path, new)
        assert path.read_bytes()[:start] == source[:start]
        with zipfile.ZipFile(path) as z:
            assert z.getinfo('file-0567.txt').comment == b'c' * 65535
            assert len(z.infolist()) == len(items) + 1
            assert {i.filename: z.read(i) for i in z.infolist()} == {**items, new.name: b'after'}
    print('ZIP header boundaries, long comments and signed/unsigned data descriptors OK')


def edits():
    args = ['edit', 'checkout', archive, *layer, '--entry', entry]
    first, other = run(*args), run(*args)
    assert first['writable'] and other['id'] != first['id']
    assert {x['id'] for x in run('edit', 'list')['copies']} == {first['id'], other['id']}
    current = changed(first, b'saved')
    before = archive.read_bytes()
    for action in ('apply', 'discard'):
        run('edit', action, first['id'], '--sha256', first['sha256'], error='changed')
    assert archive.read_bytes() == before
    if sys.platform == 'linux':
        owner = archive.stat().st_ino
        with archive.open('r+b'):
            run('edit', 'apply', first['id'], '--sha256', current['sha256'], error='conflict')
        assert archive.stat().st_ino == owner and archive.read_bytes() == before
        assert run('edit', 'check', first['id'])['sha256'] == current['sha256']
    updated = run('edit', 'apply', first['id'], '--sha256', current['sha256'])
    assert not updated['changed']
    files[entry] = b'saved'
    assert inner_files() == files

    pending = changed(other, b'later')
    before = archive.read_bytes()
    run('edit', 'apply', pending['id'], '--sha256', pending['sha256'], error='changed')
    run('edit', 'save', pending['id'], '--output', 'alternative.txt')
    assert archive.read_bytes() == before and (root/'alternative.txt').read_bytes() == b'later'
    assert Path(pending['file']).read_bytes() == b'later'
    for item in (updated, pending):
        run('edit', 'discard', item['id'], '--sha256', item['sha256'])
    assert not run('edit', 'list')['copies']
    print('Same-size atomic save, stale decisions, recovery, ZIP-in-ZIP and concurrent conflict OK')


def updates():
    path = root / 'doc.txt'
    path.write_bytes(b'replace')
    base = root / 'new'
    (base/'empty').mkdir(parents=True)
    (base/'payload').write_bytes(b'new')
    args = ['update', archive, *layer, '--at', 'a', path, base]
    before = archive.read_bytes()
    plan = run(*args, '--plan')
    assert plan['required'] > 0
    assert [x['path'] for x in plan['targets'] if x['replace_index'] is not None] == [entry]
    run(*args, error='conflict')
    assert archive.read_bytes() == before
    files.update({entry: b'replace', 'a/new/': b'', 'a/new/empty/': b'', 'a/new/payload': b'new'})
    for _ in range(2):
        run(*args, '--replace')
        assert inner_files() == files
    marked = root / 'marked.zip'
    frozen = zipped({'a/inside.zip': original, '_xmlsignatures/sig1.xml': b'marker'})
    marked.write_bytes(frozen)
    run('update', marked, *layer, path, '--plan', error='read_only')
    assert marked.read_bytes() == frozen

    seven = root / 'created.7z'
    keep = root / 'keep.txt'
    keep.write_bytes(b'untouched')
    run('create', seven, path, keep, '--format', '7z')
    path.write_bytes(b'changed')
    run('update', seven, path, base, '--replace')
    run('test', seven)
    dest = root / 'result'
    run('extract', seven, '--dest', dest)
    tree = {p.relative_to(dest).as_posix(): None if p.is_dir() else p.read_bytes()
            for p in dest.rglob('*')}
    assert tree == {'keep.txt': b'untouched', 'doc.txt': b'changed', 'new': None,
                    'new/empty': None, 'new/payload': b'new'}
    print('ZIP and 7z append/replace, duplicate avoidance, empty directories and read-only ancestor OK')
    ticket = run('edit', 'checkout', seven, '--entry', path.name)
    copy = Path(ticket['file']).resolve(strict=True)
    assert ticket['writable'] and copy.is_relative_to(root)
    for i, body in enumerate((b'', b'restored', b'')):
        copy.write_bytes(body)
        checked = run('edit', 'check', ticket['id'])
        assert checked['changed'] and checked['sha256'] == hashlib.sha256(body).hexdigest()
        saved = run('edit', 'apply', ticket['id'], '--sha256', checked['sha256'])
        assert not saved['changed'] and copy.read_bytes() == body
        run('test', seven)
        out = root / f'clear-{i}'
        run('extract', seven, '--dest', out)
        actual = {p.relative_to(out).as_posix(): None if p.is_dir() else p.read_bytes()
                  for p in out.rglob('*')}
        assert actual == {**tree, path.name: body}
    run('edit', 'discard', ticket['id'], '--sha256', saved['sha256'])
    assert not copy.exists()
    print('7z editor clear, restore and clear with retained streams and directories OK')


exe = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory(prefix='taba-accept-') as folder:
    root = Path(folder).resolve()
    env = dict(os.environ)
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'DBUS_SESSION_BUS_ADDRESS',
                'TABA_RAR', 'TABA_UI_PROBE', 'RAR'):
        env.pop(key, None)
    for key in ('HOME', 'LOCALAPPDATA', 'APPDATA', 'USERPROFILE', 'XDG_CONFIG_HOME', 'XDG_RUNTIME_DIR',
                'XDG_STATE_HOME', 'XDG_CACHE_HOME', 'TMPDIR', 'TEMP', 'TMP'):
        env[key] = str(root)
    archive = root / 'outer.zip'
    entry = 'a/doc.txt'
    files = {entry: b'hello', 'b/doc.txt': b'keep', 'a/empty/': b'',
             '刷新': b'literal', '取消': b'literal', '{name} #%/cmd.Add': b'literal'}
    original = zipped(files)
    archive.write_bytes(zipped({'a/inside.zip': original, 'b/inside.zip': original}))
    layer = ['--inner', 'a/inside.zip']
    edits()
    updates()
    streamed()
