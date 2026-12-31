"""GPUI must show a usable window even when checking the last folder stalls."""
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import sys
import time

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


with lab.Desktop(*sys.argv[1:]) as t:
    recent = t.work/'previous'
    recent.mkdir()
    (recent/'document.txt').write_text('synthetic')
    cfg = t.home/'config/taba/settings.json'
    cfg.write_text(json.dumps(dict(theme='light', language='zh-CN', last=str(recent))))
    log = t.home/'attributes'
    start = time.time()
    t.app = t.spawn([*lab.statx_delay(recent, log),
                     t.exe, '--gui'], sink=t.trace, env=dict(t.env, TABA_UI_PROBE='1'))
    if not t.wayland:
        t.win = lab.wait(lambda: next((w for w in t.windows() if w.get_geometry().width > 700), None),
                         'GPUI window')
        t.activate(t.win)
    t.frame('active=true', 'depth=0')
    first = time.time()
    print('first_frame_ms', round((first-start)*1000, 1), flush=True)
    assert first - start < 5
    t.frame('loading=true')
    t.key('F11', 'F12')
    t.frame('loading=true', 'dark=true', 'language=English')
    t.key('Escape')
    t.frame('loading=false', 'depth=0', 'focus=List')
    t.key('Control_L+a')
    line = t.frame('marked=', 'depth=0', 'focus=List')
    count = int(re.search(r'marked=(\d+)', line)[1])
    assert count > 3, count  # The disposable home, not recent or its parent.
    done = time.time()
    when, elapsed = lab.wait(lambda: next(lab.delayed_calls(log), None), 'statx on saved path')
    assert elapsed >= 4.99 and when <= first <= done < when + elapsed
    time.sleep(.3)
    t.frame('loading=false', 'depth=0', 'dark=true', 'language=English', f'marked={count} ')
    t.quit()
    assert json.loads(cfg.read_bytes())['last'] == str(t.home)
    results = dict(first_ms=round((first-start)*1000, 1), cancelled_home_ms=round((done-start)*1000, 1),
                   delayed_ms=round(elapsed*1000, 1), backend=t.backend,
                   elf=hashlib.sha256(t.exe.read_bytes()).hexdigest())
    (t.out/'startup.json').write_text(json.dumps(results, indent=2)+'\n')
    print(json.dumps(results))
