"""Use the approved NSIS and LZH fixtures. Extract only, never run their contents."""
from pathlib import Path
import hashlib
import json
import os
import subprocess
import sys
import tempfile

exe = Path(sys.argv[1]).resolve(strict=True)
samples = Path(sys.argv[2]).resolve(strict=True)


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def check(name, flags, skip, renamed):
    source = samples / name
    before = digest(source)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_STATE_HOME=tmp, TMPDIR=tmp)
        dest = root / 'output'

        def invoke(*args):
            p = subprocess.run([exe, 'extract', source, '--dest', dest, '--json', *args],
                               cwd=root, env=env, input=b'', capture_output=True, timeout=60)
            assert not p.stderr
            return p.returncode, json.loads(p.stdout)

        code, strict = invoke()
        assert code and strict['error']['code'] in ('ambiguous', 'unsafe_path') and not dest.exists()
        code, preview = invoke(*flags, '--plan')
        assert code == 0 and not dest.exists(), preview.get('error')
        assert invoke(*flags, '--plan') == (code, preview)
        plan = preview['data']
        assert len(plan['skipped']) == skip and len(plan['renamed']) == renamed
        outputs = {item['output'] for item in plan['mapped']}
        assert len(outputs) == len(plan['mapped'])
        code, result = invoke(*flags)
        assert code == (4 if skip else 0), (code, result.get('error'))
        assert result['status'] == ('partial' if skip else 'ok')
        report = result['data']
        assert len(report['skipped']) == skip and len(report['renamed']) == renamed
        assert set(report['completed']) == outputs
        assert all((dest / name).exists() for name in outputs)
        assert not any(p.is_symlink() for p in dest.rglob('*'))
        if name.endswith('.lzh'):
            assert outputs == {'dir', 'dir2', 'file1', 'file2'}
            assert all('symlink' in p for p in report['skipped'])
        elif renamed:
            assert '$PLUGINSDIR/modern-header (2).bmp' in outputs
            assert '$PLUGINSDIR/modern-header.bmp' in outputs
        snapshot = {p: digest(p) for p in dest.rglob('*') if p.is_file()}
        code, repeated = invoke(*flags)
        assert code and repeated['error']['code'] == 'conflict'
        assert snapshot == {p: digest(p) for p in dest.rglob('*') if p.is_file()}
        assert digest(source) == before and not list(root.rglob('.taba-*'))
        # Repeat the same policy under smart layout. The full target, skips
        # and relative outputs must match the preview, even with duplicates.
        dest = root / "smart"
        code, blocked = invoke("--smart", "--plan")
        assert code and blocked["error"]["code"] in ("ambiguous", "unsafe_path")
        code, response = invoke(*flags, "--smart", "--plan")
        assert code == 0 and not dest.exists(), response.get("error")
        smart = response["data"]
        target = Path(smart["target"])
        assert target.parent == dest and not smart["collisions"]
        assert {m["output"] for m in smart["mappings"]} == outputs
        assert len(smart["skipped"]) == skip
        code, written = invoke(*flags, "--smart")
        assert code == (4 if skip else 0), written.get("error")
        assert written["status"] == result["status"]
        assert set(written["data"]["completed"]) == outputs
        assert len(written["data"]["skipped"]) == skip
        assert not any(p.is_symlink() for p in dest.rglob("*"))
        assert {p: digest(p) for p in target.rglob("*") if p.is_file()} == {
            target / p.relative_to(root / "output"): value for p, value in snapshot.items()
        }
        assert digest(source) == before and not list(root.rglob(".taba-*"))
        print(name, flags, result['status'], len(outputs), 'skipped', skip, 'renamed', renamed, 'strict+smart')


check('installer-nsis.exe', ['--duplicates', 'rename'], 0, 1)
check('installer-nsis.exe', ['--duplicates', 'skip'], 1, 0)
check('lha_lh7.lzh', ['--skip-links'], 2, 0)
