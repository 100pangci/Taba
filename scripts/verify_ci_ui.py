"""Capture actual GPUI package interactions on a private, authenticated Xvfb."""
import hashlib
import importlib.util
import io
import os
import json
import shutil
from pathlib import Path
import sys
import tempfile
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def view(rows, *keys):
    boundary = app.trace.stat().st_size
    app.key(*keys)
    app.frame(f'rows={rows} ', kind='layout', offset=boundary)
    app.frame('loading=false', 'busy=false', 'depth=0', offset=boundary)


def button(name):
    layout = app.frame(name+'@', kind='layout')
    rect = layout.split('buttons=')[1].split()[0].split(name + '@')[1].split('|')[0]
    return tuple(map(int, rect.split(',')))


def control(name):
    x, y, w, h = button(name)
    app.click(x + w // 2, y + h // 2)


def contents():
    with zipfile.ZipFile(outer) as archive:
        assert archive.testzip() is None and archive.read('other.txt') == b'keep'
        with zipfile.ZipFile(io.BytesIO(archive.read('drivers.zip'))) as inner:
            assert inner.testzip() is None and len(inner.infolist()) == len(set(inner.namelist()))
            return {i: inner.read(i) for i in inner.namelist()}


def shoot(name, action=None, button_top=None, row=None):
    # Crop away the address bar. Do not copy raw frames from the private
    # profile. Refuse to export if the dialog geometry changes.
    app.frame('viewport=1000x660', 'scale=1 ', kind='layout')
    assert app.win.get_geometry().x == app.win.get_geometry().y == 0
    if not action:
        app.capture(name, '1000x525+0+135')
        return
    assert button(action)[1] == button_top, (action, button(action)[1], button_top)
    frame = app.capture(name, '1000x525+0+135', private=True)
    y = row - 135
    # Keep the full private path and the synthetic copy reference out
    # of public artifacts, including continuation lines of a wrapped label.
    bottom = y + (68 if action == 'WriteBack' else 22)
    cover = f'rectangle 162,{y} 836,{bottom}'
    app.run('magick' if shutil.which('magick') else 'convert', frame, '-strip',
            '-fill', '#323943', '-draw', cover, app.out / (name + '.png'))


root_arg = 'capture_root' if os.getenv('TABA_VIRTUAL_KWIN') == '1' else 'xvfb_root'
with tempfile.TemporaryDirectory(prefix='taba-display-', dir='/tmp') as temp, lab.Desktop(
        sys.argv[1], sys.argv[2], 'x11', **{root_arg: temp}) as app:
    # Only this synthetic directory and this application's own window exist
    # on the new display. No paths from a user configuration are loaded.
    assert not any(app.out.iterdir())
    app.env['TMPDIR'] = str(app.home)
    app.env['GDK_SCALE'] = '1'
    app.env.pop('GDK_DPI_SCALE', None)
    outer = app.work / 'demo.zip'
    files = {'device.cat': b'cat', 'device.inf': b'inf', 'notes.txt': b'first', 'skip.txt': b'keep'}
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w') as inner:
        for name, data in files.items():
            inner.writestr(name, data)
    with zipfile.ZipFile(outer, 'w') as archive:
        archive.writestr('drivers.zip', buf.getvalue())
        archive.writestr('other.txt', b'keep')
    checkout = json.loads(app.run(app.exe,'edit','checkout',outer,'--inner','drivers.zip',
                                  '--entry','notes.txt','--json'))['data']
    doc = Path(checkout['file'])
    assert doc.is_relative_to(app.home) and doc.read_bytes() == files['notes.txt']
    app.launch()
    app.win.configure(x=0,y=0,width=1000,height=660)
    app.d.sync()
    app.frame('viewport=1000x660','scale=1 ',kind='layout')
    def focus_field(field):
        for _ in range(28):
            active = app.latest()
            if f"field={field} " in active:
                return
            offset = app.trace.stat().st_size
            app.key("Tab")
            app.frame("depth=", offset=offset)
        raise AssertionError(f"Cannot reach {field}")

    app.key('Home', 'Down', 'F2')
    app.frame('depth=1', 'field=name')
    def capture_dialog(tag):
        layout = app.frame('modal=', 'Ok@', kind='layout')
        x, y, width, height = map(int, layout.split('modal=')[1].split()[0].split(','))
        assert 0 <= x < x + width <= 1000 and 0 <= y < y + height <= 660
        assert app.win.get_geometry().x == app.win.get_geometry().y == 0
        app.capture(tag, f'{width}x{height}+{x}+{y}')

    capture_dialog('08-general')
    app.key('Control_L+Page_Down')
    app.frame('field=algorithm')
    capture_dialog('08-advanced')
    app.key('Control_L+Page_Up')
    app.frame('field=name')
    focus_field('set_password')
    app.key('Return')
    app.frame('depth=2', 'field=pass')
    capture_dialog('08-password-empty')
    app.key('Escape')
    app.frame('depth=1')
    focus_field('advanced')
    app.key('Return')
    app.frame('depth=2')
    # Export only the modal, without the background breadcrumbs or status.
    assert app.win.get_geometry().x == app.win.get_geometry().y == 0
    assert button("Ok")[1] == 604, button("Ok")
    app.capture('08-compression', '704x621+148+19')
    app.key('Escape', 'Escape')
    app.frame('depth=0')
    view(2,'Home','Down','Return')
    view(4,'Home','Down','Return')
    app.key('F6')
    app.frame('field=path')
    focus_field('smart')
    app.key('space')
    control('Ok')
    app.frame('Refresh@', 'Apply@', kind='layout')
    # Mask source and destination roots in both the summary and editable path.
    # The crop excludes the address bar and any labels from the parent window.
    assert button("Apply")[1] == 457, button("Apply")
    frame = app.capture('smart', '704x341+148+159', private=True)
    app.run('magick' if shutil.which('magick') else 'convert', frame, '-strip',
            '-fill', '#323943', '-draw', 'rectangle 19,96 679,143 rectangle 133,234 626,261',
            app.out / '09-smart.png')
    app.key('Escape')
    app.frame('depth=0')
    app.key('F3')
    app.frame('field=query')
    view(2,*'device','Return')
    app.key('Home','Down','space','Down','space')
    app.frame('marked=2')
    # A duplicate must keep the exact filtered selection. Its tree is local,
    # and closing the duplicate must not change the original page.
    app.key('Alt_L+y')
    app.frame('tabs=2 active_tab=2 ', 'rows=2 ', kind='layout')
    app.key('Alt_L+d')
    app.frame('tree=true', 'Tab(2)@', 'TreeNode(', kind='layout')
    app.frame('marked=2', 'depth=0')
    assert app.win.get_geometry().x == app.win.get_geometry().y == 0
    frame = app.capture('tabs', '1000x660+0+0', private=True)
    # Exclude all ancestor labels and the address, including the random
    # component in the private display's home. Keep only the synthetic files.
    app.run('magick' if shutil.which('magick') else 'convert', frame, '-strip',
            '-fill', '#e6edf5', '-draw',
            'rectangle 94,114 799,145 rectangle 0,172 249,246',
            app.out / '07-tabs.png')
    app.key('Escape', 'Control_L+w')
    app.frame('tabs=1 active_tab=1 tree=false', 'rows=2 ', kind='layout')
    app.frame('marked=2', 'depth=0')
    app.click(265,180,button=3)
    app.frame('Extract@',kind='layout')
    shoot('01-selection')
    app.key('Up', 'Right')
    app.frame('Locate@', kind='layout')
    shoot('01-selection-tools')
    app.key('Escape')
    app.frame('Extract@', kind='layout')
    app.key('Escape','F6')
    app.frame('field=path')
    app.key('Control_L+a',*'selected','Return')
    dest = app.work / 'selected'
    lab.wait(lambda: (dest/'device.inf').is_file() and (dest/'device.cat').is_file(), 'selected outputs')
    app.frame('busy=false','field=-','depth=1')
    assert {p.name:p.read_bytes() for p in dest.iterdir()} == {'device.inf':b'inf','device.cat':b'cat'}
    view(2,'Escape')
    view(4,'BackSpace')
    app.key('F11','F12')
    app.frame('dark=true','language=English')
    # Simulate an atomic save by an external document handler.
    replacement = doc.with_suffix('.next')
    replacement.write_bytes(b'other')
    replacement.replace(doc)
    app.frame('WriteBack@',kind='layout')
    shoot('02-write-back', 'WriteBack', 396, 270)
    control('WriteBack')
    files['notes.txt'] = b'other'
    lab.wait(lambda: contents() == files, 'ZIP-in-ZIP write-back',20)
    app.frame('busy=false','depth=0','loading=false')
    (app.work/'notes.txt').write_bytes(b'new')
    app.key('Alt_L+i')
    app.frame('field=path')
    app.key('Control_L+a', *'notes','period',*'txt','Return')
    app.frame('Apply@',kind='layout')
    shoot('03-replace', 'Apply', 407, 259)
    app.key('Escape')
    app.frame('depth=0','busy=false')
    assert contents() == files
    app.key('Control_L+e')
    app.frame('Inspect@', kind='layout')
    # A short per-copy ID and the source label are private even in the
    # temporary profile. Derive the mask from the actual row hit targets.
    layout = app.frame("EditMark(", "EditColumn(2)@", kind="layout")
    targets = layout.split("targets=")[1].split()[0].split("|")
    marks = [item for item in targets if item.startswith("EditMark(")]
    assert len(marks) == 1
    x, y, w, h = map(int, marks[0].split("@")[1].split(","))
    end = int(layout.split("EditColumn(2)@")[1].split(",")[0])
    assert 0 < x + w < end < 1000 and 135 < y < y+h < 660
    private = app.capture("edit-rows", "1000x525+0+135", private=True)
    app.run("magick" if shutil.which("magick") else "convert", private, "-strip",
            "-fill", "#323943", "-draw", f"rectangle {x+w},{y-135} {end},{y-135+h}",
            app.out / "04-edit-manager.png")
    app.key('Escape','Alt_L+Return')
    app.frame('Decode@', kind='layout')
    control('Decode')
    app.frame('Apply@', kind='layout')
    shoot('05-name-preview')
    app.key('Escape')
    app.frame('depth=0','busy=false')
    # The replacement has identical bytes, but a different identity.
    stale = outer.with_suffix('.replacement')
    stale.write_bytes(outer.read_bytes())
    stale.replace(outer)
    doc.write_bytes(b'pending after external replacement')
    app.frame('WriteBack@', kind='layout')
    control('WriteBack')
    app.frame('depth=1','busy=false')
    app.frame('Ok@', kind='layout')
    assert contents() == files and doc.read_bytes() == b'pending after external replacement'
    shoot('06-write-conflict')
    app.key('Escape')
    app.frame('depth=0','busy=false')
    app.quit()
    print('Isolated GPUI, tabs, exact selection, nested write-back and cancel OK')
    print('SHA-256',hashlib.sha256(app.exe.read_bytes()).hexdigest())

# Open two separate disk sources. Use the rendered tab bounds so no ancestor
# labels, temporary paths, or unrelated window content enter the artifact.
with tempfile.TemporaryDirectory(prefix='taba-display-', dir='/tmp') as temp, lab.Desktop(
        sys.argv[1], sys.argv[2], 'x11', **{root_arg: temp}) as app:
    for count, name in enumerate(('alpha', 'beta'), 1):
        target = app.work / name / 'shared' / 'long-folder-name' / 'drivers.zip'
        target.parent.mkdir(parents=True)
        with zipfile.ZipFile(target, 'w') as archive:
            for index in range(count):
                archive.writestr(f'{name}-{index}.txt', name.encode())
    app.launch()
    app.win.configure(x=0, y=0, width=900, height=600)
    app.d.sync()
    app.frame('viewport=900x600', 'scale=1 ', 'rows=2 ', kind='layout')
    app.key('Control_L+t')
    app.frame('tabs=2 active_tab=2 ', kind='layout')
    for count in (1, 2):
        if count == 2:
            app.key('Alt_L+1')
            app.frame('tabs=2 active_tab=1 ', 'rows=2 ', kind='layout')
        view(1, 'Home', *(['Down'] * count), 'Return')
        for rows in (1, 1, count):
            view(rows, 'Home', 'Down', 'Return')
    layout = app.frame('Tab(1)@', 'Tab(2)@', 'rows=2 ', kind='layout')
    x, y, width, height = map(int, layout.split('Tab(1)@')[1].split('|')[0].split(','))
    assert app.win.get_geometry().x == app.win.get_geometry().y == 0
    assert 0 <= y < y + height <= 600
    app.capture('07-distinct-sources', f'900x{height}+0+{y}')
    app.quit()
