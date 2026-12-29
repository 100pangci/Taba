"""Measure a real GPUI command under targeted statx latency on isolated KDE.

Run against an unmodified release package. --require-responsive additionally
fails if any event is absent before the syscall returns, or a late form opens.
"""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import time

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def key(name):
    code = t.d.keysym_to_keycode(lab.XK.string_to_keysym(name))
    assert code
    for event in (lab.X.KeyPress, lab.X.KeyRelease):
        lab.xtest.fake_input(t.d, event, code)
    t.d.sync()


def delay(start):
    for line in trace.read_text(errors='replace').splitlines():
        found = re.search(r'(\d{10}\.\d+) statx\(AT_FDCWD, .* \(DELAYED\) <([\d.]+)>', line)
        if found:
            when, elapsed = map(float, found.groups())
            if when >= start:
                return when, elapsed


def measure():
    t.key('Page_Down', 'Control_L+a')
    t.frame('marked=256', 'depth=0')
    t.click(115, 194 + 46 * t.wayland, button=3)
    t.frame('marked=256', 'menu=Some(Context)')
    line = t.frame('Add@', kind='layout')
    assert 'top=0 ' not in line
    rect = line.split('entries=')[1].split('Add@')[1].split('|')[0]
    x, y, w, h = map(int, rect.split(','))
    t.move(x + w // 2, y + h // 2 + 46 * t.wayland)
    time.sleep(.12)
    t.button(True)
    events = {}
    inputs = {}
    keys = 0
    with t.trace.open('rb') as f:
        offset = f.seek(0, 2)
        inputs['feedback'] = start = time.time()
        lab.xtest.fake_input(t.d, lab.X.ButtonRelease, 1)
        t.d.sync()
        tail = b''
        while time.time() - start < 16 and len(events) < 3:
            for name, event, at in [('Escape', 'cancel', .5), ('Home', 'navigate', .8)]:
                if event not in inputs and time.time() >= start + at:
                    inputs[event] = time.time()
                    key(name)
            *lines, tail = (tail + f.read()).split(b'\n')
            for line in lines:
                if line.startswith(b'TABA_UI key'):
                    keys += 1
                if line.startswith(b'TABA_UI frame') and b'menu=None' in line:
                    if b'loading=true' in line or b'depth=1' in line:
                        events.setdefault('feedback', time.time())
                    if keys and all(k in line for k in [b'loading=false', b'depth=0', b'focus=List']):
                        events.setdefault('cancel', time.time())
                if keys >= 2 and line.startswith(b'TABA_UI layout') and b'top=0 ' in line:
                    events.setdefault('navigate', time.time())
            time.sleep(.002)
    when, duration = lab.wait(lambda: delay(start), 'injected statx')
    assert start <= when < inputs['cancel'] and duration >= 4.99
    time.sleep(.3)
    t.frame('loading=false', 'depth=0', 'focus=List')
    t.frame('top=0 ', kind='layout')
    activity = t.trace.read_bytes()[offset:]
    result = dict(backend=t.backend, elf=hashlib.sha256(t.exe.read_bytes()).hexdigest(),
                  delayed_ms=round(duration * 1000, 1),
                  latency_ms={k: round((events[k] - v) * 1000, 1) if k in events else None
                              for k, v in inputs.items()},
                  before_resume=[k for k, v in events.items() if v < when+duration],
                  form_seen=bool(re.search(rb'TABA_UI frame .*depth=[1-9]', activity)))
    print(json.dumps(result), flush=True)
    (t.out/'menu.json').write_text(json.dumps(result, indent=2)+'\n')
    if args.require_responsive:
        assert set(result['before_resume']) == set(inputs) and not result['form_seen']
        t.frame('marked=256')
    return result


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('exe')
parser.add_argument('out')
parser.add_argument('backend', choices=['x11', 'wayland'])
parser.add_argument('--require-responsive', action='store_true')
args = parser.parse_args()
with lab.Desktop(args.exe, args.out, args.backend) as t:
    for i in range(256):
        (t.work/f'item{i:03d}.txt').write_bytes(b'synthetic')
    trace = t.home/'statx'
    source = t.work/'item005.txt'
    t.launch(['strace', '-qq', '-f', '--seccomp-bpf', '-ttt', '-T', '-P', source,
              '-o', trace, '-e', 'trace=statx', '-e', 'inject=statx:delay_enter=5000ms'])
    if not t.wayland:
        t.win.configure(x=0, y=0, width=990, height=760)
        t.d.sync()
    t.frame('rows=256 ', 'viewport=990x', kind='layout')
    measure()
    t.quit()
