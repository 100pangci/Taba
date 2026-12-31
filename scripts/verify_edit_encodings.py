"""Exercise independent edits through a packaged CLI, with zipfile as the oracle."""
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile


def pack(items):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w', zipfile.ZIP_DEFLATED) as z:
        z.comment = b'keep archive comment'
        for name, body in items.items():
            z.writestr(name, body)
    return buf.getvalue()


def legacy(raw):
    marker = b'X' * (len(raw) - 4) + b'.txt'
    data = pack({marker.decode(): b'start', 'other.txt': b'untouched'})
    assert data.count(marker) == 2
    return data.replace(marker, raw)


def read(data):
    # zipfile uses cp437 for unflagged names. Round-trip the actual bytes
    # and independently verify the local name, CRC, flags and extra fields.
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        assert z.testzip() is None and z.comment == b'keep archive comment'
        files = {}
        for item in z.infolist():
            name = item.filename.encode('cp437')
            pos = item.header_offset
            assert not (item.flag_bits & 0x800) and not item.extra
            assert not (data[pos + 7] & 8) and data[pos + 28:pos + 30] == bytes(2)
            assert data[pos + 30:pos + 30 + len(name)] == name
            assert name not in files
            files[name] = z.read(item)
        return files


def exercise(exe, root, ascii_only, order, *, folders=False):
    env = dict(os.environ)
    for key in ('HOME', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA', 'XDG_STATE_HOME',
                'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'TMPDIR', 'TEMP', 'TMP'):
        env[key] = str(root)
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', 'TABA_UI_PROBE'):
        env.pop(key, None)

    def edit(*args, error=None):
        process = subprocess.run([exe, 'edit', *args, '--json'], env=env, cwd=root,
                                 input=b'', capture_output=True, timeout=40)
        assert not process.stderr and process.stdout, (args[0], process.returncode)
        reply = json.loads(process.stdout)
        assert reply['command'] == 'edit' and reply['schema_version'] == 1
        code = (reply.get('error') or {}).get('code')
        assert code == error and bool(process.returncode) == bool(error), (args[0], code, error)
        if not error:
            assert reply['status'] == 'ok'
            return reply['data']

    names = {'A': '中文.txt', 'B': '日本.txt'} if not ascii_only else dict.fromkeys('AB', 'file.txt')
    enc = {'A': 'gbk', 'B': 'cp932'}
    raw = {k: names[k].encode(enc[k]) for k in names}
    members = {k: k.lower() + '.zip' for k in names}
    source = root / 'mix.zip'
    if folders:
        names = {'A': 'left/file.txt', 'B': 'right/file.txt'}
        raw = {k: name.encode() for k, name in names.items()}
        enc = dict.fromkeys(names) if order == 'ABA' else {'A': 'gbk', 'B': 'cp936'}
        source.write_bytes(pack({**{name: b'start' for name in names.values()}, 'keep': b'outer'}))
    else:
        source.write_bytes(pack({**{members[k]: legacy(raw[k]) for k in names}, 'keep': b'outer'}))
    expected = dict.fromkeys(names, b'start')

    def verify():
        outer = read(source.read_bytes())
        if folders:
            assert outer == {**{raw[k]: expected[k] for k in names}, b'keep': b'outer'}
            return
        assert set(outer) == {b'a.zip', b'b.zip', b'keep'} and outer[b'keep'] == b'outer'
        for k in names:
            assert read(outer[members[k].encode()]) == {raw[k]: expected[k], b'other.txt': b'untouched'}

    def checkout(k, codec):
        inner = [] if folders else ['--inner', members[k]]
        encoding = ['--encoding', codec] if codec else []
        ticket = edit('checkout', source, *inner, '--entry', names[k], *encoding)
        assert ticket['writable'] and Path(ticket['file']).resolve(strict=True).is_relative_to(root)
        assert Path(ticket['file']).read_bytes() == expected[k]
        return ticket

    def save(ticket, body, error=None):
        path = Path(ticket['file'])
        path.write_bytes(body)
        checked = edit('check', ticket['id'])
        assert checked['changed'] and checked['sha256'] == hashlib.sha256(body).hexdigest()
        before = source.read_bytes()
        try:
            result = edit('apply', ticket['id'], '--sha256', checked['sha256'], error=error)
        except AssertionError:
            assert path.read_bytes() == body and source.read_bytes() == before
            print('apply refused, copy and source intact')
            raise
        assert path.read_bytes() == body
        if error:
            assert source.read_bytes() == before
            edit('save', ticket['id'], '--output', 'saved.txt')
            assert (root / 'saved.txt').read_bytes() == body
        else:
            assert not result['changed'] and result['sha256'] == checked['sha256']

    verify()
    tickets = {k: checkout(k, enc[k]) for k in names}
    duplicate = checkout('A', 'cp936')
    for i, k in enumerate(order):
        body = f'{k}-{i}'.encode()
        try:
            save(tickets[k], body)
        except AssertionError as exc:
            raise AssertionError(f'step {i+1} {k}: {exc}') from exc
        expected[k] = body
        verify()
    save(duplicate, b'do not lose', error='changed')
    verify()


if __name__ == '__main__':
    executable = Path(sys.argv[1]).resolve(strict=True)
    failed = 0
    for ascii_names in (False, True):
        for sequence in ('ABA', 'BAB'):
            print('ASCII' if ascii_names else 'GBK/CP932', sequence, flush=True)
            with tempfile.TemporaryDirectory(prefix='taba-mixed-') as folder:
                try:
                    exercise(executable, Path(folder).resolve(), ascii_names, sequence)
                except AssertionError as exc:
                    print('FAIL', exc)
                    failed += 1
                else:
                    print('OK, independent readback and same-member conflict/export')
    for sequence, view in [('ABA', 'default'), ('BAB', 'gbk/cp936')]:
        print('Same basename in separate directories', view, sequence, flush=True)
        with tempfile.TemporaryDirectory(prefix='taba-folders-') as folder:
            exercise(executable, Path(folder).resolve(), True, sequence, folders=True)
            print('OK, unmodified sibling name and independent content')
    if failed:
        raise SystemExit(f'{failed} edit sequences failed')
