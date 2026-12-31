"""Exercise file objects through the actual KDE file manager on either backend."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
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


def read_selection(*args):
    # Request from the same private X server as Dolphin. Never take
    # ownership or acknowledge a copy on the file manager's behalf.
    lab.sp.run([sys.executable, '-I', Path(__file__).with_name('read_x_selection.py'), *args],
               env=t.dolphin_env or t.env, timeout=45, check=True)


def take_over():
    if case in ('clipboard-large', 'clipboard-ack'):
        # KDirLister may still be filling the view in batches after the
        # paths exist. Refresh before selecting and verify the actual offer.
        t.key('F5')
        time.sleep(3)
    offset = press('Control_L+a', 'Control_L+c')
    if t.backend == 'xwayland-native':
        # KWin only offers a native selection to X clients after focus
        # enters Xwayland. Require ownership loss before Taba asks to paste.
        t.focus('taba')
    t.offers('released', offset)
    if case in ('clipboard-large', 'clipboard-ack') and t.backend in ('xwayland', 'native-xwayland', 'x11'):
        # Ctrl+C can return while Dolphin is still preparing its URI list.
        # Until SelectionClear, an X request can read Taba's previous offer.
        read_selection('--dolphin')
    if t.backend != 'xwayland-native':
        t.focus('taba')


def long_clipboard():
    with zipfile.ZipFile(source) as z:
        wanted = {name: hashlib.sha256(z.read(name)).hexdigest() for name in z.namelist()}
    assert sum(len(name.encode()) for name in wanted) > 48 * 1024
    enter()
    t.key('Control_L+a')
    t.frame('marked=' + str(len(wanted)))
    offset = press('Control_L+c')
    if case == 'clipboard-constrained':
        t.offers('publish-failed', offset, timeout=45)
        assert 'TABA_UI files published' not in t.trace.read_bytes()[offset:].decode(errors='replace')
        assert not files(recipient)
        t.capture('refused')
        t.key('Escape', 'BackSpace')
        return
    t.offers('published', offset, timeout=45)
    t.key('BackSpace')
    t.frame('rows=1', kind='layout')
    t.focus('dolphin')
    t.key('Control_L+v')
    try:
        lab.wait(lambda: len(list(recipient.iterdir())) >= len(wanted),
                 'all clipboard files arrived', timeout=45)
    except AssertionError:
        print('received', len(files(recipient)), 'expected', len(wanted),
              'send failures', t.trace.read_bytes()[offset:].count(b'TABA_UI files send-failed'), flush=True)
        raise
    lab.wait(lambda: files(recipient) == wanted, 'long clipboard hashes')
    if case == 'clipboard-ack':
        assert t.backend == 'native-xwayland'
        read_selection('--delayed')
        print('delayed property acknowledgements verified', flush=True)
    elif t.backend in ('xwayland', 'native-xwayland', 'x11'):
        read_selection()
    take_over()
    offset = press('Control_L+v')
    t.offers('read', offset)
    t.frame('field=name', 'depth=1')
    # Verify the return leg by building and independently extracting a ZIP.
    make_many(wanted)
    print('clipboard both ways', len(wanted), 'exact files', flush=True)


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
    if t.backend == 'wayland':
        t.capture('pasted-items', '388x140+1184+110')
    print('first paste exact match', flush=True)
    second = t.home / 'again'
    second.mkdir()
    # Enter a fresh folder in the same manager. Never put a text path on
    # the clipboard, which would take ownership away from Taba.
    address(second)
    t.key('Control_L+v')
    validate(second)
    print('second paste exact match', flush=True)
    take_over()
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
            time.sleep(.008 if case == 'drag-fast' else .035)
        time.sleep(.1 if case == 'drag-fast' else .6)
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


def finish_delivery(offset):
    t.offers('finished', offset)
    # KWin may forward the drop after Ctrl is released. Dolphin then
    # expects an explicit Copy Here, even for ordinary drags and retries.
    # Only click the verified copy action. Never guess from a missing file.
    if t.backend == 'native-xwayland' and not files(recipient):
        label = t.capture('drop-choice', '87x25+1543+492')
        choice = lab.sp.check_output(['tesseract', label, 'stdout', '-l', 'eng', '--psm', '7'],
                                     env=t.env, stderr=lab.sp.DEVNULL, timeout=5)
        if choice.strip() == b'Copy Here' and not files(recipient):
            t.click(1580, 505)
            print('Dolphin Copy Here confirmed', flush=True)


def drag_out():
    enter()
    enter()
    t.key('Home', 'Down', 'space', 'Down', 'space')
    t.frame('marked=2')
    print(t.latest('layout'), flush=True)
    offset = t.trace.stat().st_size
    if t.backend == 'wayland':
        t.capture('drag-selection', '951x132+2+174')
    drag((89, 194 + 46 * t.wayland), (1520, 486), copy=case != 'drag-choice')
    t.offers('published', offset)
    finish_delivery(offset)
    validate(recipient)
    if t.backend in ('wayland', 'native-xwayland'):
        t.capture('delivered-items', '388x140+1184+110')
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


def many():
    wanted = files(recipient)
    assert len(wanted) == amount
    assert sum(len(p.as_uri()) + 2 for p in recipient.iterdir()) > 4096
    offset = drop_here(True)
    t.frame('field=name', 'depth=1', offset=offset, timeout=10)
    make_many(wanted)


def make_many(wanted):
    target = t.work/'many.zip'
    if 'WAYLAND_DISPLAY' in t.env:
        # KWin on the synthetic X monitor can batch several key presses
        # before emitting wl_keyboard.modifiers. Wait for its actual state,
        # or the client receives an unmodified 'a' in place of Ctrl+A.
        code = t.d.keysym_to_keycode(lab.XK.string_to_keysym('Control_L'))
        offset = t.trace.stat().st_size
        lab.xtest.fake_input(t.d, lab.X.KeyPress, code)
        t.d.sync()
        try:
            t.frame('active=true', kind='modifiers', offset=offset)
            t.key('a')
        finally:
            lab.xtest.fake_input(t.d, lab.X.KeyRelease, code)
            t.d.sync()
        t.frame('active=false', kind='modifiers', offset=offset)
    else:
        t.key('Control_L+a')
    t.key(*'many', 'period', *'zip', 'Return')
    lab.wait(target.exists, 'many-file archive', timeout=30)
    t.frame('loading=false', 'busy=false', 'depth=1')
    t.key('Escape')
    t.frame('depth=0')
    independent(target, wanted, 'many')
    assert files(recipient) == wanted
    print('verified all', len(wanted), 'files after long URI list transfer', flush=True)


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
    t.key('Control_L+a', 'Control_L+x' if fmt == '7z' else 'Control_L+c')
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
    assert (replacement / 'common.txt').read_bytes() == b'new content'
    assert (recipient / 'a/common.txt').read_bytes()==b'a'
    assert (recipient / 'b/common.txt').read_bytes()==b'b'
    print('replaced one member via paste', flush=True)




def pick_two():
    enter()
    enter()
    t.key('Home', 'Down', 'space', 'Down', 'space')
    t.frame('marked=2')


def drag_cancel():
    pick_two()
    offset = t.trace.stat().st_size
    drag((89, 194 + 46*t.wayland), (1520, 486), cancel=True, copy=case == "cancel-copy")
    t.offers('published', offset)
    t.offers('released', offset)
    assert not files(recipient)
    print('native drag cancelled without a drop', flush=True)
    t.focus('taba')
    offset = t.trace.stat().st_size
    drag((89, 194 + 46*t.wayland), (1520, 486))
    finish_delivery(offset)
    validate(recipient)
    t.focus('taba')
    print('native drag after cancel verified', flush=True)


def copy_exit(crash=False):
    import os
    pick_two()
    offset = press('Control_L+c')
    t.offers('published', offset)
    cache = t.home / 'run/taba/transfers'
    active, = cache.glob('send-*')
    validate(active / 'files')
    if crash:
        t.app.kill()
        t.app.wait(timeout=5)
    else:
        moved = source.rename(t.home / 'moved.zip')
        t.key('F9', *(['Down'] * 8), 'Return')
        t.frame('SaveCopy@', kind='layout')
        t.key('Escape')
        t.frame('depth=0')
        t.key('F9', *(['Down'] * 8), 'Return')
        t.frame('SaveCopy@', kind='layout')
        control('SaveCopy', 'buttons')
        t.frame('field=path')
        occupied = t.work / 'prior'
        occupied.mkdir()
        (occupied / 'sentinel').write_bytes(b'unrelated')
        offset = press('Control_L+a', *'prior', 'Return')
        t.frame('field=path', 'busy=false', offset=offset)
        assert (occupied / 'sentinel').read_bytes() == b'unrelated' and len(files(occupied)) == 1
        t.key('Control_L+a', *'saved', 'Return')
        validate(t.work / 'saved')
        t.frame('busy=false', 'loading=false', 'field=-', 'depth=1')
        t.key('Escape')
        moved.rename(source)
        t.key('F9', *(['Down'] * 8), 'Return')
        t.frame('SaveCopy@', kind='layout')
        control('Quit', 'buttons')
        assert t.app.wait(timeout=8) == 0
        print('verified clipboard export after source removal and collision', flush=True)
    validate(active / 'files')
    assert source.read_bytes() == original
    t.trace.write_bytes(b'')
    t.launch()
    time.sleep(.8)
    validate(active / 'files')
    t.quit()
    old = time.time() - 1300
    os.utime(active / 'lease', (old, old))
    # A synthetic, empty interrupted reservation proves the sweep ran
    # even while the real transfer is pinned by a slow reading client.
    import json
    marker = cache / 'send-testreader000000'
    marker.mkdir(mode=0o700)
    meta = marker.stat()
    (marker / 'record').write_text(json.dumps(dict(
        owner=(meta.st_dev << 64) | meta.st_ino, bytes=0, tree=None)))
    (marker / 'lease').touch()
    os.utime(marker / 'lease', (old, old))
    with (active / 'files/driver.inf').open('rb') as receiver:
        t.trace.write_bytes(b'')
        t.launch()
        lab.wait(lambda: not marker.exists(), 'expired unused reservation')
        t.quit()
        validate(active / 'files')
        assert receiver.read() == b'selected'
    print('verified live reader survives expiry and restart', flush=True)
    t.trace.write_bytes(b'')
    t.launch()
    lab.wait(lambda: not list(cache.glob('send-*')), 'reap expired release')
    print('verified clipboard grace, restart and expiry', 'crash' if crash else 'quit', flush=True)


def stalled_offer():
    import fcntl
    pick_two()
    root = t.home / 'run/taba/transfers'
    root.mkdir(parents=True, mode=0o700, exist_ok=True)
    with (root / 'active.lock').open('ab') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        offset = press('Control_L+c')
        t.frame('busy=true', offset=offset)
        t.key('F11', 'F12')
        t.frame('busy=true', 'language=English', 'dark=true')
        t.key('Escape')
        t.frame('busy=false', 'depth=0')
        assert not list(root.glob('send-*'))
        assert 'TABA_UI files published' not in t.trace.read_bytes()[offset:].decode(errors='replace')
        print('verified busy redraw and cancellation while the transfer lock is held', flush=True)
        offset = press('Control_L+c')
        t.frame('busy=true', offset=offset)
        t.focus('dolphin')
        t.key('Control_L+a', 'Control_L+c')
        t.focus('taba')
    t.offers('publish-failed', offset)
    t.key('BackSpace', 'BackSpace')
    view('rows=1 ')
    offset = press('Control_L+v')
    t.offers('read', offset)
    t.frame('field=name')
    t.key('Return')
    result = t.work / 'outside.zip'
    lab.wait(result.is_file, 'the newer clipboard owner was preserved')
    with zipfile.ZipFile(result) as z:
        assert z.namelist() == ['outside.txt'] and z.read('outside.txt') == b'new owner'
    t.frame('busy=false', 'field=-', 'depth=1')
    t.key('Escape')
    print('verified newer clipboard after focus change and delayed publish', flush=True)


def driver_packet(fixtures):
    cab = Path(fixtures) / 'print1.cab'
    assert hashlib.sha256(cab.read_bytes()).hexdigest() == \
        '10c78d40a83ba56a1711bec10f5e64f7c597dffeffe5c892dabd367e3a2139f4'
    entries = t.run('7z','l','-ba','-slt','--',cab).decode().splitlines()
    paths = [line[7:] for line in entries if line.startswith('Path = ')]
    assert len(paths) == 45 and len({p.split('/')[0] for p in paths}) == 23
    source = t.work / 'outer.zip'
    with zipfile.ZipFile(source, 'w') as z:
        z.writestr('before.txt', 'omit')
        z.write(cab, 'driver.cab')
        z.writestr('omit.txt', 'omit')
    expected = {n: hashlib.sha256(t.run('7z', 'x', '-so', '-spd', '--', cab, n)).hexdigest()
                for n in ('hpippstub.cat', 'HPIPPStub.inf')}
    return source, expected


def view(*checks, offset=0):
    t.frame(*checks, kind='layout', offset=offset)
    t.frame('loading=false', 'busy=false', 'depth=0', offset=offset)


def control(identifier, group):
    layout = t.latest('layout')
    rect = layout.split(group + '=', 1)[1].split(' ', 1)[0].split(identifier + '@', 1)[1].split('|')[0]
    x, y, w, h = map(int, rect.split(','))
    t.click(x + w // 2, y + h // 2 + 46 * t.wayland)


# (rows in the destination, ordinal from the previous layer).
# The original HP CAB-in-ZIP exercise stays intact. The other downloads
# use the vendor's outer ZIP, including a real 7z SFX wrapper.
DRIVER_ROUTES = {
    'driver': ([(3, 1), (23, 2)], [*'hpippstub']),
    'bmp41': ([(1, 1), (1, 1), (3, 1), (9, 1)], [*'bradybmp41']),
    'i3300': ([(2, 1), (1, 1), (5, 1)], [*'bradyi3300', 'period']),
}


def vendor_packet(directory, key):
    spec = importlib.util.spec_from_file_location('driver_samples', Path(__file__).with_name('driver_samples.py'))
    packages = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(packages)
    path = packages.checked(directory, key)
    packet = t.work / 'bundle.zip'
    packet.write_bytes(path.read_bytes())
    return packet, packages.DRIVERS[key]['files']


def driver_delivery():
    shift = 46 * t.wayland
    layers, query = DRIVER_ROUTES[case]
    for rows, ordinal in layers:
        t.key('Home', *(['Down'] * ordinal))
        view('rows=%d ' % rows, offset=press('Return'))
    t.key('F3')
    t.frame('field=query')
    view('rows=2 ', offset=press(*query, 'Return'))
    t.key('Home', 'Down', 'space', 'Down', 'space')
    t.frame('marked=2')
    for method in ('context', 'keyboard'):
        if method == 'context':
            t.click(105, 194 + shift, button=3)
            t.frame('marked=2', 'menu=Some(Context)')
            t.frame('Extract@', kind='layout')
            t.capture('driver-menu', '760x438+2+' + str(135 + shift))
            control('Extract', 'entries')
        else:
            t.key('F6')
        t.frame('field=path', 'depth=1', 'marked=2')
        t.key('Control_L+a', *method)
        dest = t.work / method
        if method == 'context':
            control('Ok', 'buttons')
        else:
            t.key('Return')
        lab.wait(lambda: files(dest) == expected, 'exact selected driver ' + method)
        t.frame('busy=false', 'field=-', 'depth=1')
        view('rows=2 ', offset=press('Escape'))
        print('verified driver', method, flush=True)
    assert files(t.work / 'context') == files(t.work / 'keyboard') == expected
    t.frame('marked=2')
    offset = t.trace.stat().st_size
    drag((89, 194 + shift), (1510, 485))
    finish_delivery(offset)
    lab.wait(lambda: files(recipient) == expected, 'exact driver drag')
    print('verified driver drag', flush=True)
    t.focus('taba')
    t.frame('marked=2')
    offset = press('Control_L+c')
    t.offers('published', offset)
    view('rows=%d ' % layers[-1][0], offset=press('BackSpace'))
    for i in range(len(layers) - 1, 0, -1):
        view('rows=%d ' % layers[i - 1][0], 'cursor=%d ' % layers[i][1], offset=press('BackSpace'))
    view('rows=3 ', 'cursor=3 ', offset=press('BackSpace'))
    # On disk folders precede the archive. Returning to the parent must
    # locate the original ZIP after extracting into two new folders.
    t.focus('dolphin')
    again = t.home / 'again'
    again.mkdir()
    address(again)
    t.key('Control_L+v')
    lab.wait(lambda: files(again) == expected, 'exact driver clipboard')
    assert files(recipient) == expected
    print('verified driver paste, return positions and all hashes', sorted(expected.values()), flush=True)
    take_over()

def double_click_program():
    # Start only Dolphin. Passing --gui or starting Taba from the test
    # driver would bypass the launch decision this case has to exercise.
    assert t.backend in ('wayland', 'xwayland')
    shutil.copy2(t.exe, t.work / 'taba')
    manager = t.spawn(['dolphin', '--new-window', str(t.work)], sink=t.trace,
                      env=dict(t.env, TABA_UI_PROBE='1'))
    time.sleep(2.3)
    assert manager.poll() is None
    t.click(1255, 170, 2)
    time.sleep(.9)
    t.click(1618, 862)  # Dolphin's Launch confirmation in the private profile.

    def events():
        return t.trace.read_text(errors='replace')

    lab.wait(lambda: 'TABA_UI frame active=true loading=false' in events(),
             'Dolphin opened the Taba window', timeout=15)
    before = events().count('TABA_UI key')
    t.key('F9')
    lab.wait(lambda: events().count('TABA_UI key') > before, 'Taba received F9')
    t.key('Escape', 'Alt_L+F4')
    print(json.dumps(dict(backend=t.backend, operation='double-click', ready=True)))


with lab.Desktop(*sys.argv[1:4]) as t:
    case = sys.argv[4]
    if case == 'double-click':
        double_click_program()
        sys.exit(0)
    recipient = t.home / 'to'
    recipient.mkdir()
    if case == 'stalled':
        (recipient / 'outside.txt').write_bytes(b'new owner')
    elif case in ('many', 'incr'):
        amount = 160 if case == 'many' else 2240
        for n in range(amount):
            name = ('文' * (8 if case == 'incr' else 1)) + ' #%{' + str(n) + '}.txt'
            (recipient/name).write_bytes(n.to_bytes(4, 'big'))
    elif case == 'geometry':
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
    if case in ('clipboard-incr', 'clipboard-large', 'clipboard-ack', 'clipboard-constrained'):
        source = t.work/'outer.zip'
        with zipfile.ZipFile(source, 'w') as z:
            for n in range(1024 if case == 'clipboard-incr' else 8500):
                name = '中文 # % ' + 'c' * 36 + str(n) + '.txt'
                z.writestr(name, n.to_bytes(4, 'big'))
    elif case == 'driver':
        source, expected = driver_packet(sys.argv[5])
    elif case in DRIVER_ROUTES:
        source, expected = vendor_packet(sys.argv[5], case)
    else:
        source = packet()
    original = source.read_bytes()
    t.launch()
    t.dolphin(recipient)
    t.focus('taba')
    if case == 'stalled':
        stalled_offer()
    elif case in ('exit','crash'):
        copy_exit(case=='crash')
    elif case in ('cancel', 'cancel-copy'):
        drag_cancel()
    elif case in DRIVER_ROUTES:
        driver_delivery()
    elif case in ('many', 'incr'):
        many()
    elif case in ('clipboard-incr', 'clipboard-large', 'clipboard-ack', 'clipboard-constrained'):
        long_clipboard()
    elif case == 'clipboard':
        copy_out()
    elif case in ('create-zip','create-7z'):
        drag_create(case.split('-')[1])
    elif case in ('drag-out', 'drag-fast', 'drag-choice'):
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
