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
