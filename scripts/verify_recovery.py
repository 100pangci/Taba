"""Exercise real RAR recovery on private synthetic sets. Never use a mock engine."""
import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import time


def sha(p):
    with p.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def flip(p):
    data = bytearray(p.read_bytes())
    data[len(data) // 2] ^= 0x80
    p.write_bytes(data)


def snapshot(folder):
    return {p.name: sha(p) for p in folder.iterdir()}


exe = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory(prefix='taba-recovery-') as temp:
    root = Path(temp)
    env = dict(os.environ, HOME=temp, XDG_CONFIG_HOME=temp, XDG_STATE_HOME=temp,
               XDG_RUNTIME_DIR=temp, USERPROFILE=temp, TMPDIR=temp)
    env.pop('RAR', None)

    def call(*args, error=None):
        run = subprocess.run([exe, *args, '--json'], cwd=root, env=env, input=b'',
                             capture_output=True, timeout=45)
        assert not run.stderr, run.stderr
        doc = json.loads(run.stdout)
        assert doc['command'] == args[0] and doc['schema_version'] == 1
        if error:
            assert run.returncode and doc['error']['code'] == error, (args[0], doc)
            return
        assert run.returncode == 0, doc
        return doc['data']

    engine = call('engines')['rar']
    assert engine.get('reconstruct_one') and engine.get('reconstruct_multiple'), engine['state']
    tool = Path(engine['path']).resolve(strict=True)

    def fixture(folder, seed, kb=64):
        folder.mkdir()
        payload = folder / 'driver.inf'
        payload.write_bytes(random.Random(seed).randbytes(kb * 1024 * 11 + 2000))
        subprocess.run([tool, 'a', '-cfg-', '-m0', '-idq', f'-v{kb}k', '-rv3', '--',
                        'group.rar', payload.name], cwd=folder, env=env, input=b'',
                       capture_output=True, timeout=60, check=True)
        data = sorted(folder.glob('*.rar'))
        revs = sorted(folder.glob('*.rev'))
        assert len(data) == 12 and len(revs) == 3 and data[0].name == 'group.part01.rar'
        return data, revs, sha(payload)

    data, revs, digest = fixture(root / 'original', 17)
    other_data, other_revs, _ = fixture(root / 'adjacent', 18)
    proof = dict(version=engine['version'], volumes=len(data), recovery=len(revs), verified=[])
    for case, gaps, damaged, bad_rev, entry, error in [
            ('first', [0], [], [], 'rev', None),
            ('middle', [6], [], [], 'first', None),
            ('last', [11], [], [], 'middle', None),
            ('pair', [0, 11], [], [], 'middle', None),
            ('triple', [1, 5, 10], [], [], 'first', None),
            ('upper', [1, 11], [], [0], 'rev', None),
            ('crc', [2], [5], [], 'middle', None),
            ('insufficient', [0, 2, 5, 11], [], [], 'rev', 'missing_volume'),
            ('bad-material', [2, 3, 4], [], [0], 'first', 'missing_volume'),
            ('wrong-group', [3], [], [], 'rev', 'ambiguous'),
            ('alias', [4], [], [], 'rev', 'ambiguous'),
            ('complete', [], [], [], 'first', 'invalid_option')]:
        case_dir = root / case
        case_dir.mkdir()
        folder = case_dir / 'input'
        folder.mkdir()
        target = case_dir / 'recovered'
        name = lambda p: p.name.upper() if case == 'upper' else p.name
        for i, p in enumerate(data):
            if i not in gaps:
                dest = folder / name(p)
                shutil.copyfile(p, dest)
                if i in damaged:
                    flip(dest)
        for i, p in enumerate(revs):
            dest = folder / name(p)
            shutil.copyfile(other_revs[i] if case == 'wrong-group' and i == 1 else p, dest)
            if i in bad_rev:
                flip(dest)
        if case == 'alias':
            shutil.copyfile(data[0], folder / 'group.part1.rar')
        shutil.copyfile(other_data[1], folder / 'group2.part02.rar')
        shutil.copyfile(other_revs[0], folder / 'group2.part01.rev')
        before = snapshot(folder)
        source = folder / name(dict(rev=revs[1], first=data[0], middle=data[5])[entry])
        if error != 'ambiguous':
            plan = call('repair', source, '--plan')
            assert plan['missing'] == [name(data[i]) for i in gaps], plan
            assert plan['damaged'] == [name(data[i]) for i in damaged], plan
            assert len(plan['usable']) == len(revs) - len(bad_rev), plan
            assert plan['data_count'] == len(data) and plan['required_bytes'] > 0
        args = ['repair', source, '--group', '--output', target]
        call(*args, error=error)
        assert snapshot(folder) == before, case
        assert not list(case_dir.glob('.taba-*'))
        if error:
            assert not target.exists()
            proof[case] = error
            continue
        expected = {name(p): sha(p) for p in data}
        assert snapshot(target) == expected, case
        assert call('test', target / name(data[3]))['verified']
        extracted = case_dir / 'readback'
        call('extract', target / name(data[0]), '--dest', extracted)
        assert snapshot(extracted) == {'driver.inf': digest}
        call(*args, error='conflict')
        assert snapshot(target) == expected and snapshot(folder) == before
        proof['verified'].append(case)


    # Legacy inputs are unmodified test data, kept out of the source tree.
    # https://github.com/markokr/rarfile/tree/d2f7df6fc843dae356fd6b0a85971dc36fd6e757/test/files
    if len(sys.argv) == 3:
        fixtures = Path(sys.argv[2]).resolve(strict=True)
        proof['rar3'] = {}
        for prefix, endings, hashes in [
                ('rar3-old', ['.rar', '.r00', '.r01'], [
                    '57f57c2d61f4a6b437cbb38fbabecb42e6f826b5d3ce952d6e74cbbc7d5dcd71',
                    'f0741e5cba62f81280136d841318af1a448c1d446d931c34039d0b4c834dab42',
                    'c0bd5bf9d02916b2aa23661e1448833bab3e96cc244189ae3ffdba9909d6d9a5']),
                ('rar3-vols', ['.part1.rar', '.part2.rar', '.part3.rar'], [
                    '5a89fe55b4d9d32882544bd1d9b6f46134c80aa52939129b2b5de673dfbeb9c8',
                    'abbe9191d7a8e0b165b6af24784cd5541b0de4cfb9c252fbe6def46fb5a9619f',
                    '3ef3d6ba040b47d9f89210cb877fcf20166bf2b6299361459b5466248fb722be'])]:
            folder = root / prefix
            folder.mkdir()
            originals = []
            for tail, expected_sha in zip(endings, hashes, strict=True):
                member = fixtures / (prefix + tail)
                assert sha(member) == expected_sha
                originals.append(Path(shutil.copyfile(member, folder / member.name)))
            for volume in originals:
                assert call('test', volume)['verified']
                assert len(call('list', volume)['entries']) == 2
            call('extract', originals[1], '--dest', folder / 'baseline')
            contents = snapshot(folder / 'baseline' / 'vols')
            subprocess.run([tool, 'rv2', '-cfg-', '-p-', '-o-', '--', originals[0].name],
                           cwd=folder, env=env, capture_output=True, input=b'', timeout=30, check=True)
            revs = sorted(folder.glob('*.rev'))
            assert len(revs) == 2
            assert [sha(p) for p in originals] == hashes
            for n, remove in enumerate([[0], [1], [2], [0, 2], [0, 1, 2]]):
                source_dir = folder / str(n)
                source_dir.mkdir()
                for i, p in enumerate(originals + revs):
                    if i not in remove:
                        shutil.copyfile(p, source_dir / p.name)
                shutil.copyfile(revs[0], source_dir / 'rar3-old21.rev')
                before = snapshot(source_dir)
                via = [revs[0], originals[0], originals[1], originals[1], revs[1]][n]
                src = source_dir / via.name
                plan = call('repair', src, '--plan')
                assert plan['missing'] == [originals[i].name for i in remove], plan
                assert len(plan['usable']) == 2
                result = folder / f'recovered-{n}'
                if n == 4:
                    call('repair', src, '--group', '--output', result, error='missing_volume')
                    assert not result.exists() and snapshot(source_dir) == before
                    continue
                call('repair', src, '--group', '--output', result)
                assert snapshot(result) == {p.name: h for p, h in zip(originals, hashes)}
                assert snapshot(source_dir) == before
                assert call('test', result / originals[1].name)['verified']
                call('extract', result / originals[2].name, '--dest', folder / f'read-{n}')
                assert snapshot(folder / f'read-{n}' / 'vols') == contents
                if len(remove) == 1:
                    target = source_dir / originals[remove[0]].name
                    call('repair', src, '--output', target)
                    assert snapshot(source_dir) == {**before, target.name: hashes[remove[0]]}
            proof['rar3'][prefix] = dict(sha256=hashes, contents=contents, reconstructed=4,
                                         single=3, insufficient='rejected')

    # Wait for the process-owned staging directory before interrupting.
    if sys.platform.startswith('linux'):
        folder = root / 'interrupt'
        parts, revs, _ = fixture(folder, 19, 2048)
        for i in (0, 4):
            parts[i].unlink()
        before = snapshot(folder)
        target = folder / 'recovered'
        proc = subprocess.Popen([exe, 'repair', revs[1], '--group', '--output', target, '--json'],
                                cwd=root, env=env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + 30
            while not list(folder.glob('.taba-*')):
                assert time.monotonic() < deadline and proc.poll() is None
                time.sleep(.001)
            proc.send_signal(signal.SIGINT)
            out, err = proc.communicate(timeout=20)
            assert not err and proc.returncode == 130 and json.loads(out)['status'] == 'cancelled', (out, err)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        assert not target.exists() and snapshot(folder) == before
        proof['cancelled'] = 'unchanged'
    proof.update(all_data_sha256=list(expected.values()), extracted_sha256=digest)
    print(json.dumps(proof))
