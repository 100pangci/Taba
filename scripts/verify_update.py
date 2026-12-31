"""Linux CLI integration. Touch only a private, synthetic corpus.
--faults uses strace injection on its own direct child, never a running user process.
"""
import argparse
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import signal
import stat
import struct
import subprocess as sp
import tempfile
import time
import warnings
import zipfile


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def run(*args, error=None, prefix=(), data=b''):
    p = sp.run([*prefix, exe, *args, '--json'], cwd=root, env=env, input=data,
               capture_output=True, timeout=90)
    assert not p.stderr and p.stdout, p.returncode
    doc = json.loads(p.stdout)
    assert doc['command'] == args[0] and doc['schema_version'] == 1
    if error:
        assert p.returncode and doc['error']['code'] in error, (p.returncode, doc['error'])
        return doc['error']['code']
    assert not p.returncode and not doc['error'], doc['error']
    return doc['data']


def seven(*args, read=False):
    return sp.run(['7z', *args], cwd=root, env=env, input=b'', check=True,
                  stdout=sp.PIPE if read else sp.DEVNULL, timeout=60).stdout


def archive(files):
    out = io.BytesIO()
    with zipfile.ZipFile(out, 'w') as z:
        z.comment = b'preserve \x00binary comment'
        for name, data in files:
            info = zipfile.ZipInfo(name, (2021, 4, 5, 6, 7, 8))
            info.comment = b'\xffnote'
            info.extra = struct.pack('<HHBI', 0x5455, 5, 1, 1617602828)
            info.external_attr = (0o40750 if name.endswith('/') else 0o100640) << 16
            z.writestr(info, data, zipfile.ZIP_DEFLATED if data else zipfile.ZIP_STORED)
    return out.getvalue()


def metadata(data):
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        assert z.testzip() is None
        return (z.comment, {i.filename: (i.date_time, i.external_attr, i.extra, i.comment,
                                        i.flag_bits & 0x800) for i in z.infolist()})


def raw_record(data, name):
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        start = z.getinfo(name).header_offset
        end = min([i.header_offset for i in z.infolist() if i.header_offset > start] + [z.start_dir])
        return data[start:end]


def exercise():
    base = root / 'base.zip'
    doc = root / 'doc.txt'
    doc.write_bytes(b'edited content\n' * 125)
    new = root / 'new'
    (new / 'empty').mkdir(parents=True)
    (new / 'file').write_bytes(b'added')
    files = [('a/doc.txt', b'OLD'), ('b/doc.txt', b'unchanged' * 100),
             ('a/empty/', b''), ('a/刷新#%{}.txt', b'other')]
    original = archive(files)
    base.write_bytes(original)
    base.chmod(0o640)
    args = ['update', base, '--at', 'a', doc, new]
    plan = run(*args, '--plan')
    assert plan['required'] > 0 and [t['path'] for t in plan['targets']
                                     if t['replace_index'] is not None] == ['a/doc.txt']
    run(*args, error={'conflict'})
    assert base.read_bytes() == original
    for _ in range(2):
        run(*args, '--replace')
        assert stat.S_IMODE(base.stat().st_mode) == 0o640
        seven('t', base)
        updated = base.read_bytes()
        with zipfile.ZipFile(base) as z:
            assert len(z.namelist()) == len(set(z.namelist())) == 7
            assert z.read('a/doc.txt') == doc.read_bytes()
            assert z.read('b/doc.txt') == files[1][1]
            assert z.read('a/new/file') == b'added'
            assert z.getinfo('a/new/empty/').is_dir()
        comment, before = metadata(original)
        after_comment, after = metadata(updated)
        assert comment == after_comment
        assert all(before[name] == after[name] for name in before)
        for name, _ in files[1:]:
            assert raw_record(original, name) == raw_record(updated, name)
    print('ZIP raw records, comments, extra fields, attributes, directory merge, retry OK')
    chain = root / 'chain.zip'
    chain.write_bytes(archive([('left/file.zip', original), ('right/file.zip', original)]))
    run('update', chain, '--inner', 'left/file.zip', '--at', 'a', doc, '--replace')
    with zipfile.ZipFile(chain) as z:
        assert z.read('right/file.zip') == original
        with zipfile.ZipFile(io.BytesIO(z.read('left/file.zip'))) as inner:
            assert inner.read('a/doc.txt') == doc.read_bytes()
            assert inner.read('b/doc.txt') == files[1][1]
    base.write_bytes(original)
    non_solid = root / 'work.7z'
    seven('a', '-ms=off', non_solid, base, doc)
    doc.write_bytes(b'next save')
    run('update', non_solid, '--inner', 'base.zip', '--at', 'a', doc, '--replace')
    with zipfile.ZipFile(io.BytesIO(seven('x', '-so', non_solid, 'base.zip', read=True))) as z:
        assert z.read('a/doc.txt') == doc.read_bytes()
    seven('t', non_solid)
    run('update', non_solid, doc, new, '--replace')
    assert seven('x', '-so', non_solid, 'doc.txt', read=True) == doc.read_bytes()
    assert seven('x', '-so', non_solid, 'new/file', read=True) == b'added'
    print('ZIP → ZIP, non-solid 7z → ZIP, 7z add and replace with independent readback OK')
    solid = root / 'solid.7z'
    seven('a', '-ms=on', solid, base, doc)
    locked = root / 'private.zip'
    run('create', locked, doc, '--password-stdin', data=os.urandom(16).hex().encode()+b'\n')
    rar = root / 'readonly.rar'
    sp.run(['rar', 'a', '-cfg-', '-idq', '-ep', rar, base], env=env, cwd=root, check=True,
           timeout=60, input=b'')
    package = root / 'renamed.zip'
    package.write_bytes(archive([('META-INF/TEST.SF', b'sig'), ('doc.txt', b'preserve')]))
    duplicate = root / 'dup.zip'
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', UserWarning)
        duplicate.write_bytes(archive([('doc.txt', b'1'), ('doc.txt', b'2')]))
    for path, inner, error in [(rar, ['--inner', base.name], 'read_only'),
                               (solid, [], 'read_only'), (locked, [], 'read_only'),
                               (package, [], 'read_only'), (duplicate, [], 'ambiguous')]:
        before = digest(path)
        run('update', path, *inner, doc, '--replace', error={error})
        assert digest(path) == before
    base.chmod(0o400)
    run(*args, '--replace', error={'read_only'})
    base.chmod(0o640)
    os.link(base, root / 'alias.zip')
    run(*args, '--replace', error={'read_only'})
    assert base.read_bytes() == original
    print('RAR outer, solid, encrypted, signed, duplicate, read-only, hard link refusals OK')


def wait_exchange(process, pinned, base, inode, swapped):
    # Do not briefly lock our input while waiting. Even a shared probe can
    # win against a nonblocking exclusive writer and abort the transaction.
    info = os.fstat(pinned.fileno())
    assert info.st_ino == inode
    key = f"{os.major(info.st_dev):02x}:{os.minor(info.st_dev):02x}:{inode}"
    deadline = time.monotonic() + 20
    while True:
        assert process.poll() is None and time.monotonic() < deadline
        with open('/proc/locks', encoding='ascii') as locks:
            if any(len(fields) >= 6 and fields[1:4] == ['FLOCK', 'ADVISORY', 'WRITE']
                   and fields[5] == key for fields in map(str.split, locks)):
                break
        time.sleep(.006)
    time.sleep(.12)
    assert process.poll() is None, 'the process must still be in its final exchange'
    assert (base.stat().st_ino != inode) == swapped


def final_window(base, original, edit, args):
    # Delay a syscall in our own CLI child. In-place edits can restore both
    # size and mtime. EXCHANGE also changes ctime on both files.
    external = archive([('data', b'new')])
    assert len(external) == len(original) and external != original
    before = digest(edit)
    for case in ('metadata', 'write', 'replace', 'chmod', 'open-descriptor', 'both'):
        prior = base.stat()
        expected_ino = prior.st_ino
        swap_first = case in ('open-descriptor', 'both')
        when = 2 if swap_first else 1
        # A writer present at preflight fails immediately. Pin the original
        # as a reader and start writing only inside the delayed syscall,
        # including through a descriptor to the already displaced inode.
        with base.open('rb') as other:
            with sp.Popen(['strace', '-qq', '-o', os.devnull, '-e',
                           f'inject=renameat2:delay_enter=1300ms:when={when}',
                           exe, *args, '--json'], cwd=root, env=env, stdin=sp.DEVNULL,
                          stderr=sp.PIPE, stdout=sp.PIPE) as p:
                wait_exchange(p, other, base, prior.st_ino, swap_first)
                if case == 'replace':
                    replacement = root / 'replacement'
                    replacement.write_bytes(external)
                    expected_ino = replacement.stat().st_ino
                    replacement.replace(base)
                elif case == 'metadata':
                    os.setxattr(other.fileno(), 'user.important', b'keep')
                elif case == 'chmod':
                    os.fchmod(other.fileno(), 0o400)
                else:
                    with open(f'/proc/self/fd/{other.fileno()}', 'r+b') as writer:
                        assert os.fstat(writer.fileno()).st_ino == prior.st_ino
                        writer.write(external)
                        writer.flush()
                        os.utime(writer.fileno(), ns=(prior.st_atime_ns, prior.st_mtime_ns))
                if case == 'both':
                    # A second writer also modified the newly published file.
                    # Rollback must not discard either set of external bytes.
                    published = base.stat()
                    changed = bytearray(base.read_bytes())
                    changed[-1] ^= 1
                    base.write_bytes(changed)
                    os.utime(base, ns=(published.st_atime_ns, published.st_mtime_ns))
                stdout, stderr = p.communicate(timeout=30)
                assert not stderr and p.returncode
                assert json.loads(stdout)['error']['code'] in ('conflict', 'changed')
                assert digest(edit) == before
                if case == 'both':
                    assert base.read_bytes() == changed and base.stat().st_ino == published.st_ino
                    (stage,) = root.glob('.taba-*')
                    assert (stage / 'restore.archive').read_bytes() == external
                    assert (stage / 'restore.archive').stat().st_ino == expected_ino
                    stage.rename(root / 'preserved')
                else:
                    assert base.stat().st_ino == expected_ino and not list(root.glob('.taba-*'))
                    if case == 'metadata':
                        assert base.read_bytes() == original
                        assert os.getxattr(base, 'user.important') == b'keep'
                        os.removexattr(base, 'user.important')
                    elif case == 'chmod':
                        assert base.read_bytes() == original and stat.S_IMODE(base.stat().st_mode) == 0o400
                        base.chmod(stat.S_IMODE(prior.st_mode))
                    else:
                        assert base.read_bytes() == external, 'late external edit was overwritten'
        base.write_bytes(original)
        print('final exchange:', case, 'external bytes and edit retained')


def late_writer(base, original, edit, args):
    before = digest(edit)
    inode = base.stat().st_ino
    with base.open('r+b') as outside:
        unchanged = base.stat().st_ctime_ns
        run(*args, error={'conflict', 'changed'})
        assert base.read_bytes() == original and base.stat().st_ino == inode
        assert base.stat().st_ctime_ns == unchanged, 'idle writer must block the first rename'
        outside.seek(0, os.SEEK_END)
        outside.write(b'late')
        outside.flush()
        assert base.read_bytes() == original + b'late'
    assert digest(edit) == before and not list(root.glob('.taba-*'))
    base.write_bytes(original)
    # Readers must retain valid access to the old version without preventing a save.
    with base.open('rb') as reader:
        run(*args)
        assert reader.read() == original and base.stat().st_ino != inode
    assert not list(root.glob('.taba-*'))
    with zipfile.ZipFile(base) as z:
        assert z.read('data') == edit.read_bytes()
    base.write_bytes(original)
    print('Open writer retained by original name, open reader keeps previous data OK')


def replacement_windows(original, edit):
    expected = digest(edit)
    for case in ('idle-late', 'displaced-late', 'parent-moved', 'parent-moved-after-exchange'):
        dir_ = root / case
        dir_.mkdir()
        base = dir_ / 'input.zip'
        base.write_bytes(original)
        inode = base.stat().st_ino
        displaced = case in ('displaced-late', 'parent-moved-after-exchange')
        when = 2 if displaced else 1
        with base.open('rb') as pinned:
            with sp.Popen(['strace', '-qq', '-o', os.devnull, '-e',
                           f'inject=renameat2:delay_enter=1300ms:when={when}',
                           exe, 'update', base, edit, '--replace', '--json'], cwd=root, env=env,
                          stdin=sp.DEVNULL, stderr=sp.PIPE, stdout=sp.PIPE) as p:
                wait_exchange(p, pinned, base, inode, displaced)
                if case.startswith('parent-'):
                    moved = dir_.with_name('moved-' + case)
                    dir_.rename(moved)
                    dir_.mkdir()
                    base.write_bytes(b'an unrelated new file')
                    untouched = base.stat()
                    stdout, stderr = p.communicate(timeout=30)
                    assert base.read_bytes() == b'an unrelated new file'
                    assert base.stat().st_ino == untouched.st_ino
                    assert list(dir_.iterdir()) == [base]
                    returned = moved/base.name
                    assert returned.stat().st_ino == inode and returned.read_bytes() == original
                    stage, = moved.glob('.taba-*')
                    assert stat.S_IMODE(stage.stat().st_mode) == 0o700
                    assert (stage/'original-0.zip').read_bytes() == original
                    assert str(stage) in json.loads(stdout)['error']['message']
                else:
                    with open(f'/proc/self/fd/{pinned.fileno()}', 'r+b') as writer:
                        assert os.fstat(writer.fileno()).st_ino == inode
                        stdout, stderr = p.communicate(timeout=30)
                        assert base.stat().st_ino == inode and base.read_bytes() == original
                        writer.seek(0, os.SEEK_END)
                        writer.write(b'new write')
                        writer.flush()
                        assert base.read_bytes() == original + b'new write'
                    assert not list(dir_.glob('.taba-*'))
                assert not stderr and p.returncode
                code = json.loads(stdout)['error']['code']
                print('Rejected', case, code, flush=True)
                assert code in ('conflict', 'changed')
                assert digest(edit) == expected


def faults():
    base = root / 'failure.zip'
    original = archive([('data', b'old')])
    base.write_bytes(original)
    edit = root / 'data'
    edit.write_bytes(os.urandom(2**20))
    before = digest(edit)
    args = ['update', base, edit, '--replace']
    with base.open("rb") as reader:
        fcntl.flock(reader, fcntl.LOCK_SH | fcntl.LOCK_NB)
        run(*args, error={"conflict"})
        assert base.read_bytes() == original and digest(edit) == before
        assert not list(root.glob(".taba-*"))
    print("Shared lock blocks a nonblocking replacement without modifying data")
    # An old kernel can lack the descriptor form. Denied access must
    # never be mistaken for this compatibility case.
    for inject, error in [('ENOSYS', None), ('EINVAL:when=1+2', None),
                          ('EACCES', 'permission'), ('EINVAL', 'io')]:
        prefix = ['strace', '-qq', '-o', os.devnull, '-e', f'inject=faccessat2:error={inject}']
        run(*args, '--plan', prefix=prefix, error={error} if error else None)
        assert base.read_bytes() == original and digest(edit) == before
        assert not list(root.glob('.taba-*'))
    print('Pinned access fallback and denial without changing the archive or input OK')
    for inject, error in [('write:error=ENOSPC:when=2', 'space'),
                          ('renameat2:error=EACCES:when=1', 'permission'),
                          ('renameat2:error=EACCES:when=2', 'permission')]:
        prefix = ['strace', '-qq', '-o', os.devnull, '-e', f'inject={inject}']
        run(*args, prefix=prefix, error={error})
        assert base.read_bytes() == original
        assert digest(edit) == before and not list(root.glob('.taba-*'))
    print('ENOSPC while staging and EACCES at rename, input and archive unchanged OK')
    final_window(base, original, edit, args)
    late_writer(base, original, edit, args)
    replacement_windows(original, edit)
    edit.write_bytes(os.urandom(4*2**20))
    before = digest(edit)
    for sig in [signal.SIGINT, signal.SIGKILL]:
        p = sp.Popen([exe, *args, '--json'], cwd=root, env=env, stdin=sp.DEVNULL,
                     stderr=sp.PIPE, stdout=sp.PIPE)
        try:
            deadline = time.monotonic() + 25
            while not list(root.glob('.taba-*/updated-0.delta.zip')):
                assert p.poll() is None and time.monotonic() < deadline
                time.sleep(.001)
            p.send_signal(sig)
            out, err = p.communicate(timeout=30)
            if sig == signal.SIGINT:
                assert not err and p.returncode == 130 and json.loads(out)['error']['code'] == 'cancelled'
                assert not list(root.glob('.taba-*'))
            else:
                assert p.returncode == -sig
                # An interrupted private stage is kept for recovery, never reused.
                dirs = list(root.glob('.taba-*'))
                assert len(dirs) == 1 and stat.S_IMODE(dirs[0].stat().st_mode) == 0o700
                assert (dirs[0] / 'original-0.zip').read_bytes() == original
            assert base.read_bytes() == original and digest(edit) == before
        finally:
            if p.poll() is None:
                p.kill()
                p.wait()
    run(*args)
    assert digest(edit) == before
    with zipfile.ZipFile(base) as z:
        assert z.read('data') == edit.read_bytes()
    print('SIGINT cleanup, SIGKILL recovery and explicit retry OK')


parser = argparse.ArgumentParser()
parser.add_argument('exe', type=Path)
parser.add_argument('--faults', action='store_true')
options = parser.parse_args()
exe = options.exe.resolve(strict=True)
with tempfile.TemporaryDirectory(prefix='taba-update-') as d:
    root = Path(d)
    env = dict(os.environ, HOME=d, XDG_STATE_HOME=d, XDG_CONFIG_HOME=d, TMPDIR=d)
    env.pop('RAR', None)
    exercise()
    if options.faults:
        faults()
