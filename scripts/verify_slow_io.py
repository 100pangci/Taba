"""Verify GPUI frames during a delayed statx in a private KDE session.

Only the named synthetic source in our own GUI child is subject to injection.
The accompanying worker and compositor run at normal speed.
"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import select
import shutil
import socket
import struct
import subprocess as sp
import sys
import time

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def cli(*args):
    r = sp.run([t.exe, *args, '--json'], cwd=t.home, env=t.env, input=b'', capture_output=True, timeout=12)
    assert r.returncode == 0 and not r.stderr, (args[0], r.returncode)
    return json.loads(r.stdout)['data']


def private_worker():
    with socket.socket(socket.AF_UNIX) as s:
        s.connect(str(next((t.home / 'run/taba').glob('*.sock'))))
        pid, uid, _ = struct.unpack('3i', s.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
        assert uid == os.getuid()
        assert Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')[:2] == [bytes(t.exe), b'__worker']
        return os.pidfd_open(pid)


def progress():
    v = cli('jobs', 'show', job)
    assert v['status'] == 'running', v['status']
    return v['children'][0]['bytes']


def icons():
    line = t.latest('layout')
    return {k: int(v) for k, v in re.findall(r'(top|cursor|cached|pending|loaded|system)=(\d+)', line)}


def settled(revision):
    def check():
        s = icons()
        return s if (s['system'] == revision and s['pending'] == 0 and 0 < s['loaded'] < s['cached'] <= 128) else None
    return lab.wait(check, 'system theme and hit/miss cache')


def change(name):
    tmp = cfg.with_suffix('.next')
    tmp.write_text('[Icons]\nTheme=' + name + '\n')
    tmp.replace(cfg)


def glyphs(label):
    # Capture just the selected rows' glyph column, before changing the
    # application palette. Compare decoded pixels, not PNG metadata.
    path = t.capture(label, f'52x350+32+{187 + 46 * t.wayland}')
    pixels = t.run('magick' if shutil.which('magick') else 'convert',
                   path, '-depth', '8', 'rgb:-')
    assert len(pixels) == 52 * 350 * 3
    return [pixels[i:i + 3] for i in range(0, len(pixels), 3)]


def interrupted():
    events = {}
    t.key('Page_Down', 'Control_L+a')
    t.frame('marked=256', 'depth=0')
    t.click(115, 194 + 46 * t.wayland, button=3)
    t.frame('marked=256', 'menu=Some(Context)')
    line = t.frame('Add@', kind='layout')
    rect = line.split('entries=')[1].split('Add@')[1].split('|')[0]
    x, y, w, h = map(int, rect.split(','))
    before = icons()
    assert before['top'] > 0
    start = t.trace.stat().st_size
    t.click(x + w // 2, y + h // 2 + 46 * t.wayland)
    t.frame('loading=true', 'marked=256', 'menu=None', offset=start)
    events['pending'] = time.time()
    first = progress()
    t.move(900, 120)
    settled(before['system'])
    initial = glyphs('icons-before')
    for name in ['Papirus', 'breeze-dark', 'Papirus']:
        change(name)
    switched = settled(before['system'] + 1)
    updated = glyphs('icons-after')
    changed_rows = [sum(a != b for a, b in zip(initial[y:y+52], updated[y:y+52]))
                    for y in range(0, len(initial), 52)]
    # Require changes on multiple scanlines, not a cursor blink or a
    # single dirty pixel. The row background must remain stationary.
    assert sum(v >= 4 for v in changed_rows) >= 30 and max(changed_rows) < 36, (
        sum(changed_rows), max(changed_rows))
    events['refreshed'] = time.time()
    t.key('F11', 'F12')
    t.frame('language=English', 'dark=true', 'loading=true', 'marked=256')
    changed = settled(switched['system'])
    assert all(before[k] == switched[k] == changed[k] for k in ('top', 'cursor'))
    events['drawn'] = time.time()
    last = lab.wait(lambda: (v if (v := progress()) > first else None), 'simultaneous worker progress')
    offset = t.trace.stat().st_size
    t.key('Escape')
    t.frame('loading=false', 'marked=256', 'focus=List', 'depth=0', offset=offset)
    events['cancelled'] = time.time()
    t.key('Home')
    t.frame('top=0 ', kind='layout')
    events['navigable'] = time.time()
    print('pending, icon refresh, palette and language repaint, worker progress, Esc and navigation observed', flush=True)

    def delayed():
        for when, elapsed in lab.delayed_calls(trace):
            if when <= events['pending'] < when + elapsed:
                return when, elapsed
    when, duration = lab.wait(delayed, 'source statx still blocked during repaint')
    assert duration >= 4.99 and all(when <= value < when + duration for value in events.values())
    time.sleep(.2)
    t.frame('loading=false', 'marked=256', 'depth=0', 'focus=List')
    assert not re.search(rb'TABA_UI frame .*depth=[1-9]', t.trace.read_bytes()[start:])
    cfg.unlink()
    final = settled(changed['system'] + 1)
    assert final['top'] == 0
    t.frame('marked=256', 'depth=0', 'focus=List')
    return dict(delayed_ms=round(duration * 1000, 1), events_ms={k: round((v - when) * 1000, 1)
                for k, v in events.items()}, worker_bytes=[first, last], before=before, after=changed,
                fallback=final, icon_pixels_changed=sum(changed_rows), ignored_late_result=True)


with lab.Desktop(*sys.argv[1:]) as t:
    cfg = t.home / 'config/kdeglobals'
    change('breeze')
    for i in range(256):
        f = t.work / ('item%03d.' % i + ('tabafallback' if i % 3 == 0 else 'txt'))
        f.write_bytes(b'synthetic')
    trace = t.home / 'statx'
    source = t.work / 'item005.txt'
    t.launch(lab.statx_delay(source, trace))
    if not t.wayland:
        t.win.configure(x=0, y=0, width=990, height=760)
        t.d.sync()
    t.frame('rows=256 ', 'viewport=990x', kind='layout')
    with (t.home / 'random.bin').open('wb') as rand:
        for _ in range(96):
            rand.write(os.urandom(1 << 20))
    job = cli('create', 'parallel.7z', 'random.bin', '--level', 'max', '--background')['job_id']
    try:
        worker = private_worker()
        lab.wait(lambda: cli('jobs', 'show', job)['status'] == 'running', 'worker started')
        results = interrupted()
    finally:
        cli('jobs', 'cancel', job)
        lab.wait(lambda: cli('jobs', 'show', job)['status'] == 'cancelled', 'worker cancelled', 20)
    assert not list(t.home.glob('.taba-*')) and not (t.home / 'parallel.7z').exists()
    t.quit()
    settings = json.loads((t.home / 'config/taba/settings.json').read_text())
    assert settings['language'] == 'en' and settings['theme'] == 'dark'
    assert select.select([worker], [], [], 40)[0] == [worker]
    os.close(worker)
    assert not list((t.home / 'run/taba').glob('*.sock'))
    results.update(backend=t.backend, worker_exited=True, elf=hashlib.sha256(t.exe.read_bytes()).hexdigest())
    (t.out / 'slow.json').write_text(json.dumps(results, indent=2) + '\n')
    print(json.dumps(results))
