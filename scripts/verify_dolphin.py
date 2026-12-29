"""Exercise file objects through the actual KDE file manager on either backend."""
import hashlib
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


def files(root):
    return {p.relative_to(root).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest() if p.is_file() else None
            for p in root.rglob('*') if p.name != '.directory'}


def press(*keys):
    boundary = t.trace.stat().st_size
    t.key(*keys)
    return boundary


def enter():
    boundary = press('Home', 'Down', 'Return')
    t.frame('loading=false', 'depth=0', offset=boundary)
    time.sleep(.5)


def packet():
    nested = io.BytesIO()
    with zipfile.ZipFile(nested, 'w') as z:
        z.writestr('tree/empty/', b'')
        z.writestr('tree/中文 #%.txt', b'contents')
        z.writestr('driver.inf', b'selected')
        z.writestr('skip.txt', b'unselected')
    source = t.work / 'outer.zip'
    with zipfile.ZipFile(source, 'w') as z:
        z.writestr('inner.zip', nested.getvalue())
    return source


def validate(dest):
    expected = {'tree': None, 'tree/empty': None,
                'tree/中文 #%.txt': hashlib.sha256(b'contents').hexdigest(),
                'driver.inf': hashlib.sha256(b'selected').hexdigest()}
    lab.wait(lambda: files(dest) == expected, 'selected file and empty directory hashes', timeout=12)


def copy_out():
    enter()
    enter()
    t.key('Home', 'Down', 'space', 'Down', 'space')
    t.frame('marked=2')
    offset = press('Control_L+c')
    t.offers('published', offset)
    t.key('BackSpace', 'BackSpace')
    t.frame('rows=1', kind='layout')
    t.focus('dolphin')
    t.key('Control_L+v')
    validate(recipient)
    print('first paste exact match', flush=True)
    second = t.home / 'again'
    second.mkdir()
    # Enter a fresh folder in the same manager. Never put a text path on
    # the clipboard, which would take ownership away from Taba.
    address(second)
    t.key('Control_L+v')
    validate(second)
    print('second paste exact match', flush=True)
    offset = press('Control_L+a', 'Control_L+c')
    t.offers('released', offset)
    t.focus('taba')
    offset = press('Control_L+v')
    t.offers('read', offset)
    t.frame('field=name', 'depth=1')
    print('clipboard takeover and paste-in', flush=True)
    t.key('Escape')


def address(path):
    t.key('Control_L+l')
    for ch in str(path):
        t.key({'/': 'slash', '.': 'period', '-': 'minus'}.get(ch, 'Shift_L+' + ch.lower() if ch.isupper() else ch))
    t.key('Return')
    time.sleep(.7)


def drag(start, end, cancel=False, copy=True, tag=None):
    x, y = start
    dx, dy = end
    t.move(x, y)
    time.sleep(.2)
    code = t.d.keysym_to_keycode(lab.XK.string_to_keysym('Control_L'))
    if copy:
        lab.xtest.fake_input(t.d, lab.X.KeyPress, code)
        t.d.sync()
    try:
        t.button(True)
        for i in range(1, 15):
            t.move(x + i, y)
            time.sleep(.02)
        time.sleep(.55)
        for i in range(1, 31):
            t.move(x + (dx-x)*i/30, y + (dy-y)*i/30)
            time.sleep(.035)
        time.sleep(.6)
        if tag:
            t.capture(tag, '940x95+24+' + str(46 * t.wayland))
        if cancel:
            t.key('Escape')
        t.button(False)
    finally:
        if copy:
            lab.xtest.fake_input(t.d, lab.X.KeyRelease, code)
            t.d.sync()
    time.sleep(.8)


def drag_out():
    enter()
    enter()
    t.key('Home', 'Down', 'space', 'Down', 'space')
    t.frame('marked=2')
    print(t.latest('layout'), flush=True)
    offset = t.trace.stat().st_size
    drag((89, 194 + 46 * t.wayland), (1520, 486))
    t.offers('published', offset)
    t.offers('finished', offset)
    validate(recipient)
    print('native drag exact match', flush=True)
    t.focus('taba')


def independent(archive, expected, label):
    destination = t.home / ('independent-' + label)
    t.run('7z', 't', '-bd', '-y', '--', archive)
    t.run('7z', 'x', '-bd', '-y', '-o' + str(destination), '--', archive)
    assert files(destination) == expected, (label, len(files(destination)), len(expected))
    if archive.suffix == '.zip':
        with zipfile.ZipFile(archive) as z:
            assert z.testzip() is None and len(z.namelist()) == len(set(z.namelist()))


def drop_here(create=False):
    t.focus('dolphin')
    if create:
        t.key('Control_L+a')
    offset = t.trace.stat().st_size
    drag((1255, 124 + 46 * t.wayland), (435, 440), copy=False)
    t.offers('drop', offset)
    t.focus('taba')
    return offset


def drag_create(fmt):
    wanted = files(recipient)
    offset = drop_here(True)
    t.frame('field=name', 'depth=1', offset=offset)
    if fmt == '7z':
        t.key('Tab', 'Tab', 'Tab')
        t.frame('field=format')
        t.key('Right')
        t.frame('field=format')
        for field in ('browse', 'path', 'name'):
            offset = press('Shift_L+Tab')
            t.frame('field=' + field, offset=offset)
    target = t.work / ('to.' + fmt)
    t.key('Return')
    lab.wait(target.exists, 'created ' + fmt)
    t.frame('loading=false', 'busy=false', 'depth=1')
    t.key('Escape')
    t.frame('depth=0')
    independent(target, wanted, 'created')
    print('created two directories', fmt, flush=True)
    original = target.read_bytes()
    t.key('End', 'Return')
    t.frame('rows=2', kind='layout')
    time.sleep(.5)
    extra = t.home / 'plus'
    (extra / 'more/empty').mkdir(parents=True)
    (extra / 'more/v.txt').write_bytes(b'additional')
    t.focus('dolphin')
    address(extra)
    offset = drop_here()
    t.frame('Apply@', kind='layout', offset=offset)
    t.key('Right', 'Return')
    lab.wait(lambda: target.read_bytes()!=original, 'directory appended')
    t.frame('rows=3', kind='layout',offset=offset)
    t.frame('busy=false','loading=false','depth=0')
    wanted.update(files(extra))
    independent(target, wanted, 'added')
    print('appended directory with empty child', flush=True)
    enter()
    t.frame('rows=1', kind='layout')
    t.focus('dolphin')
    replacement = t.home / 'changes'
    replacement.mkdir()
    (replacement / 'common.txt').write_bytes(b'new content')
    address(replacement)
    t.key('Control_L+a', 'Control_L+c')
    t.focus('taba')
    original = target.read_bytes()
    for action in ('cancel', 'replace'):
        offset = press('Control_L+v')
        t.offers('read', offset)
        t.frame('Apply@', kind='layout', offset=offset)
        if action == 'cancel':
            t.key('Escape')
            t.frame('depth=0')
            assert target.read_bytes() == original
            print('conflict cancelled untouched', flush=True)
        else:
            t.key('Right', 'Return')
            lab.wait(lambda: target.read_bytes()!=original, 'single replacement')
            t.frame('busy=false','loading=false','depth=0')
    wanted['a/common.txt'] = hashlib.sha256(b'new content').hexdigest()
    independent(target, wanted, 'replaced')
    assert (recipient / 'a/common.txt').read_bytes()==b'a'
    assert (recipient / 'b/common.txt').read_bytes()==b'b'
    print('replaced one member via paste', flush=True)


with lab.Desktop(*sys.argv[1:4]) as t:
    case = sys.argv[4]
    recipient = t.home / 'to'
    recipient.mkdir()
    if case == 'geometry':
        (recipient / 'outer.zip').write_bytes(b'sample')
    elif case in ('create-zip','create-7z'):
        for name in ['a','b']:
            (recipient / name).mkdir()
            (recipient / name / 'common.txt').write_bytes(name.encode())
        (recipient / 'b/empty').mkdir()
    elif case == 'drag-open':
        with zipfile.ZipFile(recipient / 'open.zip', 'w') as z:
            z.writestr('first', b'data')
            z.writestr('second', b'data')
    source = packet()
    original = source.read_bytes()
    t.launch()
    t.dolphin(recipient)
    t.focus('taba')
    if case == 'clipboard':
        copy_out()
    elif case in ('create-zip','create-7z'):
        drag_create(case.split('-')[1])
    elif case == 'drag-out':
        drag_out()
    elif case == 'drag-open':
        t.focus('dolphin')
        before = files(recipient)
        offset = t.trace.stat().st_size
        drag((1255, 124 + 46 * t.wayland), (540, 92 + 46 * t.wayland), copy=False, tag='open-target')
        t.offers('drop', offset)
        t.frame('rows=2',kind='layout',offset=offset)
        assert files(recipient) == before
        print('Dolphin archive opened',flush=True)
        t.focus('taba')
    elif case == 'geometry':
        print(t.latest('layout'))
        t.capture('manager', '705x456+1032+107')
        if t.wayland:
            q = t.spawn(['qdbus-qt6', 'org.kde.KWin', '/KWin', 'org.kde.KWin.queryWindowInfo'], stdout=lab.sp.PIPE)
            time.sleep(.6)
            t.click(400,400)
            result = q.communicate(timeout=6)[0].decode()
            print([line for line in result.splitlines() if line.startswith(('x:', 'y:', 'width:', 'height:', 'resourceClass:'))])
            t.focus('taba')
    assert source.read_bytes() == original
    t.quit()
    print(json.dumps({'backend': t.backend, 'operation': case, 'original_unchanged': True}))
