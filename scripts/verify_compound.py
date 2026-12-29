"""独立生成复合归档，验证真实列举、测试、按路径选择和落盘内容。"""
import bz2
import gzip
import io
import json
import lzma
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

exe = Path(sys.argv[1]).resolve(strict=True)
files = {'驱动/x64/驱动.inf': b'inf', '驱动/x64/驱动.cat': b'cat', 'arm/驱动.inf': b'arm'}
stream = io.BytesIO()
with tarfile.open(fileobj=stream, mode='w', format=tarfile.PAX_FORMAT) as archive:
    for name, data in files.items():
        item = tarfile.TarInfo(name)
        item.size = len(data)
        archive.addfile(item, io.BytesIO(data))


def zstd(data):
    return subprocess.check_output(['zstd', '-q', '-c'], input=data)


def cli(*args):
    out = subprocess.run([exe, *args, '--json'], input=b'', capture_output=True, timeout=180 if "--large" in sys.argv else 30)
    doc = json.loads(out.stdout)
    assert not out.returncode and not out.stderr and doc['status'] == 'ok', doc['error']
    return doc['data']


failures = []
with tempfile.TemporaryDirectory(prefix='taba-tar-') as tmp:
    for suffix, encode in [('tar', bytes), ('tar.gz', gzip.compress), ('tgz', gzip.compress),
                           ('tar.bz2', bz2.compress), ('tar.xz', lzma.compress), ('tar.zst', zstd)]:
        path = Path(tmp) / ('中文 文件.' + suffix)
        path.write_bytes(encode(stream.getvalue()))
        try:
            listing = cli('list', path)
            assert {e['path'] for e in listing['entries']} == set(files), listing['entries'][:1]
            assert cli('test', path)['verified']
            dest = Path(tmp) / suffix
            chosen = list(files)[:2]
            cli('extract', path, '--entry', chosen[0], '--entry', chosen[1], '--dest', dest)
            assert {p.relative_to(dest).as_posix(): p.read_bytes() for p in dest.rglob('*') if p.is_file()} == {n: files[n] for n in chosen}
            print(suffix, 'OK')
        except AssertionError as error:
            print(suffix, str(error)[:280])
            failures.append(suffix)
if failures:
    raise SystemExit('失败：' + ', '.join(failures))


if '--large' in sys.argv:
    import time
    with tempfile.TemporaryDirectory(prefix='taba-large-') as tmp:
        root = Path(tmp)
        path = root / '大 驱动.tar.gz'
        block = bytes(1024 * 1024)
        for length in (2**29 - 512, 2**29, 2**29 + 512, 2**30 + 512):
            with gzip.open(path, 'wb', compresslevel=1) as out:
                out.write(stream.getvalue())
                remaining = length - stream.tell()
                while remaining:
                    count = min(remaining, len(block))
                    out.write(block[:count])
                    remaining -= count
            start = time.monotonic()
            assert {e['path'] for e in cli('list', path)['entries']} == set(files)
            print(length, 'list_ms', round((time.monotonic() - start) * 1000))
            chosen = list(files)[:2]
            dest = root / str(length)
            cli('extract', path, '--entry', chosen[0], '--entry', chosen[1], '--dest', dest)
            assert {p.relative_to(dest).as_posix(): p.read_bytes() for p in dest.rglob('*')
                    if p.is_file()} == {n: files[n] for n in chosen}
