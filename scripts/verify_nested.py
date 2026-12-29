"""Real, bounded layer reads. Requires 7z and an installed official rar on Linux.
Optional second argument is the approved prepare_format_samples.py directory.
"""
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tarfile
import tempfile
import warnings
import zipfile

taba = Path(sys.argv[1]).resolve(strict=True)
fixtures = Path(sys.argv[2]).resolve(strict=True) if len(sys.argv) > 2 else None


def call(*args, password=None, error=None):
    command = [taba, *args, '--json']
    if password is not None:
        command.append('--password-stdin')
    p = sp.run(command, input=password or b'', capture_output=True, env=env, timeout=60)
    assert not p.stderr and b'.taba-' not in p.stdout
    doc = json.loads(p.stdout)
    if error:
        assert p.returncode and doc['error']['code'] in error, (p.returncode, doc['error'])
    else:
        assert p.returncode == 0, doc['error']
        return doc['data']


def zipped(files):
    out = io.BytesIO()
    with zipfile.ZipFile(out, 'w') as z:
        for path, content in files:
            z.writestr(path, content)
    return out.getvalue()


def read(outer, *chain, password=None):
    opts = [token for name in chain for token in ('--inner', name)]
    listing = call('list', outer, *opts, password=password)
    assert [m['path'] for m in listing['chain']] == list(chain)
    assert Path(listing['path']) == outer
    assert call('test', outer, *opts, password=password)['verified']
    return listing


def inventory(path):
    return {f.relative_to(path).as_posix(): f.read_bytes()
            for f in path.rglob('*') if f.is_file()}


def drivers():
    for i, count in enumerate((3, 8)):
        cab = fixtures / f'print{i}.cab'
        digest = hashlib.sha256(cab.read_bytes()).hexdigest()
        files = call('list', cab)['entries']
        inner = [e['path'] for e in files if e['path'].lower().endswith('.cab')]
        assert len(inner) == (2, 1)[i]
        for name in inner:
            assert read(cab, name)['format'] == 'cab'
        outer = root / f'driver-{i}.zip'
        with zipfile.ZipFile(outer, 'w') as z:
            z.write(cab, 'driver.cab')
            z.writestr('omit.txt', 'not requested')
        entries = read(outer, 'driver.cab')['entries']
        chosen = [e['path'] for e in entries if e['path'].lower().endswith(('.cat', '.inf'))]
        assert len(chosen) == count
        target = root / f'driver-out-{i}'
        call('extract', outer, '--inner', 'driver.cab', '--dest', target,
             *(word for name in chosen for word in ('--entry', name)))
        expected = {name: sp.check_output(['7z', 'x', '-so', '-spd', '--', cab, name],
                                         env=env, timeout=20) for name in chosen}
        assert inventory(target) == expected
        assert hashlib.sha256(cab.read_bytes()).hexdigest() == digest
        print(f'HP {i} real CAB children={len(inner)}, wrapped selection={count} hashes OK')
    assert read(fixtures / 'linux.deb', 'data.tar.xz')['format'] == 'tar'
    rpm = fixtures / 'cpio_svr4_gzip_rpm.rpm'
    compressed = call('list', rpm)['entries'][0]['path']
    stream = read(rpm, compressed)
    assert read(rpm, compressed, stream['entries'][0]['path'])['format'] == 'cpio'
    print('DEB → tar.xz, RPM → gzip → CPIO OK')


with tempfile.TemporaryDirectory(prefix='taba-chain-') as d:
    root = Path(d)
    env = dict(os.environ, HOME=d, XDG_STATE_HOME=d, XDG_CONFIG_HOME=d,
               XDG_RUNTIME_DIR=d, TMPDIR=d)
    env.pop('RAR', None)
    outer, middle, item = (root / name for name in ('outer.zip', 'middle.7z', 'inner.zip'))
    item.write_bytes(zipped([('刷新/取消{example}.txt', b'exact'), ('other', b'omit')]))
    call('create', middle, item)
    other = zipped([('elsewhere', b'other')])
    secret = os.urandom(16).hex().encode() + b'\n'
    encrypted = root / 'protected.7z'
    call('create', encrypted, item, '--encrypt-names', password=secret)
    outer.write_bytes(zipped([('left/inner.zip', item.read_bytes()), ('right/inner.zip', other),
                              ('middle.7z', middle.read_bytes()), ('renamed', other),
                              ('damage.zip', b'PK'), ('locked.7z', encrypted.read_bytes()),
                              ('compound.jar', b'not an archive')]))
    before = outer.read_bytes()
    for chain in [('left/inner.zip',), ('middle.7z', 'inner.zip')]:
        view = read(outer, *chain)
        assert view['format'] == 'zip'
        dest = root / str(len(chain))
        call('extract', outer, *(word for name in chain for word in ('--inner', name)),
             '--base', '刷新', '--entry', '取消{example}.txt', '--dest', dest)
        assert inventory(dest) == {'取消{example}.txt': b'exact'}
    assert read(outer, 'right/inner.zip')['entries'][0]['path'] == 'elsewhere'
    assert read(outer, 'renamed')['format'] == 'zip'
    for name in ('damage.zip', 'compound.jar'):
        call('list', outer, '--inner', name, error={'corrupt'})
    call('list', outer, '--inner', '../inner.zip', error={'unsafe_path'})
    call('list', outer, '--inner', 'lost', error={'missing_entry'})
    call('list', outer, '--inner', 'locked.7z', error={'password_required'})
    call('list', outer, '--inner', 'locked.7z', password=b'bad\n', error={'wrong_password'})
    assert read(outer, 'locked.7z', 'inner.zip', password=secret)['format'] == 'zip'
    print('ZIP → 7z → ZIP, encryption, exact names and invalid layers OK')
    duplicate = root / 'ambiguous.zip'
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', UserWarning)
        duplicate.write_bytes(zipped([('one.zip', other), ('one.zip', item.read_bytes())]))
    call('list', duplicate, '--inner', 'one.zip', error={'ambiguous'})
    content = other
    for _ in range(8):
        content = zipped([('n', content)])
    duplicate.write_bytes(content)
    read(duplicate, *['n'] * 7)
    call('list', duplicate, *['--inner', 'n'] * 8, error={'limit'})
    print('collision and depth limit OK')
    tgz = root / 'bundle.tar.gz'
    with tarfile.open(tgz, 'w:gz') as tf:
        tf.add(item, arcname=item.name)
    assert read(tgz, item.name)['format'] == 'zip'
    wrapper = root / 'more.zip'
    wrapper.write_bytes(zipped([(tgz.name, tgz.read_bytes())]))
    assert read(wrapper, tgz.name, item.name)['format'] == 'zip'
    rar = root / 'wrapper.rar'
    sp.run(['rar', 'a', '-cfg-', '-idq', '-ep', rar, item], env=env, cwd=d,
           check=True, timeout=60, input=b'')
    assert read(rar, item.name)['format'] == 'zip'
    print('RAR → ZIP, TAR.GZ → ZIP, ZIP → TAR.GZ → ZIP OK')
    assert outer.read_bytes() == before
    if fixtures:
        drivers()
    assert not list(root.rglob('.taba-*'))
