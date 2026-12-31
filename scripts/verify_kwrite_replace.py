"""Exercise KWrite's overwrite and native rename/save on a nested edit.

Run with isolated-kde.sh and x11. The native file chooser coordinates are
for that private 1800×1050 display, not for a live desktop.
"""
import importlib.util
import io
import json
from pathlib import Path
import sys
import time
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def package_document(outer):
    with zipfile.ZipFile(outer) as wrapper:
        assert wrapper.testzip() is None
        assert wrapper.namelist() == ['inner.zip', 'other']
        assert wrapper.read('other') == b'sentinel'
        with zipfile.ZipFile(io.BytesIO(wrapper.read('inner.zip'))) as inner:
            assert inner.testzip() is None
            assert inner.namelist() == ['doc.txt']
            return inner.read('doc.txt')


def save_as(t, editor, target, expected, label):
    keys = ['minus' if character == '-' else 'period' if character == '.' else character
            for character in target.name]
    t.key('Control_L+Shift_L+s')
    time.sleep(1.3)
    t.key('Control_L+a', *keys, 'Return')
    time.sleep(.5)
    if not target.is_file() or target.read_bytes() != expected:
        time.sleep(.6)
        t.key('Left', 'Return')
    lab.wait(lambda: target.is_file() and target.read_bytes() == expected, label)
    time.sleep(.6)
    t.activate(editor)


if len(sys.argv) != 4 or sys.argv[3] != "x11":
    raise SystemExit("Use isolated-kde.sh with verify_kwrite_replace.py EXE OUT x11")


with lab.Desktop(*sys.argv[1:4]) as t:
    geometry = t.screen.get_geometry()
    assert (geometry.width, geometry.height) == (1800, 1050)
    assert not any(t.out.iterdir())
    outer = t.work / 'outer.zip'
    inner_buffer = io.BytesIO()
    with zipfile.ZipFile(inner_buffer, 'w') as inner:
        inner.writestr('doc.txt', b'Hello\n')
    with zipfile.ZipFile(outer, 'w') as wrapper:
        wrapper.writestr('inner.zip', inner_buffer.getvalue())
        wrapper.writestr('other', b'sentinel')
    original = package_document(outer)
    assert original == b'Hello\n'

    t.launch()
    for _ in range(2):
        boundary = t.trace.stat().st_size
        t.key('Home', 'Down', 'Return')
        t.frame('depth=0', 'loading=false', offset=boundary)
        time.sleep(.6)
    t.key('Home', 'Down', 'Return')
    store = t.home / 'state/taba/edits'
    path = lab.wait(lambda: next(store.glob('doc-*/document.txt'), None), 'private package edit')
    assert path.read_bytes() == original
    time.sleep(1.8)
    editor = lab.wait(lambda: next((window for window in t.windows()
                           if window.get_wm_class() and 'kwrite' in window.get_wm_class()[0].lower()), None),
                          'KWrite window')
    t.activate(editor)

    initial_inode = path.stat().st_ino
    boundary = t.trace.stat().st_size
    t.key('Control_L+Home', 'Delete', 'a', 'Control_L+s')
    in_place = b'aello\n'
    lab.wait(lambda: path.read_bytes() == in_place, 'KWrite in-place save')
    in_place_inode = path.stat().st_ino
    assert in_place_inode == initial_inode
    assert package_document(outer) == original
    t.frame('WriteBack@', kind='layout', offset=boundary)

    stage = path.with_name('kwrite-replacement-source.txt')
    save_as(t, editor, stage, in_place, 'KWrite Save As staging copy')
    assert path.stat().st_ino == in_place_inode
    assert package_document(outer) == original

    boundary = t.trace.stat().st_size
    t.key('Control_L+Home', 'Delete', 'b', 'Control_L+s')
    replacement = b'bello\n'
    time.sleep(.7)
    lab.wait(lambda: stage.read_bytes() == replacement, 'KWrite staging document save')
    save_as(t, editor, path, replacement, 'KWrite overwrite of tracked edit')
    overwrite_inode = path.stat().st_ino
    assert stage.read_bytes() == replacement
    assert package_document(outer) == original
    if overwrite_inode == in_place_inode:
        # KTextEditor opens a writable local file in place, even on Save As.
        # Use the file chooser's Rename action to retain the old document
        # before saving a new inode under the original name.
        backup = path.with_name("saved-before.txt")
        t.key("Control_L+Home", "Delete", "c", "Control_L+Shift_L+s")
        time.sleep(1.3)
        t.click(286, 129)
        t.key("F2")
        time.sleep(1.3)
        t.key("Control_L+a", *"saved", "minus", *"before", "period", *"txt", "Return")
        time.sleep(1.3)
        lab.wait(lambda: backup.exists() and not path.exists(), "native chooser keeps the previous file")
        assert backup.stat().st_ino == in_place_inode and backup.read_bytes() == replacement
        boundary = t.trace.stat().st_size
        t.click(421, 412)
        t.key("Control_L+a", *"document", "period", *"txt", "Return")
        time.sleep(1.3)
        if not path.exists():
            # KWrite asks whether to save a document moved on disk.
            t.click(672, 234)
            time.sleep(.6)

        replacement = b"cello\n"
        lab.wait(lambda: path.exists() and path.read_bytes() == replacement, "new document saved by KWrite")
        t.activate(editor)
    replacement_inode = path.stat().st_ino
    assert replacement_inode != in_place_inode
    assert package_document(outer) == original
    time.sleep(1.8)
    t.frame('WriteBack@', kind='layout', offset=boundary)

    t.key('Control_L+q')
    time.sleep(.7)
    t.activate(t.win)
    t.frame('active=true', 'depth=1')
    t.frame('WriteBack@', kind='layout')
    t.key('Left', 'Return')
    lab.wait(lambda: package_document(outer) == replacement, 'nested package write-back')
    t.frame('depth=0', 'loading=false', 'busy=false')
    assert package_document(outer) == replacement
    assert stage.read_bytes() == b'bello\n'
    if overwrite_inode == in_place_inode:
        assert backup.read_bytes() == b'bello\n'
    t.quit()

    result = {
        'backend': t.backend,
        'save_as_overwrite_changed_inode': overwrite_inode != in_place_inode,
        'in_place_save_preserved_inode': in_place_inode == initial_inode,
        'replacement_save_replaced_inode': replacement_inode != in_place_inode,
        'replacement_save_mechanism': ('native chooser rename followed by KWrite Save As'
                                      if overwrite_inode == in_place_inode else 'KWrite Save As overwrite'),
        'staging_document_created_by_kwrite': stage.read_bytes() == b'bello\n',
        'independent_nested_zip_readback': package_document(outer).decode().strip(),
        'outer_sentinel_preserved': True,
    }
    (t.out / 'kwrite-replace.json').write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps(result))
