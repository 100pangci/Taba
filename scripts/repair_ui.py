"""在界面驱动的临时目录生成带恢复记录的损坏单卷。"""
import hashlib
import json
import subprocess


def prepare(work, evidence):
    root = work.parent
    payload = root / 'driver.inf'
    payload.write_bytes(bytes(range(256)) * 512)
    original = root / 'original.rar'
    subprocess.run(['rar', 'a', '-cfg-', '-m0', '-idq', '-rr10p', '--',
                    original.name, payload.name], cwd=root, check=True,
                   input=b'', capture_output=True, timeout=30)
    damaged = bytearray(original.read_bytes())
    damaged[1054] ^= 0x55
    source = work / 'broken.rar'
    source.write_bytes(damaged)
    output = work / 'broken.repaired.rar'

    def verify():
        assert source.read_bytes() == damaged
        assert output.read_bytes() == original.read_bytes()
        (evidence / 'repair.json').write_text(json.dumps({
            'source': hashlib.sha256(damaged).hexdigest(),
            'repaired': hashlib.sha256(output.read_bytes()).hexdigest(),
            'original': hashlib.sha256(original.read_bytes()).hexdigest(),
        }))
        return {'source_unchanged': True, 'repair_verified': True}

    return verify


def prepare_recovery(work, evidence):
    """The sole REV is part1. Only the middle data volume is missing."""
    import os
    import random
    import shutil
    root = work.parent
    payload = root / 'letters.bin'
    payload.write_bytes(random.Random(502).randbytes(300000))
    subprocess.run(['rar', 'a', '-cfg-', '-m0', '-idq', '-v128k', '-rv1', '--',
                    'Archive.rar', payload.name], cwd=root, env=dict(os.environ, HOME=str(root)),
                   timeout=30, input=b'', capture_output=True, check=True)
    for member in ('Archive.part1.rar', 'Archive.part1.rev', 'Archive.part3.rar'):
        shutil.copyfile(root / member, work / member)
    (work / 'Archive2.part2.rar').write_bytes(b'other group')

    def digests():
        return {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in work.iterdir()}

    original = digests()
    missing = 'Archive.part2.rar'
    repaired = hashlib.sha256((root / missing).read_bytes()).hexdigest()

    def verify(cancelled):
        now = digests()
        if cancelled:
            assert now == original
            return
        assert now == {**original, missing: repaired}
        proof = dict(source_unchanged=True, missing=missing, cancelled_first=True, sha256=now)
        (evidence / 'recovery.json').write_text(json.dumps(proof, indent=2) + '\n')
        return proof

    return verify


def prepare_partial(work, evidence, multi):
    import os
    import shutil
    root = work.parent
    files = ['a.txt', 'b.txt', 'c.txt']
    for n, name in enumerate(files):
        (root / name).write_bytes(bytes([n + 1]) * 50000)
    options = ['-rv2', '-v64k'] if multi else []
    subprocess.run(['rar', 'a', '-cfg-', '-idq', '-m0', '-ds', *options, '--', 'set.rar', *files],
                   cwd=root, env=dict(os.environ, HOME=str(root)), input=b'', capture_output=True,
                   timeout=30, check=True)
    if multi:
        for name in ('set.part2.rar', 'set.part1.rev', 'set.part2.rev'):
            shutil.copyfile(root / name, work / name)
        output = work / 'set.recovered'
        expected = {p.name: p.read_bytes() for p in root.glob('set.part*.rar')}
        assert len(expected) == 3
        entry = 'set.part1.rev'
    else:
        data = bytearray((root / 'set.rar').read_bytes())
        data[data.index(bytes([2]) * 1024) + 1024] ^= 1
        entry = 'damaged.rar'
        (work / entry).write_bytes(data)
        output = work / 'damaged.salvaged'
        expected = {p.name: p.read_bytes() for p in root.glob('[ac].txt')}
        assert len(expected) == 2

    before = {p.name: p.read_bytes() for p in work.iterdir()}

    def verify(cancel):
        assert all((work / name).read_bytes() == data for name, data in before.items())
        assert {p.name for p in work.iterdir()} == set(before) | (set() if cancel else {output.name})
        if cancel:
            return
        assert {p.name: p.read_bytes() for p in output.iterdir()} == expected
        proof = dict(preserved=True, cancelled_first=True, verified_sha256=sorted(
            hashlib.sha256(p.read_bytes()).hexdigest() for p in output.iterdir()))
        if multi:
            proof['original_sha256'] = sorted(hashlib.sha256(data).hexdigest() for data in expected.values())
            assert proof['original_sha256'] == proof['verified_sha256']
        (evidence / 'checked.json').write_text(json.dumps(proof) + '\n')
        return {'preserved': True, 'cancelled_first': True, 'multi' if multi else 'salvage': True}
    return entry, output, verify
