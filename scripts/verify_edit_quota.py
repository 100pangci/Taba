"""Exercise the last checkout slot with two independent Linux processes."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Barrier
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)
gate = Barrier(2)


def edit(*args):
    p = subprocess.run([exe, 'edit', *args, '--json'], env=env, cwd=root, input=b'',
                       capture_output=True, timeout=30)
    return p.returncode, json.loads(p.stdout)


def race(_):
    gate.wait(timeout=10)
    return edit(*checkout)


with tempfile.TemporaryDirectory() as work:
    root = Path(work)
    env = dict(os.environ, HOME=work, XDG_STATE_HOME=work, XDG_CONFIG_HOME=work,
               XDG_CACHE_HOME=work, TMPDIR=work)
    source = root / 'sample.zip'
    with zipfile.ZipFile(source, 'w') as archive:
        archive.writestr('a.txt', 'original')
    checkout = ('checkout', source, '--entry', 'a.txt')
    for _ in range(63):
        code, result = edit(*checkout)
        assert code == 0, result
    first = result['data']
    with ThreadPoolExecutor(2) as pool:
        results = list(pool.map(race, range(2)))
    assert sum(code == 0 for code, _ in results) == 1, results
    code, result = edit(*checkout)
    assert code and result['error']['code'] == 'limit', result
    damaged = Path(first['file']).parent.parent / 'doc-0000000000000000'
    damaged.mkdir(mode=0o700)
    code, result = edit('list')
    assert code != 0 and result['status'] == 'partial', (code, result['status'])
    assert len(result['data']['copies']) == 64 and result['data']['damaged'] == [str(damaged)]
    target = root / 'saved.txt'
    code, result = edit('save', first['id'], '--output', target)
    assert code == 0 and target.read_bytes() == b'original', result
    print('63 + two concurrent checkouts, 64 + damaged record, export OK')
