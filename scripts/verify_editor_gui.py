"""Drive GPUI and the actual KDE text editor, using only disposable profiles."""
import importlib.util
import io
from pathlib import Path
import sys
import time
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def document():
    with zipfile.ZipFile(outer) as wrapper:
        assert wrapper.testzip() is None and wrapper.read('other') == b'sentinel'
        with zipfile.ZipFile(io.BytesIO(wrapper.read('inner.zip'))) as inner:
            assert inner.testzip() is None
            return inner.read('doc.txt')


with lab.Desktop(*sys.argv[1:4]) as t:
    print('desktop', t.backend, flush=True)
    outer = t.work / 'outer.zip'
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w') as inner:
        inner.writestr('doc.txt', b'Hello\n')
    with zipfile.ZipFile(outer, 'w') as wrapper:
        wrapper.writestr('inner.zip', buf.getvalue())
        wrapper.writestr('other', b'sentinel')
    store = t.home / 'state/taba/edits'
    assert set(sys.argv[4:]) <= {'--unavailable-at-start', '--no-watch'}
    unavailable = '--unavailable-at-start' in sys.argv[4:]
    no_watch = '--no-watch' in sys.argv[4:]
    if unavailable:
        store.parent.mkdir(parents=True, exist_ok=True)
        store.write_bytes(b'synthetic unavailable state')
    trace = t.home/'watch.log'
    t.launch(['strace', '-qq', '-f', '-o', trace, '-e', 'trace=inotify_add_watch',
              '-e', 'inject=inotify_add_watch:error=ENOSPC'] if no_watch else ())
    print(t.latest('layout'), flush=True)
    for item in range(2):
        boundary = t.trace.stat().st_size
        t.key('Home', 'Down', 'Return')
        t.frame('depth=0', 'loading=false', offset=boundary)
        time.sleep(.6)
        print(t.latest('layout'), flush=True)
    if unavailable:
        assert store.read_bytes() == b'synthetic unavailable state'
        store.rename(store.with_name('offline'))
    t.key('Home', 'Down', 'Return')
    path = lab.wait(lambda: next(store.glob('doc-*/document.txt'), None), 'private checkout')
    assert path.read_bytes() == document() == b'Hello\n'
    time.sleep(1.8)
    print(t.latest(), flush=True)
    if not t.wayland:
        editor = lab.wait(lambda: next((w for w in t.windows() if w.get_wm_class() and
                          'kwrite' in w.get_wm_class()[0].lower()), None), 'KWrite')
        t.activate(editor)
    t.key('Control_L+Home', 'Delete', 'a', 'Control_L+s')
    lab.wait(lambda: path.read_bytes() == b'aello\n', 'first KWrite save')
    t.frame('depth=1')
    print(t.latest('layout'))
    t.frame('WriteBack@', kind='layout')
    boundary = t.trace.stat().st_size
    t.key('Control_L+Home', 'Delete', 'Shift_L+h', 'Control_L+s')
    lab.wait(lambda: path.read_bytes() == b'Hello\n', 'KWrite reverts to the original')
    def no_changes():
        layout = t.latest('layout', offset=boundary)
        return 'SaveCopy@' in layout and 'Later@' in layout and 'WriteBack@' not in layout
    lab.wait(no_changes, 'reverted content must revoke the write-back button')
    assert document() == b'Hello\n'
    boundary = t.trace.stat().st_size
    t.key('Control_L+Home', 'Delete', 'b', 'Control_L+s')
    lab.wait(lambda: path.read_bytes() == b'bello\n', 'second KWrite save')
    t.frame('WriteBack@', kind='layout', offset=boundary)
    t.key('Control_L+q')
    time.sleep(.7)
    if not t.wayland:
        t.activate(t.win)
    t.frame('active=true', 'depth=1')
    t.frame('WriteBack@', kind='layout')
    print(t.latest('layout'))
    if not t.wayland:
        g = t.win.get_geometry()
        t.capture('editor-review', f'680x62+{g.x+160}+{g.y+347}')
    assert document() == b'Hello\n'
    # After KWrite closes, model a launcher replacing the document with
    # identical bytes. Consent must refer to the latest stable inode.
    before = path.stat().st_ino
    identical = path.with_suffix('.saved')
    identical.write_bytes(path.read_bytes())
    boundary = t.trace.stat().st_size
    identical.replace(path)
    assert path.stat().st_ino != before
    t.frame('WriteBack@', kind='layout', offset=boundary)
    if no_watch:
        assert any('doc-' in line and 'ENOSPC' in line for line in trace.read_text().splitlines())
    t.key('Left', 'Return')
    lab.wait(lambda: document() == b'bello\n', 'verified nested write')
    t.frame('depth=0', 'loading=false', 'busy=false')
    print(t.latest('layout'))
    t.quit()
    print('KWrite repeated save + nested write and independent ZIP checks passed')
