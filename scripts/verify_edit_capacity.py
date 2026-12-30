"""Opt-in physical quota check. Supply a scratch filesystem with ample free space."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('exe', type=Path)
parser.add_argument('scratch', type=Path)
args = parser.parse_args()
exe = args.exe.resolve(strict=True)
single = 512 * 1024**2
total = 8 * 1024**3
if not __debug__ or shutil.disk_usage(args.scratch).free < 3 * total:
    parser.error('enable assertions and provide at least 24 GiB free')

with tempfile.TemporaryDirectory(dir=args.scratch.resolve()) as tmp:
    root = Path(tmp)
    env = dict(os.environ, HOME=tmp, XDG_STATE_HOME=tmp, XDG_CONFIG_HOME=tmp,
               XDG_CACHE_HOME=tmp, TMPDIR=tmp)
    archive = root / 'capacity.zip'
    chunk = b'a' * 1024**2
    with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        for name, extra in [('exact.txt', b''), ('above.txt', b'x')]:
            with z.open(name, 'w') as f:
                for _ in range(single // len(chunk)):
                    f.write(chunk)
                f.write(extra)
        z.writestr('one.txt', 'x')

    def edit(*command, rejected=False):
        result = subprocess.run([exe, 'edit', *command, '--json'], env=env, cwd=root,
                                input=b'', capture_output=True, timeout=240)
        value = json.loads(result.stdout)
        if rejected:
            assert result.returncode and value['error']['code'] == 'limit', value
        else:
            assert result.returncode == 0, value.get('error')
            return value['data']

    checkout = ('checkout', archive, '--entry')
    edit(*checkout, 'above.txt', rejected=True)
    path = Path(edit(*checkout, 'exact.txt')['file'])
    assert path.stat().st_size == single
    with path.open('ab', buffering=0) as f:
        while f.tell() < total - 1:
            if shutil.disk_usage(root).free < total:
                raise RuntimeError('free space changed')
            assert f.write(chunk[:min(len(chunk), total - 1 - f.tell())]) > 0
        os.fsync(f.fileno())
        assert path.stat().st_blocks * 512 >= total - 1
        small = edit(*checkout, 'one.txt')
        edit(*checkout, 'one.txt', rejected=True)
        f.write(b'x')
        edit(*checkout, 'one.txt', rejected=True)
        assert len(edit('list')['copies']) == 2
        out = root / 'export.txt'
        edit('save', small['id'], '--output', out)
        assert out.read_bytes() == b'x'
    print('physical bytes', path.stat().st_size, 'allocated', path.stat().st_blocks * 512,
          'single limit, growth, exact total, overflow and recovery OK')
