"""Acceptance for smart extraction and update modes through a packaged CLI.

Python 3.12 standard library only. The executable path is the only argument.
Every run uses private HOME, XDG and TMPDIR locations, short timeouts and
synthetic archives, so no desktop, configuration or real archive is touched.
"""
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile


TIMEOUT = 40
OLD_TIME_NS = 946_684_800_000_000_000
FUTURE_TIME_NS = 1_893_456_000_000_000_000


def fresh_environment(root):
    env = dict(os.environ)
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET',
                'DBUS_SESSION_BUS_ADDRESS', 'TABA_UI_PROBE', 'TABA_RAR', 'RAR'):
        env.pop(key, None)
    for key in ('HOME', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA',
                'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME',
                'XDG_RUNTIME_DIR', 'TMPDIR', 'TEMP', 'TMP'):
        env[key] = str(root)
    return env


def zipped(items):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, 'w', zipfile.ZIP_DEFLATED) as archive:
        for name, body in items.items():
            archive.writestr(name, body)
    return buffer.getvalue()


def zip_members(path):
    with zipfile.ZipFile(path) as archive:
        assert archive.testzip() is None
        return {info.filename: archive.read(info) for info in archive.infolist()}


def isolated_tempdir():
    project = Path(__file__).resolve().parent.parent
    candidates = [Path(tempfile.gettempdir())]
    if os.name == 'nt':
        local = os.environ.get('LOCALAPPDATA')
        if local:
            candidates.append(Path(local) / 'Temp')
    else:
        candidates.append(Path('/tmp'))
    for candidate in candidates:
        candidate = candidate.resolve()
        if candidate.is_dir() and os.access(candidate, os.W_OK) and not candidate.is_relative_to(project):
            return tempfile.TemporaryDirectory(prefix='taba-smart-update-', dir=candidate)
    raise RuntimeError('no writable temporary directory outside the repository')


def disk_tree(root):
    return {path.relative_to(root).as_posix(): (None if path.is_dir() else path.read_bytes())
            for path in root.rglob('*')}


class Runner:
    def __init__(self, executable, root):
        self.executable = str(executable)
        self.root = root
        self.env = fresh_environment(root)

    def run(self, *args, error=None, status=None):
        process = subprocess.run([self.executable, *args, '--json'], env=self.env,
                                 cwd=self.root, capture_output=True, timeout=TIMEOUT,
                                 input=b'')
        assert not process.stderr, (args, process.stderr)
        reply = json.loads(process.stdout)
        assert reply['schema_version'] == 1 and reply['command'] == args[0], (args, reply)
        actual = (reply.get('error') or {}).get('code')
        if error is not None:
            expected_exit = {"conflict": 3, "invalid_option": 2}[error]
            assert actual == error and process.returncode == expected_exit, (args, actual, reply)
            assert reply["status"] == "error" and reply["error"]["message"] not in {
                "extract.smart_parent", "extract.smart_name", "extract.smart_stale"
            }, (args, reply)
        if status is not None:
            assert reply['status'] == status, (args, reply['status'], status)
            if status == 'partial':
                assert process.returncode == 4, (args, process.returncode)
        else:
            assert bool(reply['status'] == 'ok') == bool(not error), (args, reply)
            if not error:
                assert process.returncode == 0, (args, process.returncode)
        if not error:
            return reply['data']
        return reply


def smart_extraction(runner, root):
    def archive(path, items):
        (root / path).write_bytes(zipped(items))

    archive('single.zip', {'data/top.txt': b'A', 'data/sub/nested.txt': b'b',
                           'data/.hidden': b'h', 'data/empty/': b''})
    archive('loose.zip', {'readme.txt': b'r', 'src/code.py': b'c'})
    (root / 'same').mkdir()
    archive('same/single.zip', {'data/top.txt': b'B', 'data2/x': b'x'})

    plan = runner.run('extract', 'single.zip', '--dest', 'out', '--smart', '--plan')
    target = root / 'out' / 'data'
    assert plan['target'] == str(target) and plan['collisions'] == [] and plan['skipped'] == []
    outputs = {item['output']: item for item in plan['mappings']}
    assert set(outputs) == {'top.txt', 'sub/nested.txt', '.hidden', 'empty'}

    target.mkdir(parents=True)
    occupied = runner.run('extract', 'single.zip', '--dest', 'out', '--smart', '--plan')
    assert occupied['collisions'] == [str(target)] and occupied['target'] == str(target)
    runner.run('extract', 'single.zip', '--dest', 'out', '--smart', error='conflict')
    assert list(target.iterdir()) == []

    runner.run('extract', 'single.zip', '--dest', 'fresh', '--smart')
    assert disk_tree(root / 'fresh') == {'data': None, 'data/sub': None,
                                         'data/top.txt': b'A',
                                         'data/sub/nested.txt': b'b',
                                         'data/.hidden': b'h', 'data/empty': None}
    (root / 'fresh' / 'data' / 'top.txt').write_bytes(b'OCC')
    runner.run('extract', 'single.zip', '--dest', 'fresh', '--smart', error='conflict')
    assert (root / 'fresh' / 'data' / 'top.txt').read_bytes() == b'OCC'

    nested = root / 'base' / 'newhome'
    (root / 'base').mkdir()
    runner.run('extract', 'single.zip', '--dest', 'base', '--smart', '--target', nested)
    assert (nested / 'top.txt').read_bytes() == b'A'
    runner.run('extract', 'single.zip', '--dest', 'base', '--smart', '--target', nested,
               error='conflict')
    runner.run('extract', 'single.zip', '--dest', 'base', '--smart', '--target',
               root / 'base' / 'deep' / 'child', error='invalid_option')

    (root / 'other').mkdir()
    archive('other/single.zip', {'images/picture.bin': b'P'})
    dry = runner.run('batch', 'extract', 'same', 'other', '--scan', '--dest', 'out',
                     '--layout', 'smart', '--dry-run')
    assert dry['dry_run'] and dry['failed'] == 0 and dry['count'] == 2
    dry_destinations = {Path(item['dest']) for item in dry['children']}
    assert dry_destinations == {root / 'out' / 'single', root / 'out' / 'images'}
    assert all(not item['conflicts'] for item in dry['children'])

    result = runner.run('batch', 'extract', 'same', 'other', 'loose.zip',
                        '--scan', '--dest', 'out',
                        '--layout', 'smart')
    assert result['failed'] == 0 and result['count'] == 3
    destinations = {Path(item['dest']) for item in result['children']}
    assert destinations == {root / 'out' / 'single', root / 'out' / 'images',
                            root / 'out' / 'loose'}
    assert (root / 'out' / 'single' / 'data' / 'top.txt').read_bytes() == b'B'
    assert (root / 'out' / 'single' / 'data2' / 'x').read_bytes() == b'x'
    assert (root / 'out' / 'images' / 'picture.bin').read_bytes() == b'P'
    assert (root / 'out' / 'loose' / 'readme.txt').read_bytes() == b'r'
    assert (root / 'out' / 'loose' / 'src' / 'code.py').read_bytes() == b'c'

    single_plan = runner.run('extract', 'single.zip', '--dest', 'batch-plan', '--smart', '--plan')
    assert single_plan['target'] == str(root / 'batch-plan' / 'data')
    print('OK, smart single/batch plan, same-name split, hidden, empty dir and occupied target')


def conflict_policy(runner, root):
    (root / 'arc.zip').write_bytes(zipped({'a.txt': b'PKG', 'empty/': b''}))
    (root / 'd').mkdir()
    (root / 'd' / 'a.txt').write_bytes(b'DISK')
    os.utime(root / 'd' / 'a.txt', ns=(1, FUTURE_TIME_NS))
    runner.run('extract', 'arc.zip', '--dest', 'd', '--plan', error='invalid_option')
    runner.run('extract', 'arc.zip', '--dest', 'd', error='conflict')
    assert (root / 'd' / 'a.txt').read_bytes() == b'DISK'

    result = runner.run('extract', 'arc.zip', '--dest', 'd', '--on-conflict', 'newer',
                        status='partial')
    assert result['skipped'] == ['a.txt']
    assert (root / 'd' / 'a.txt').read_bytes() == b'DISK'

    os.utime(root / 'd' / 'a.txt', ns=(1, OLD_TIME_NS))
    newer = runner.run('extract', 'arc.zip', '--dest', 'd', '--on-conflict', 'newer')
    assert 'a.txt' in newer['completed']
    assert (root / 'd' / 'a.txt').read_bytes() == b'PKG'

    # A valid DOS epoch (1980-01-01) is a known time. Clear both the local
    # and central timestamps and require the decoder to confirm the absence.
    unknown = bytearray(zipped({"a.txt": b"DO NOT REPLACE"}))
    central = unknown.index(b"PK\x01\x02")
    unknown[10:14] = unknown[central + 12:central + 16] = bytes(4)
    (root / 'unknown.zip').write_bytes(unknown)
    assert runner.run("list", "unknown.zip")["entries"][0]["modified"] is None
    os.utime(root / 'd' / 'a.txt', ns=(1, OLD_TIME_NS))
    result = runner.run('extract', 'unknown.zip', '--dest', 'd', '--on-conflict', 'newer',
                        status='partial')
    assert result['skipped'] == ['a.txt']
    assert (root / 'd' / 'a.txt').read_bytes() == b'PKG'

    (root / 'e' / 'a.txt').mkdir(parents=True)
    runner.run('extract', 'arc.zip', '--dest', 'e', error='conflict')
    assert (root / 'e' / 'a.txt').is_dir()
    print('OK, occupied conflict, newer with known/unknown mtime, dir-on-file')


def update_modes(runner, root):
    (source := root / 'src').mkdir()
    (source / 'a.txt').write_bytes(b'NEW')
    (source / 'skip.txt').write_bytes(b'S')
    (source / 'sub').mkdir()
    (source / 'sub' / 'b.txt').write_bytes(b'b')
    (root / 'keep.txt').write_bytes(b'K')
    (root / 'upd.zip').write_bytes(zipped({'src/a.txt': b'OLD', 'src/gone.txt': b'G',
                                        'other.txt': b'O', 'extra/': b''}))

    plan = runner.run('update', 'upd.zip', source, '--mode', 'add', '--plan')
    replaced = [item['path'] for item in plan['targets'] if item['replace_index'] is not None]
    assert plan['mode'] == 'add' and replaced == ['src/a.txt']
    assert plan.get('deletions', []) == []
    runner.run('update', 'upd.zip', source, '--mode', 'add', error='conflict')
    assert zip_members(root / 'upd.zip')['src/a.txt'] == b'OLD'
    runner.run('update', 'upd.zip', source, '--mode', 'add', '--replace')
    members = zip_members(root / 'upd.zip')
    assert members['src/a.txt'] == b'NEW' and members['src/gone.txt'] == b'G'
    assert members['other.txt'] == b'O' and 'src/sub/b.txt' in members

    before = zip_members(root / 'upd.zip')
    runner.run('update', 'upd.zip', source, '--mode', 'replace', error='conflict')
    assert zip_members(root / 'upd.zip') == before
    replaced = runner.run('update', 'upd.zip', source, '--mode', 'replace', '--replace')
    assert {'src/a.txt', 'src/skip.txt', 'src/sub/b.txt'} <= set(replaced['completed'])
    assert zip_members(root / 'upd.zip') == before

    os.utime(source / 'a.txt', ns=(1, OLD_TIME_NS))
    runner.run('update', 'upd.zip', source, '--mode', 'update', '--replace',
               error='invalid_option')
    assert zip_members(root / 'upd.zip')['src/a.txt'] == b'NEW'
    os.utime(source / 'a.txt', ns=(1, FUTURE_TIME_NS))
    result = runner.run('update', 'upd.zip', source, '--mode', 'update', '--replace')
    assert 'src/a.txt' in result['completed']
    assert zip_members(root / 'upd.zip')['src/a.txt'] == b'NEW'

    filtered = runner.run('update', 'upd.zip', source, '--include', 'src/*',
                          '--exclude', 'skip.txt', '--plan')
    paths = {item['path'] for item in filtered['targets']}
    assert paths == {'src/a.txt', 'src/sub/b.txt'}
    assert filtered['mode'] == 'add' and filtered.get('deletions', []) == []

    sync_plan = runner.run('update', 'upd.zip', source, '--mode', 'sync', '--plan')
    assert sync_plan['deletions'] == ['src/gone.txt'] and sync_plan['confirm_sync']
    token = sync_plan['confirm_sync']
    runner.run('update', 'upd.zip', source, '--mode', 'sync', '--replace', error='conflict')
    assert zip_members(root / 'upd.zip') == before
    runner.run('update', 'upd.zip', source, '--mode', 'sync', '--confirm-sync',
               '0' * 64, '--replace', error='conflict')
    assert zip_members(root / 'upd.zip') == before
    (source / 'a.txt').write_bytes(b'CHANGED')
    runner.run('update', 'upd.zip', source, '--mode', 'sync', '--confirm-sync',
               token, '--replace', error='conflict')
    assert zip_members(root / 'upd.zip') == before
    (source / 'a.txt').write_bytes(b'NEW')
    refreshed = runner.run('update', 'upd.zip', source, '--mode', 'sync', '--plan')
    (root / 'extra.txt').write_bytes(b'E')
    runner.run('update', 'upd.zip', root / 'extra.txt', '--mode', 'add')
    assert 'extra.txt' in zip_members(root / 'upd.zip')
    runner.run('update', 'upd.zip', source, '--mode', 'sync', '--confirm-sync',
               refreshed['confirm_sync'], '--replace', error='conflict')
    members = zip_members(root / 'upd.zip')
    assert members != before and members['extra.txt'] == b'E' and members['src/gone.txt'] == b'G'

    fresh = runner.run('update', 'upd.zip', source, '--mode', 'sync', '--plan')
    assert fresh['deletions'] == ['src/gone.txt']
    runner.run('update', 'upd.zip', source, '--mode', 'sync', '--confirm-sync',
               fresh['confirm_sync'], '--replace')
    members = zip_members(root / 'upd.zip')
    assert 'src/gone.txt' not in members and 'extra.txt' in members
    assert members['src/a.txt'] == b'NEW' and members['other.txt'] == b'O'
    assert members['extra/'] == b'' and members['src/skip.txt'] == b'S'
    assert members['src/sub/b.txt'] == b'b'
    print('OK, add/replace/update/sync, include+exclude, token invalidation, zipfile oracle')


def main():
    if len(sys.argv) != 2:
        raise SystemExit('usage: verify_smart_update.py <executable>')
    executable = Path(sys.argv[1]).resolve(strict=True)
    with isolated_tempdir() as folder:
        root = Path(folder).resolve()
        runner = Runner(executable, root)
        smart_extraction(runner, root)
        conflict_policy(runner, root)
        update_modes(runner, root)
    print('OK, all smart extraction and update scenarios passed')


if __name__ == '__main__':
    main()
