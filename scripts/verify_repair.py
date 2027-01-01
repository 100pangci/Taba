"""用已安装的 RAR 创建单卷损坏样本；不在缺少工具时把模拟结果当通过。"""
import hashlib
import json
import os
import random
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


exe = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory(prefix='taba-repair-') as tmp:
    # Keep the user runtime (including targets.lock) outside the directory
    # whose contents must match the repair deliveries exactly.
    root = Path(tmp) / 'archives'
    root.mkdir(mode=0o700)
    env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_STATE_HOME=tmp,
               XDG_RUNTIME_DIR=tmp, USERPROFILE=tmp)

    def invoke(*args, ok=True):
        result = subprocess.run([exe, *args, '--json'], cwd=root, env=env,
                                input=b'', capture_output=True, timeout=60)
        assert not result.stderr and b'\x1b' not in result.stdout
        data = json.loads(result.stdout)
        assert data['schema_version'] == 1 and data['command'] == args[0]
        assert (result.returncode == 0) == ok, data
        return data['data'] if ok else data['error']

    engine = invoke('engines')['rar']
    if not engine.get('repair'):
        raise SystemExit('没有已探测到修复命令的 RAR 引擎')
    tool = Path(engine['path']).resolve(strict=True)
    source = root / '驱动 文件.inf'
    source.write_bytes(bytes(range(256)) * 512)
    original = root / '完好.rar'
    damaged = root / '损坏.rar'
    target = root / '验证通过.rar'
    for recovery in [True, False]:
        path = original if recovery else root / '无记录.rar'
        subprocess.run([tool, 'a', '-cfg-', '-m0', '-idq', *(['-rr10p'] if recovery else []),
                        '--', path.name, source.name], cwd=root, env=env, check=True,
                       input=b'', capture_output=True, timeout=30)
        broken = bytearray(path.read_bytes())
        broken[1054] ^= 0x55
        bad = damaged if recovery else root / '无记录损坏.rar'
        bad.write_bytes(broken)
        before = digest(bad)
        invoke('test', bad, ok=False)
        if recovery:
            invoke('repair', bad, '--output', target)
            invoke('test', target)
            invoke('extract', target, '--dest', root / '读取')
            assert digest(root / '读取' / source.name) == digest(source)
            assert digest(target) == digest(original)
            assert invoke('repair', bad, '--output', target, ok=False)['code'] == 'conflict'
            assert digest(target) == digest(original)
        else:
            failure = root / '未通过.rar'
            invoke('repair', bad, '--output', failure, ok=False)
            assert not failure.exists()
        assert digest(bad) == before
    assert not [p for p in root.iterdir() if p.is_dir() and p.name != '读取'], list(root.iterdir())
    summary = {'rar': engine['version'], 'original': digest(original),
               'repaired': digest(target), 'source_unchanged': True,
               'conflict': 'refused', 'bad_crc_without_record': 'not delivered'}

    if sys.platform.startswith('linux'):
        assert engine['reconstruct_one']
        payload = root / 'data.bin'
        payload.write_bytes(random.Random(42).randbytes(650000))
        subprocess.run([tool, 'a', '-cfg-', '-m0', '-idq', '-v128k', '-rv1', '--',
                        '组 A.rar', payload.name], cwd=root, env=env, check=True,
                       input=b'', capture_output=True, timeout=30)
        volumes = sorted(root.glob('组 A.part*.rar'))
        rev, = root.glob('组 A.part*.rev')
        assert len(volumes) >= 4
        for missing in (1, 2):
            case = root / str(missing)
            case.mkdir()
            for member in [rev, *volumes]:
                if member not in volumes[1:1 + missing]:
                    shutil.copyfile(member, case / member.name)
            (case / '组 B.part1.rar').write_bytes(b'unrelated')
            before = {p: digest(p) for p in case.iterdir()}
            target = case / volumes[1].name
            invoke('repair', case / rev.name, '--output', target, ok=missing == 1)
            assert all(digest(p) == h for p, h in before.items())
            if missing == 1:
                assert digest(target) == digest(volumes[1])
                assert invoke('test', case / volumes[2].name)['verified']
                assert invoke('repair', case / rev.name, '--output', target, ok=False)['code'] == 'conflict'
                assert digest(target) == digest(volumes[1])
                summary['reconstructed_sha256'] = digest(target)
                target.unlink()
            assert set(case.iterdir()) == set(before)
        summary.update(two_missing='refused', original_members_preserved=True, whole_group_verified=True)
    print(json.dumps(summary))
