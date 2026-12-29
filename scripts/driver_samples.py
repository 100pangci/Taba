"""Unmodified printer downloads. Only inspect bytes, never invoke an installer."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import zipfile

# https://www.bradyid.com/downloads?id=5373fbe6-8a62-48eb-8317-d617cc88e7d5
# https://www.bradyid.com/downloads?id=5c891cbd-0794-499c-93cb-d642bf79ae83
DRIVERS = {
    'bmp41': dict(
        url='https://d37iyw84027v1q.cloudfront.net/Common/BMP41_3_01_02_00b.zip',
        sha='7bfe97b86ebe9d273ff1f401f53a3c0b842ea761d55d4864722ee46f7804fca3',
        layer='BMP41.exe', method='7z', count=148,
        inside='76318216e4da9b17b0c548cb2d7257420c5cbd7bfbc70598075d27c7c42f8cc9',
        base='BMP41/BMP41',
        files={'bradybmp41.cat': 'f9a4b21f07d00398e9bbe9cd6de917ea88996da9a40fc1d5db0a190607a3184d',
               'BradyBMP41.INF': 'ff62ab9abbe84591114f783dd1f00982db59288d7444ae59d8f87f06464769c0'}),
    'i3300': dict(
        url='https://d37iyw84027v1q.cloudfront.net/Common/I3300Printer_Driver1.1.zip',
        sha='e90c8c323d83497571cfd7720729dc8b5e3f2286c00b6558acfb13f9486bc413',
        layer='Brady_i3300_INF_5.3.4.1.zip', method='zip', count=16,
        inside='e026fa255f2e6994d9ca4bc7da2031a16197d28cb9870e77afa6cb123fa482a8',
        base='i3300',
        files={'bradyi3300.cat': 'b9576b3b5b4974104aebd68ef1f4f5eb1b6c4ec78ebd790112985fa5e93ae5a9',
               'Bradyi3300.INF': '0eb1375cccaaad0e8cdde46af5851ed80765dbb8e1173147f2ce556fa1fd727f'}),
}


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def checked(directory, key):
    path = Path(directory) / (key + '.zip')
    assert digest(path) == DRIVERS[key]['sha'], 'printer package changed'
    return path


def verify(exe, directory, key):
    source = checked(directory, key).resolve()
    d = DRIVERS[key]
    with tempfile.TemporaryDirectory() as work:
        env = dict(os.environ, HOME=work, TMPDIR=work, XDG_STATE_HOME=work, XDG_CONFIG_HOME=work,
                   XDG_RUNTIME_DIR=work, XDG_DATA_HOME=work, XDG_CACHE_HOME=work)
        for var in ('WAYLAND_DISPLAY', 'DISPLAY', 'DBUS_SESSION_BUS_ADDRESS'):
            env.pop(var, None)

        def run(*args):
            return sp.run(args, check=True, input=b'', capture_output=True, cwd=work,
                          env=env, timeout=90).stdout

        def taba(cmd, *args):
            raw = run(exe, cmd, source, '--inner', d['layer'], *args, '--json')
            assert b'.taba-' not in raw
            obj = json.loads(raw)
            assert obj['command'] == cmd and not obj['error']
            return obj['data']

        # Read the single known inner object into a non-executable regular file.
        with zipfile.ZipFile(source) as z:
            data = z.read(d['layer'])
        assert hashlib.sha256(data).hexdigest() == d['inside']
        nested = Path(work) / 'packet.bin'
        nested.write_bytes(data)
        del data
        for name, want in d['files'].items():
            value = run('7z', 'x', '-so', '-spd', '--', nested, d['base'] + '/' + name)
            assert hashlib.sha256(value).hexdigest() == want
        listing = taba('list')
        assert listing['format'] == d['method'] and len(listing['entries']) == d['count']
        assert [m['path'] for m in listing['chain']] == [d['layer']]
        assert taba('test')['verified']
        dest = Path(work) / 'out'
        taba('extract', '--base', d['base'], '--dest', dest,
             *(part for name in d['files'] for part in ('--entry', name)))
        assert {p.name: digest(p) for p in dest.iterdir()} == d['files']
        assert digest(source) == d['sha'] and not list(Path(work).glob('.taba-*'))
        print(key, 'outer and inner SHA-256, independent CAT/INF, list/test/selected OK')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--download', action='store_true')
    parser.add_argument('--exe', type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    if args.download:
        args.directory.mkdir(mode=0o700)
    for key, sample in DRIVERS.items():
        if args.download:
            with (args.directory / (key + '.zip')).open('xb') as f:
                sp.run(['curl', '--disable', '--proto', '=https', '--proto-redir', '=https',
                        '-fsSL', '--max-time', '300', '--max-filesize', '125000000', '--retry', '2',
                        sample['url']], check=True, stdout=f, timeout=930)
        verify(args.exe.resolve(strict=True), args.directory, key)
