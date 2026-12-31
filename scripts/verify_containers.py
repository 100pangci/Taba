"""生成不含可执行代码的 CAB、CPIO、AR、ISO、WIM、ZIP 容器，验证选择提取。"""
from pathlib import Path
import json
import struct
import subprocess as sp
import sys
import tempfile
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)
files = {'driver.inf': b'driver', 'driver.cat': b'catalog', 'other.txt': b'other'}


def cabinet():
    # 单文件夹、单个未压缩数据块的 MS-CAB，目录采用相对偏移。
    entries = bytearray()
    data = bytearray()
    for name, content in files.items():
        entries.extend(struct.pack('<IIHHHH', len(content), len(data), 0, 0x5821, 0, 0x20))
        entries.extend(name.encode() + b'\0')
        data.extend(content)
    offset = 44 + len(entries)
    header = struct.pack('<4sIIIIIBBHHHHH', b'MSCF', 0, offset + 8 + len(data), 0, 44, 0,
                         3, 1, 1, len(files), 0, 1, 0)
    return header + struct.pack('<IHH', offset, 1, 0) + entries + struct.pack('<IHH', 0, len(data), len(data)) + data


def run(*args):
    p = sp.run([exe, *args, '--json'], capture_output=True, input=b'', timeout=30)
    doc = json.loads(p.stdout)
    assert not p.stderr and not p.returncode, doc['error']
    return doc['data']


failed = []
with tempfile.TemporaryDirectory(prefix='taba-containers-') as tmp:
    root = Path(tmp)
    source = root / 'source'
    source.mkdir()
    for name, content in files.items():
        (source / name).write_bytes(content)
    (root / 'driver.cab').write_bytes(cabinet())
    (root / 'wrong.zip').write_bytes(cabinet())
    (root / 'no-extension').write_bytes(cabinet())
    for ext in ('apk', 'jar'):
        with zipfile.ZipFile(root / ('sample.' + ext), 'w') as z:
            for name in files:
                z.write(source / name, name)
    sp.run(['ar', 'rc', root / 'sample.ar', *files], cwd=source, check=True)
    (root / 'sample.cpio').write_bytes(sp.check_output(['cpio', '-o', '-H', 'newc'], cwd=source, input='\n'.join(files).encode() + b'\n'))
    sp.run(['xorriso', '-as', 'mkisofs', '-quiet', '-J', '-o', root / 'sample.iso', source], check=True)
    sp.run(['7z', 'a', '-twim', root / 'sample.wim', *files], cwd=source, stdout=sp.DEVNULL, check=True)
    for path in sorted(root.iterdir()):
        if not path.is_file():
            continue
        try:
            data = run('list', path)
            names = {Path(e['path']).name.lower(): e['path'] for e in data['entries']}
            assert run('test', path)['verified']
            dest = root / ('out-' + path.name)
            run('extract', path, '--entry', names['driver.inf'], '--entry', names['driver.cat'], '--dest', dest)
            assert {p.name.lower(): p.read_bytes() for p in dest.rglob('*') if p.is_file()} == {n: files[n] for n in ('driver.inf', 'driver.cat')}
            print(path.name, data['format'], 'OK')
        except (AssertionError, KeyError) as e:
            failed.append(path.name)
            print(path.name, e)
if failed:
    raise SystemExit('失败：' + ', '.join(failed))
