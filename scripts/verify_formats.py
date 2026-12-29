"""Exercise every approved fixture, including full and selective disk delivery.
The input directory is private. The runner never invokes files from an archive.
"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

exe = Path(sys.argv[1]).resolve(strict=True)
folder = Path(sys.argv[2]).resolve(strict=True)
cases = {
    'print0.cab': 'cab', 'print1.cab': 'cab', 'cab_2.cab': 'cab',
    'installer.msi': 'compound', 'sample.iso': 'iso', 'sample.udf': 'udf',
    'sample.wim': 'wim', 'sample.esd': 'wim', 'installer-nsis.exe': 'nsis',
    '7Zip.LZMA2.exe': '7z', 'installer-sfx.exe': '7z', 'linux.deb': 'ar',
    'cpio_svr4_gzip_rpm.rpm': 'rpm', 'android.apk': 'zip', 'library.jar': 'zip',
    'Arj.method1.arj': 'arj', 'Arj.store.arj': 'arj', 'lha_lh7.lzh': 'lzh',
    'sample.cpio': 'cpio', 'help.chm': 'chm', '7z920.exe': 'nsis', 'lh5.lzh': 'lzh',
}


def sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def inventory(root):
    result = {}
    for path in root.rglob('*'):
        assert not path.is_symlink()
        if path.is_file():
            result[path.relative_to(root).as_posix()] = sha(path)
    return result


def run(*args):
    p = subprocess.run([exe, *args, '--json'], input=b'', capture_output=True, timeout=120, env=env)
    doc = json.loads(p.stdout)
    assert doc['command'] == args[0] and not p.stderr
    return doc['error']['code'] if doc['error'] else (doc['data'] if not p.returncode else 'partial')


errors = []
with tempfile.TemporaryDirectory(prefix='taba-formats-') as d:
    root = Path(d)
    env = dict(os.environ, HOME=d, XDG_CONFIG_HOME=d, XDG_STATE_HOME=d,
               XDG_RUNTIME_DIR=d, TMPDIR=d)
    for i, (name, fmt) in enumerate(cases.items()):
        path = folder / name
        proof = dict(sample=name, format=fmt, list=False, test=False, select=False, full=False)
        try:
            before = sha(path)
            proof['sha256'] = before
            listing = run('list', path)
            proof['list'] = True if isinstance(listing, dict) and listing['format'] == fmt else (
                listing if isinstance(listing, str) else 'wrong_format')
            test = run('test', path)
            proof['test'] = test.get('verified') if isinstance(test, dict) else test
            if isinstance(listing, dict):
                items = listing['entries']
                proof['entries'] = len(items)
                proof['methods'] = sorted({e['method'] for e in items if e['method']})
                files = [e for e in items if e['type'] == 'file']
                preferred = [e for e in files if e['path'].lower().endswith(('.cat', '.inf'))]
                chosen = preferred or [next((e for e in files if e['size']), files[0])]
                selected = root / f'{i}-part'
                opts = [word for e in chosen for word in ('--entry', e['path'])]
                result = run('extract', path, '--dest', selected, *opts)
                part = inventory(selected)
                proof['select'] = (set(part) == {e['path'] for e in chosen}
                                   if isinstance(result, dict) else result)
                complete = root / f'{i}-all'
                result = run('extract', path, '--dest', complete)
                all_files = inventory(complete)
                proof['full'] = (set(all_files) == {e['path'] for e in files}
                                 if isinstance(result, dict) else result)
                if isinstance(result, str):
                    assert not complete.exists(), "A rejected extraction left a destination"
                if proof['full'] is True:
                    assert all(all_files[n] == value for n, value in part.items())
                    assert all((complete / e['path']).is_dir() for e in items if e['type'] == 'directory')
                    for e in files:
                        if e.get('size') is not None:
                            assert (complete / e['path']).stat().st_size == e['size']
                    if name == '7z920.exe':
                        # The SDK estimates some solid NSIS sizes. Independently read
                        # every stream instead of trusting either reported length.
                        for relative, digest in all_files.items():
                            content = subprocess.check_output(['7z', 'x', '-so', '-spd', '--',
                                                               path, relative], input=b'', env=env, timeout=30)
                            assert hashlib.sha256(content).hexdigest() == digest
                    proof['manifest'] = hashlib.sha256(json.dumps(all_files, sort_keys=True).encode()).hexdigest()
            assert sha(path) == before
            assert all(proof[k] is True for k in ('list', 'test', 'select', 'full'))
        except Exception as e:
            errors.append(name)
            proof['failed'] = type(e).__name__
        print(json.dumps(proof), flush=True)
if errors:
    raise SystemExit(f'{len(errors)} sample(s) failed')
