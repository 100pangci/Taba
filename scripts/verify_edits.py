"""Verify durable edits across fresh Taba processes. Real Vim, no user startup files."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
import os
from pathlib import Path
import signal
import stat
import subprocess as sp
from threading import Barrier
import time
import tempfile
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument('exe', type=Path)
parser.add_argument('--faults', action='store_true')
parser.add_argument('--concurrent', type=int, default=0, metavar='ROUNDS',
                    help='race four independent processes on each of ZIP and 7z, verify with system 7z')
options = parser.parse_args()
if not __debug__ or options.concurrent < 0:
    parser.error('assertions and non-negative rounds required')
exe = options.exe.resolve(strict=True)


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


def concurrent_apply(kind, rounds):
    # Each process edits its own checkout of the very same source version.
    # An unsuccessful writer must keep a pending copy that can still be exported.
    source = root / ('simultaneous.' + kind)
    payload = root / 'draft.txt'
    sibling = root / 'unchanged.bin'
    sibling.write_bytes(os.urandom(60_000))
    payload.write_bytes(b'initial')
    call('create', source, payload, sibling)
    gate = Barrier(4)

    def submit(copy):
        gate.wait(timeout=10)
        result = sp.run([exe, 'edit', 'apply', copy['id'], '--sha256', copy['sha256'], '--json'],
                        env=env, cwd=root, input=b'', capture_output=True, timeout=60)
        reply = json.loads(result.stdout)
        assert not result.stderr and reply['command'] == 'edit' and reply['schema_version'] == 1
        if result.returncode:
            code = reply['error']['code']
            assert code in ('conflict', 'changed'), code
            return False
        assert reply['status'] == 'ok' and not reply['data']['changed']
        return True

    with ThreadPoolExecutor(gate.parties) as pool:
        for n in range(rounds):
            values = [f'{n:06}{i}'.encode() for i in range(gate.parties)]
            copies = []
            for data in values:
                copy = call('edit', 'checkout', source, '--entry', payload.name)
                Path(copy['file']).write_bytes(data)
                state = call('edit', 'check', copy['id'])
                assert state['changed'] and state['sha256'] == hashlib.sha256(data).hexdigest()
                copies.append(state)
            published = list(pool.map(submit, copies))
            assert sum(published) == 1, (kind, n, published)
            with tempfile.TemporaryDirectory(dir=root) as temp:
                sp.run(['7z', 'x', '-y', '-o' + temp, source], env=env, cwd=root, input=b'',
                       capture_output=True, timeout=60, check=True)
                assert {p.name: p.read_bytes() for p in Path(temp).iterdir()} == {
                    payload.name: values[published.index(True)], sibling.name: sibling.read_bytes()}
                for i, state in enumerate(copies):
                    current = call('edit', 'check', state['id'])
                    assert current['changed'] != published[i] and current['sha256'] == state['sha256']
                    if not published[i]:
                        exported = Path(temp) / f'export-{i}.txt'
                        call('edit', 'save', state['id'], '--output', exported)
                        assert exported.read_bytes() == values[i]
                    call('edit', 'discard', state['id'], '--sha256', state['sha256'])
            assert not list(root.glob('.taba-*'))
    print('verified concurrent publication, independent readback and pending exports', kind, rounds)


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


def sibling_edits(kind):
    archive = root / ('siblings.' + kind)
    files = [root / 'a.txt', root / 'b.txt', root / 'untouched.bin']
    for p in files:
        p.write_bytes(b'hello\n')
    call('create', archive, *files)
    a, b = [call('edit', 'checkout', archive, '--entry', p.name) for p in files[:2]]

    def submit(copy):
        state = call('edit', 'check', copy['id'])
        assert state['changed']
        if gate:
            gate.wait(timeout=10)
        result = call('edit', 'apply', copy['id'], '--sha256', state['sha256'])
        assert not result['changed']

    def verify():
        sp.run(['7z', 't', archive], cwd=root, env=env, input=b'', capture_output=True, check=True, timeout=30)
        with tempfile.TemporaryDirectory(dir=root) as out:
            sp.run(['7z', 'x', '-o' + out, archive], cwd=root, env=env, input=b'',
                   capture_output=True, check=True, timeout=30)
            assert {p.name: p.read_bytes() for p in Path(out).iterdir()} == {
                'a.txt': Path(a['file']).read_bytes(), 'b.txt': Path(b['file']).read_bytes(),
                'untouched.bin': b'hello\n'}

    gate = None
    for item, replace in ((a, False), (b, False), (a, True)):
        vim(Path(item['file']), replace)
        submit(item)
        verify()
    gate = Barrier(2)
    for item in (a, b):
        Path(item['file']).write_bytes(item['id'].encode())
    with ThreadPoolExecutor(2) as pool:
        list(pool.map(submit, (a, b)))
    verify()
    for item in (a, b):
        state = call('edit', 'check', item['id'])
        call('edit', 'discard', item['id'], '--sha256', state['sha256'])
    print('Vim A/B/A, two parallel sibling writers and independent 7z extraction OK', kind)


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


def retry_after_rollback(archive):
    original = archive.read_bytes()
    state = call('edit', 'checkout', archive, '--entry', 'a/doc.txt')
    document = Path(state['file'])
    document.write_bytes(b'retry this save')
    current = call('edit', 'check', state['id'])
    args = ('edit', 'apply', current['id'], '--sha256', current['sha256'])
    identity = archive.stat().st_ino
    with archive.open('r+b'):
        call(*args, error={'changed', 'conflict'})
    assert archive.stat().st_ino == identity and archive.read_bytes() == original
    assert current['sha256'] == call('edit', 'check', state['id'])['sha256']
    assert document.read_bytes() == b'retry this save'
    if options.faults:
        log = root / 'rollback'
        process = sp.run(['strace', '-qq', '-o', log, '-e', 'trace=renameat2',
                          '-e', 'inject=renameat2:error=EACCES:when=2', exe, *args, '--json'],
                         env=env, cwd=root, input=b'', capture_output=True, timeout=15)
        assert process.returncode and not process.stderr and b'(INJECTED)' in log.read_bytes()
        assert json.loads(process.stdout)['error']['code'] == 'permission'
        assert archive.stat().st_ino == identity and archive.read_bytes() == original
        assert call('edit', 'check', state['id'])['sha256'] == current['sha256']
    applied = call(*args)
    assert not applied['changed']
    with zipfile.ZipFile(archive) as inner:
        assert inner.testzip() is None and inner.namelist().count('a/doc.txt') == 1
        assert inner.read('a/doc.txt') == b'retry this save'
    call('edit', 'discard', applied['id'], '--sha256', applied['sha256'])
    # A different process changing only ctime has no rollback proof.
    state = call('edit', 'checkout', archive, '--entry', 'a/doc.txt')
    Path(state['file']).write_bytes(b'not approved yet')
    latest = call('edit', 'check', state['id'])
    version = archive.stat()
    before = archive.read_bytes()
    time.sleep(.01)
    os.utime(archive, ns=(version.st_atime_ns, version.st_mtime_ns))
    assert archive.stat().st_ctime_ns != version.st_ctime_ns
    call('edit', 'apply', state['id'], '--sha256', latest['sha256'], error={'changed'})
    assert archive.read_bytes() == before and Path(state['file']).read_bytes() == b'not approved yet'
    call('edit', 'discard', state['id'], '--sha256', latest['sha256'])
    print('Retry after verified rollback only, external metadata-only change rejected OK')


def discard_race(archive, delayed):
    state = call('edit', 'checkout', archive, '--entry', 'a/doc.txt')
    document = Path(state['file'])
    newer = root / 'new-save'
    newer.write_bytes(b'last unsaved edit')
    lock = document.with_name('record.json.lock')
    assert not lock.exists()
    trace = root / 'delay'
    with sp.Popen(['strace', '-qq', '-T', '-o', trace, '-e', 'trace=' + delayed,
                   '-e', f'inject={delayed}:delay_enter=1100ms:when=1',
                   exe, 'edit', 'discard', state['id'], '--sha256', state['sha256'], '--json'],
                  env=env, cwd=root, stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.PIPE) as p:
        deadline = time.monotonic() + 15
        while not lock.exists() and document.parent.exists():
            assert p.poll() is None and time.monotonic() < deadline
            time.sleep(.001)
        time.sleep(.10)
        try:
            newer.replace(document)
        except FileNotFoundError:
            # The entire directory already left the editor's namespace.
            # An editor's temporary save must still exist at the caller.
            assert delayed == 'unlinkat' and not document.parent.exists()
        out, err = p.communicate(timeout=10)
        assert not err and b'(DELAYED)' in trace.read_bytes()
        if delayed == 'unlinkat':
            assert newer.exists() and newer.read_bytes() == b'last unsaved edit', 'unseen edit discarded'
            assert not p.returncode and not document.parent.exists()
        else:
            assert p.returncode and json.loads(out)['error']['code'] in ('changed', 'conflict')
            assert document.read_bytes() == b'last unsaved edit'
            pending = call('edit', 'check', state['id'])
            assert pending['changed'] and pending['file'] == str(document)
            call('edit', 'discard', state['id'], '--sha256', pending['sha256'])
    print('discard with concurrent editor replacement during', delayed, 'preserves the new bytes')


def readonly_preflight():
    opaque = root / 'opaque.zip'
    with zipfile.ZipFile(opaque, 'w') as z:
        info = zipfile.ZipInfo('a/doc.txt')
        info.extra = b'\x37\x13\x02\x00ab'
        z.writestr(info, b'member')
    ancestor = root / 'ancestor.zip'
    with zipfile.ZipFile(ancestor, 'w') as z:
        info.filename = 'inside.zip'
        z.writestr(info, text_zip(b'inner'))
    shared = root / 'shared.zip'
    shared.write_bytes(text_zip(b'shared'))
    (root / 'link.zip').hardlink_to(shared)
    signed = root / 'signed.zip'
    with zipfile.ZipFile(signed, 'w') as z:
        z.writestr('_xmlsignatures/sig1.xml', b'test data')
        z.writestr('a/doc.txt', b'doc')
    for archive in (opaque, ancestor, shared, signed):
        original = archive.read_bytes()
        inner = ['--inner', 'inside.zip'] if archive == ancestor else []
        state = call('edit', 'checkout', archive, *inner, '--entry', 'a/doc.txt')
        assert not state['writable'], (archive.name, 'incorrectly offered write-back')
        Path(state['file']).write_bytes(b'changes')
        state = call('edit', 'check', state['id'])
        call('edit', 'apply', state['id'], '--sha256', state['sha256'], error={'read_only'})
        destination = archive.with_suffix('.txt')
        call('edit', 'save', state['id'], '--output', destination)
        assert archive.read_bytes() == original and destination.read_bytes() == b'changes'
        call('edit', 'discard', state['id'], '--sha256', state['sha256'])
    print('unknown ZIP extra on leaf and ancestor, multiple links and signed package read-only at checkout OK')


def failed_checkout(archive):
    before = call('edit', 'list')
    trace = root / 'early-write'
    for i in (1, 2, 3):
        p = sp.run(['strace', '-qq', '-o', trace, '-e', 'trace=renameat2',
                    '-e', f'inject=renameat2:error=ENOSPC:when={i}', exe,
                    'edit', 'checkout', archive, '--entry', 'a/doc.txt', '--json'],
                   env=env, cwd=root, input=b'', capture_output=True, timeout=10)
        assert b'(INJECTED)' in trace.read_bytes()
        assert p.returncode and not p.stderr and json.loads(p.stdout)['error']['code'] == 'space'
        assert before == call('edit', 'list')
        assert not list((root / 'taba' / 'edits').glob('.taba-*'))
    print('failed checkout at each rename leaves no partial document or damaged manifest')


def interrupted_publish(position):
    # Hold the traced child immediately *after* the outer exchange, then
    # after the second rename which labels the backup. Kill only this group.
    folder = root / f'publish-{position}'
    folder.mkdir()
    archive = folder / 'outer.zip'
    body = text_zip(b'before')
    with zipfile.ZipFile(archive, 'w') as z:
        z.writestr('inside.zip', body)
        z.writestr('untouched.zip', body)
    original = archive.read_bytes()
    inode = archive.stat().st_ino
    state = call('edit', 'checkout', archive, '--inner', 'inside.zip', '--entry', 'a/doc.txt')
    document = Path(state['file'])
    document.write_bytes(b'edited')
    state = call('edit', 'check', state['id'])
    args = ['edit', 'apply', state['id'], '--sha256', state['sha256']]
    name = 'updated-0.zip' if position == 1 else 'restore.archive'
    if position == 0:
        # Stop before the first exchange. strace must suppress the syscall,
        # not send the signal after a successful replacement.
        trace = folder / 'before'
        killed = sp.run(['strace', '-qq', '--kill-on-exit', '-o', trace,
                         '-e', 'trace=renameat2', '-e', 'inject=renameat2:error=EINTR:signal=SIGKILL:when=1',
                         exe, *args, '--json'], env=env, cwd=root, input=b'',
                        capture_output=True, timeout=20)
        assert killed.returncode == -signal.SIGKILL and 'RENAME_EXCHANGE' in trace.read_text()
        for _ in range(2):
            assert archive.stat().st_ino == inode and archive.read_bytes() == original
            assert document.read_bytes() == b'edited'
            assert state['id'] in [item['id'] for item in call('edit', 'list')['copies']]
            assert call('edit', 'check', state['id'])['sha256'] == state['sha256']
        assert not call(*args)['changed']
        with zipfile.ZipFile(archive) as z:
            assert z.testzip() is None and z.read('untouched.zip') == body
            with zipfile.ZipFile(io.BytesIO(z.read('inside.zip'))) as child:
                assert child.testzip() is None and child.read('a/doc.txt') == b'edited'
                assert child.read('b/doc.txt') == b'do not change'
        print('SIGKILL before outer exchange, two restarts and retry verified')
        return
    with sp.Popen(['strace', '-qq', '--kill-on-exit', '-T', '-o', folder / 'publish',
                   '-e', 'trace=renameat2', '-e', f'inject=renameat2:delay_exit=3000ms:when={position}',
                   exe, *args, '--json'], start_new_session=True, env=env, cwd=root,
                  stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.PIPE) as p:
        try:
            deadline = time.monotonic() + 12
            while True:
                assert p.poll() is None and time.monotonic() < deadline
                if archive.stat().st_ino != inode:
                    paths = list(folder.glob('.taba-*/' + name))
                    if paths and paths[0].stat().st_ino == inode:
                        backup, = paths
                        break
                time.sleep(.002)
        finally:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGKILL)
            p.communicate(timeout=5)
    assert p.returncode == -signal.SIGKILL
    assert backup.read_bytes() == original and backup.stat().st_ino == inode
    assert stat.S_IMODE(backup.parent.stat().st_mode) == 0o700
    notice = (backup.parent / 'Taba 暂存说明.txt').read_text()
    assert notice.count('updated-0') == 2 and archive.name not in notice
    published = archive.read_bytes()
    with zipfile.ZipFile(archive) as z:
        assert z.testzip() is None and z.namelist() == ['inside.zip', 'untouched.zip']
        assert z.read('untouched.zip') == body
        with zipfile.ZipFile(io.BytesIO(z.read('inside.zip'))) as child:
            assert child.testzip() is None and child.namelist() == ['a/doc.txt', 'b/doc.txt']
            assert child.read('a/doc.txt') == b'edited' and child.read('b/doc.txt') == b'do not change'
    for _ in range(2):
        assert state['id'] in [e['id'] for e in call('edit', 'list')['copies']]
        pending = call('edit', 'check', state['id'])
        assert pending['changed'] and pending['sha256'] == state['sha256']
        call(*args, error={'changed'})
        assert backup.read_bytes() == original and archive.read_bytes() == published
    # The previous record cannot authorize a second publication. The
    # document remains usable even after a later editor save.
    call(*args, error={'changed'})
    document.write_bytes(b'saved after restart')
    exported = folder / 'export.txt'
    call('edit', 'save', state['id'], '--output', exported)
    assert exported.read_bytes() == document.read_bytes() == b'saved after restart'
    call('test', archive, '--inner', 'inside.zip')
    assert backup.read_bytes() == original and archive.read_bytes() == published
    current = call('edit', 'check', state['id'])
    call('edit', 'discard', state['id'], '--sha256', current['sha256'])
    assert not document.parent.exists() and backup.read_bytes() == original
    print('SIGKILL after outer rename', position, 'both versions, document and export verified')


def interrupted_discard(archive):
    state = call('edit', 'checkout', archive, '--entry', 'a/doc.txt')
    document = Path(state['file'])
    document.write_bytes(b'only saved here')
    state = call('edit', 'check', state['id'])
    parent = document.parent.parent
    before = set(parent.glob('doc-*'))
    with sp.Popen(['strace', '-qq', '--kill-on-exit', '-T', '-o', root / 'delay-kill',
                   '-e', 'trace=unlinkat', '-e', 'inject=unlinkat:delay_enter=2300ms:when=1',
                   exe, 'edit', 'discard', state['id'], '--sha256', state['sha256'], '--json'],
                  start_new_session=True, env=env, cwd=root, stdin=sp.DEVNULL,
                  stdout=sp.PIPE, stderr=sp.PIPE) as p:
        try:
            deadline = time.monotonic() + 12
            while document.parent.exists():
                assert p.poll() is None and time.monotonic() < deadline
                time.sleep(.002)
            (moved,) = set(parent.glob('doc-*')) - before
            assert (moved / 'record.json').is_file()
            assert (moved / document.name).read_bytes() == b'only saved here'
        finally:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGKILL)
            p.communicate(timeout=5)
    assert p.returncode == -signal.SIGKILL
    for _ in range(2):
        assert moved.name in [e['id'] for e in call('edit', 'list')['copies']]
        pending = call('edit', 'check', moved.name)
        assert pending['changed'] and state['sha256'] == pending['sha256']
    assert Path(pending['file']).read_bytes() == b'only saved here'
    call('edit', 'discard', moved.name, '--sha256', pending['sha256'])
    assert not moved.exists()
    print('SIGKILL during discard, recoverable ID and verified retry OK')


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
    if options.concurrent:
        for fmt in ('zip', '7z'):
            sibling_edits(fmt)
            concurrent_apply(fmt, options.concurrent)
    retry_after_rollback(plain)
    if options.faults:
        for delay in ('unlinkat', 'renameat2'):
            discard_race(plain, delay)
        for position in (0, 1, 2):
            interrupted_publish(position)
        interrupted_discard(plain)
        failed_checkout(plain)
    print('Vim in-place and replacement, same size and timestamp, ZIP and ZIP → ZIP, rebase and concurrent refusal OK')
    readonly_preflight()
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
    manifest = (Path(secure['file']).parent / 'record.json').read_bytes()
    assert secret.strip() not in manifest
    assert json.loads(manifest)['encrypted_source'] is True
    assert not call('edit', 'check', secure['id'])['changed']
    other = Path(secure['file']).with_name('backup')
    other.write_bytes(b'not owned')
    call('edit', 'discard', secure['id'], '--sha256', secure['sha256'], error={'conflict'})
    assert other.read_bytes() == b'not owned' and Path(secure['file']).exists()
    disk.rename(root / 'previous.txt')
    disk.symlink_to(target)
    call('edit', 'check', old['id'], error={'unsafe_path', 'changed'})
    assert target.read_bytes() == b'exported'
    print('no password retained, foreign backup preserved, replaced link rejected OK')
