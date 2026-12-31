"""GPUI action latency in an isolated KDE session on synthetic disk folders.

Use with scripts/isolated-kde.sh. The observer tails paired frame/layout
markers, never infers readiness from an arbitrary sleep. Times end after
GPUI builds the scene, before display scanout. Input pacing is not timed.
"""
import argparse
import hashlib
import importlib.util
import json
import math
from pathlib import Path
import re
import tempfile
import time

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)
SIZES = (1, 1000, 10000, 100000)
clock = time.perf_counter_ns


def key(name, pressed=None):
    code = app.d.keysym_to_keycode(lab.XK.string_to_keysym(name))
    assert code
    if pressed is not False:
        lab.xtest.fake_input(app.d, lab.X.KeyPress, code)
    if pressed is not True:
        lab.xtest.fake_input(app.d, lab.X.KeyRelease, code)
    app.d.flush()


def release(button):
    lab.xtest.fake_input(app.d, lab.X.ButtonRelease, button)
    app.d.flush()


class Observe:
    """Read a fresh log suffix. Observe even short-lived loading frames."""
    def __init__(self):
        events.seek(0, 2)
        self.tail = b''
        self.frame = None
        self.next = []
        self.start = clock()

    def until(self, *fields, either=()):
        while clock() < self.start + 30_000_000_000:
            if not self.next:
                part = events.read()
                if not part:
                    time.sleep(.001)
                    continue
                *self.next, self.tail = (self.tail + part).split(b'\n')
                self.next.reverse()
            while self.next:
                line = self.next.pop()
                if line.startswith(b'TABA_UI frame '):
                    self.frame = line.decode()
                elif line.startswith(b'TABA_UI layout ') and self.frame:
                    s = self.frame + ' ' + line.decode()
                    self.frame = None
                    if all(k in s for k in fields) and (not either or any(k in s for k in either)):
                        return round((clock()-self.start)/1e6, 3), s
        print(app.latest(), app.latest('layout'), flush=True)
        raise AssertionError(('missing new frame', fields, either))


def after_key(name, *fields):
    observe = Observe()
    key(name)
    return observe.until(*fields)[0]


def context(marked):
    app.move(115, 194 + 46 * app.wayland)
    app.button(True, 3)
    observe = Observe()
    release(3)
    elapsed, layout = observe.until('menu=Some(Context)', marked, 'Add@')
    rect = layout.split('entries=')[1].split('Add@')[1].split('|')[0]
    x, y, w, h = map(int, rect.split(','))
    app.move(x + w // 2, y + h // 2 + 46 * app.wayland)
    app.button(True)
    return elapsed


def sample(count, cursor):
    app.frame('rows=4 ', f'cursor={cursor} ', kind='layout')
    visible = ('depth=0 ', 'loading=false', 'focus=List', 'menu=None')
    values = {'list': after_key('Return', *visible, f'rows={count} ', 'marked=0 ')}
    marked = f'marked={count} '
    key('Control_L', True)
    time.sleep(.08)
    try:
        values['select_all'] = after_key('a', *visible, marked)
    finally:
        key('Control_L', False)
    values['context'] = context(marked)
    observe = Observe()
    release(1)
    first, layout = observe.until(marked, 'menu=None', either=('loading=true', 'depth=1 '))
    values['feedback'] = first
    if 'depth=1 ' in layout:
        assert 'loading=false' in layout and 'Ok@' in layout
        values['validation'] = first
    else:
        values['validation'] = observe.until(marked, 'loading=false', 'depth=1 ', 'Ok@')[0]
    after_key('Escape', *visible, marked)
    context(marked)
    # Include the entire activation and immediate Esc, not just the last
    # frame after cancellation. A synchronous handler pays its full cost.
    observe = Observe()
    release(1)
    key('Escape')
    values['cancel'] = observe.until(*visible, marked)[0]
    time.sleep(.05)
    app.frame(*visible, marked)
    after_key('Escape', *visible, 'marked=0 ')
    after_key('BackSpace', *visible, 'rows=4 ', f'cursor={cursor} ')
    return values


def summaries(rows):
    def value(samples):
        return [samples[math.ceil(len(samples)*p/100)-1] for p in (50, 95)]
    status = Path(f'/proc/{app.app.pid}/status').read_text()
    return dict(ms={k: value(sorted(r[k] for r in rows)) for k in rows[0]},
                max_input_ms=max(max(r[k] for k in ('context', 'feedback', 'cancel')) for r in rows),
                rss_kib=int(re.search(r'VmRSS:\s*(\d+)', status)[1]),
                peak_kib=int(re.search(r'VmHWM:\s*(\d+)', status)[1]))


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('exe')
parser.add_argument('out')
parser.add_argument('backend', choices=['x11', 'wayland'])
parser.add_argument('--rounds', type=int, default=20)
parser.add_argument('--require-responsive', action='store_true')
args = parser.parse_args()
if not __debug__ or args.rounds < 1:
    parser.error('Assertions and a positive number of rounds are required')
# Use the same filesystem as the controller benchmark. Never profile any
# existing folder, and remove only the tree created by TemporaryDirectory.
qa = Path(__file__).resolve().parents[1]/'qa'
qa.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(dir=qa) as tmp, lab.Desktop(args.exe, args.out, args.backend) as app:
    app.work = Path(tmp)
    for index, count in enumerate(SIZES):
        folder = app.work / f'set-{index}'
        folder.mkdir()
        for n in range(count):
            (folder/f'synthetic-{n:06}').touch(exist_ok=False)
    app.launch()
    if not app.wayland:
        app.win.configure(x=0, y=0, width=990, height=760)
        app.d.sync()
    app.frame('rows=4 ', 'viewport=990x', kind='layout')
    result = dict(backend=args.backend, sha256=hashlib.sha256(app.exe.read_bytes()).hexdigest(),
                  rounds=args.rounds, percentiles=[50, 95], sizes={})
    with app.trace.open('rb') as events:
        for i, n in enumerate(SIZES, 1):
            app.key('Home', *(['Down']*i))
            rows = [sample(n, i) for _ in range(args.rounds)]
            result['sizes'][n] = summaries(rows)
            print(n, json.dumps(result['sizes'][n]), flush=True)
    app.quit()
    (app.out/'menu.json').write_text(json.dumps(result, indent=2)+'\n')
    if args.require_responsive:
        for row in result['sizes'].values():
            assert max(row['ms'][key][1] for key in ('context', 'feedback')) <= 100
