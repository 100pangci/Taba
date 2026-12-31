"""Prove partial RAR results using real, private RARLAB archives."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


exe = Path(sys.argv[1]).resolve(strict=True)
tool = shutil.which('rar')
if not tool or not sys.platform.startswith('linux'):
    raise SystemExit('Linux RAR is required')
with tempfile.TemporaryDirectory(prefix='taba-salvage-') as temp:
    root = Path(temp)
    env = dict(os.environ, HOME=temp, XDG_CONFIG_HOME=temp, XDG_STATE_HOME=temp,
               XDG_RUNTIME_DIR=temp, TMPDIR=temp)
    env.pop('RAR', None)

    def create(filename, entries, *options, password=b''):
        subprocess.run([tool, 'a', '-cfg-', '-m0', '-ds', '-idq', *options, '--', filename, *entries],
                       cwd=root, env=env, input=password * 2, timeout=30, capture_output=True, check=True)

    def invoke(*args, code=4, password=b''):
        run = subprocess.run([exe, *args, '--json'], cwd=root, env=env, input=password,
                             capture_output=True, timeout=30)
        doc = json.loads(run.stdout)
        assert run.returncode == code and not run.stderr, (args[0], run.returncode, doc['status'])
        assert doc['schema_version'] == 1 and doc['command'] == args[0]
        if code == 4:
            assert doc['status'] == 'partial' and doc['error'] is None
        assert not list(root.rglob('.taba-*'))
        return doc

    def salvage(source, output, *args, **kwargs):
        before = sha(root / source)
        doc = invoke('repair', source, '--salvage', '--output', output, *args, **kwargs)
        assert sha(root / source) == before
        if doc['error']:
            return doc['error']['code']
        results = doc['data']['salvage']
        verified = {item['path']: item['sha256'] for item in results if item['status'] == 'verified'}
        actual = {p.relative_to(root / output).as_posix(): sha(p)
                  for p in (root / output).rglob('*') if p.is_file()}
        assert actual == verified and (root / output).exists() == bool(verified)
        assert all(sha(root / p) == h for p, h in actual.items())
        return {item['path']: item['status'] for item in results}

    files = ['刷新', 'cancel.bin', '取消']
    for index, name in enumerate(files):
        (root / name).write_bytes(bytes([index + 1]) * 50000)
    create('plain.rar', files)
    damaged = bytearray((root / 'plain.rar').read_bytes())
    damaged[damaged.index(bytes([2]) * 1024) + 1000] ^= 41
    (root / 'damaged.rar').write_bytes(damaged)
    assert invoke('test', 'damaged.rar', code=1)['error']['code'] == 'corrupt'
    result = salvage('damaged.rar', 'rescued')
    assert result == {'刷新': 'verified', 'cancel.bin': 'failed', '取消': 'verified'}
    before = {p.name: sha(p) for p in (root / 'rescued').iterdir()}
    assert salvage('damaged.rar', 'rescued', code=3) == 'conflict'
    assert {p.name: sha(p) for p in (root / 'rescued').iterdir()} == before

    create('span.rar', files, '-v64k', '-rv1')
    part = root / 'partial'
    part.mkdir()
    for i in [1, 3]:
        name = f'span.part{i}.rar'
        shutil.copyfile(root / name, part / name)
    for action in ('test', 'list'):
        assert invoke(action, 'partial/span.part1.rar', code=1)['error']['code'] == 'missing_volume'
    split = salvage('partial/span.part1.rar', 'readable')
    assert split == {'刷新': 'verified', 'cancel.bin': 'unverified'}, split
    (root / 'link').symlink_to(files[0])
    (root / 'a.txt').write_bytes(b'a')
    (root / 'A.txt').write_bytes(b'b')
    create('links.rar', ['a.txt', 'A.txt', 'link', files[2]], '-ol')
    unsafe = salvage('links.rar', 'safe')
    assert unsafe == {'a.txt': 'skipped', 'A.txt': 'skipped', 'link': 'skipped', '取消': 'verified'}, unsafe

    secret = (secrets.token_hex(16) + '\n').encode()
    create('sealed.rar', files, '-hp', password=secret)
    assert salvage('sealed.rar', 'bad', '--password-stdin', password=b'wrong\n', code=1) == 'wrong_password'
    assert not (root / 'bad').exists()
    encrypted = salvage('sealed.rar', 'unknown', '--password-stdin', password=secret)
    assert set(encrypted.values()) == {'unverified'}
    assert not (root / 'unknown').exists()
    print(json.dumps(dict(verified_sha256=sorted(before.values()), partial_exit=4, links='skipped',
                          crc_error='isolated', incomplete='withheld', wrong_password='refused',
                          encrypted_no_crc='withheld')))
