"""Exercise KWrite, Taba process loss, stale write-back and read-only RAR.

Launch under isolated-kde.sh. The editor, clipboard, profiles, edits, unpacked
layers and temp files are private to this test, including the abrupt exit.
"""
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import signal
import sys
import time
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def press(*chord):
    offset = t.trace.stat().st_size
    t.key(*chord)
    return offset


def reference(source):
    with zipfile.ZipFile(io.BytesIO(source)) as z:
        assert z.testzip() is None and z.namelist() == ['doc.txt']
        return z.read('doc.txt')


def fixture():
    with zipfile.ZipFile(inner, 'w') as z:
        z.writestr('doc.txt', b'Hello\n')
    if readonly:
        rar = Path(json.loads(t.run(t.exe, 'engines', '--json'))['data']['rar']['path']).resolve(strict=True)
        t.run(rar, 'a', '-cfg-', '-idq', '-ep', '--', outer, inner, cwd=t.home)
        independent = t.home/'independent'
        independent.mkdir()
        t.run(rar, 'x', '-cfg-', '-idq', '-o-', '-p-', '--', outer, 'inner.zip', str(independent)+'/')
        material = (independent/'inner.zip').read_bytes()
        assert material == inner.read_bytes() and reference(material) == b'Hello\n'
    else:
        with zipfile.ZipFile(outer, 'w') as z:
            z.writestr('inner.zip', inner.read_bytes())
            z.writestr('other', b'sentinel')
    return sha(outer)


def reopen():
    offset = press('Control_L+e')
    t.frame('Reopen@', 'Reveal@', kind='layout', offset=offset)
    offset = press('Return')
    return t.frame('SaveCopy@', 'Later@', kind='layout', offset=offset)


def export():
    offset = press('Right', 'Return')  # Save copy, adjacent to Later
    t.frame('field=path', offset=offset)
    target = t.work/'doc.txt'
    assert not target.exists()
    t.key('Return')
    lab.wait(lambda: target.is_file() and sha(target) == sha(doc), 'independent copy')
    t.frame('busy=false', 'depth=0')
    assert doc.read_bytes() == target.read_bytes() == edited
    return sha(target)


with lab.Desktop(*sys.argv[1:4]) as t:
    case = sys.argv[4]
    assert case in ['conflict', 'rar-export']
    readonly = case == 'rar-export'
    temp = t.home/'scratch'
    temp.mkdir()
    t.env['TMPDIR'] = str(temp)
    outer = t.work/('outer.rar' if readonly else 'outer.zip')
    inner = t.home/'inner.zip'
    initial = fixture()
    store = t.home/'state/taba/edits'
    t.launch()
    for _ in range(2):
        offset = press('Home', 'Down', 'Return')
        t.frame('depth=0', 'busy=false', 'loading=false', offset=offset)
        time.sleep(.4)
    t.key('Home', 'Down', 'Return')
    doc = lab.wait(lambda: next(store.glob('doc-*/document.txt'), None), 'private KWrite document')
    assert doc.read_bytes() == b'Hello\n'
    first = doc.stat()
    time.sleep(1.7)
    if not t.wayland:
        editor = lab.wait(lambda: next((w for w in t.windows() if w.get_wm_class() and
                          'kwrite' in w.get_wm_class()[0].lower()), None), 'KWrite window')
        t.activate(editor)
    t.key('Control_L+Home', 'Delete', 'a', 'Control_L+s')
    lab.wait(lambda: doc.read_bytes() == b'aello\n', 'KWrite saved')
    layout = t.frame('Later@', 'SaveCopy@', kind='layout')
    assert ('WriteBack@' in layout) != readonly
    assert sha(outer) == initial and doc.stat().st_size == first.st_size
    replaced = doc.stat().st_ino != first.st_ino
    [live] = temp.rglob('.taba-*')
    identity = live.stat().st_ino
    listed = json.loads(t.run(t.exe, 'list', outer, '--inner', 'inner.zip', '--json'))
    assert listed['status'] == 'ok' and live.stat().st_ino == identity
    [layer] = [p for p in live.iterdir() if p.name.isdigit()]
    assert layer.read_bytes() == inner.read_bytes()
    assert list(temp.rglob('.taba-*')) == [live]
    print(case, 'modified, no write before consent, concurrent reader pinned, replaced', replaced, flush=True)
    if readonly:
        edited = b'aello\n'
        t.key('Control_L+q')
        time.sleep(.7)
        if not t.wayland:
            t.activate(t.win)
        t.frame('active=true', 'depth=1')
        assert 'WriteBack@' not in t.frame('SaveCopy@', kind='layout')
        expected = initial
    else:
        # Kill only the GPUI child. Save again in the still-running editor.
        t.app.kill()
        assert t.app.wait(timeout=5) == -signal.SIGKILL
        edited = b'bello\n'
        t.key('Control_L+Home', 'Delete', 'b', 'Control_L+s')
        lab.wait(lambda: doc.read_bytes() == edited, 'save with Taba stopped')
        t.key('Control_L+q')
        time.sleep(.7)
        assert sha(outer) == initial
        [abandoned] = temp.rglob('.taba-*')
        assert (abandoned/'0').read_bytes() == inner.read_bytes()
        t.trace.write_bytes(b'')
        t.launch()
        assert 'WriteBack@' in reopen()
        print('recovered after editor outlived Taba', flush=True)
        # A valid replacement with matching size and timestamp.
        old = outer.stat()
        other = outer.with_suffix('.next')
        with zipfile.ZipFile(other, 'w') as z:
            z.writestr('inner.zip', inner.read_bytes())
            z.writestr('other', b'external')
        os.utime(other, ns=(old.st_atime_ns, old.st_mtime_ns))
        assert other.stat().st_size == old.st_size and sha(other) != initial
        other.replace(outer)
        expected = sha(outer)
        offset = press('Left', 'Return')
        t.frame('busy=false', 'loading=false', 'depth=1', offset=offset)
        answer = t.frame('Ok@', kind='layout', offset=offset)
        assert 'WriteBack@' not in answer
        with zipfile.ZipFile(outer) as z:
            assert reference(z.read('inner.zip')) == b'Hello\n' and z.read('other') == b'external'
        assert sha(outer) == expected and doc.read_bytes() == edited
        print('external replacement retained, pending edit intact', flush=True)
        t.key('Escape')
        t.frame('depth=0', 'focus=List')
        reopen()
    digest = export()
    t.quit()
    assert sha(outer) == expected and sha(doc) == digest
    assert len(list(store.glob('doc-*'))) == 1
    assert not list(temp.rglob('.taba-*')), 'verified read-only layer leaked after restart'
    result = dict(backend=t.backend, case=case, editor_replaced_inode=replaced,
                  original_preserved=True, retained_edits=1, exported_sha256=digest,
                  crash_stages=len(list(temp.rglob('.taba-*'))), elf=sha(t.exe))
    (t.out/'recovery.json').write_text(json.dumps(result, indent=2)+'\n')
    print(json.dumps(result))
