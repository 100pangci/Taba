"""Bound cancelled desktop navigation work while a file system is stalled."""
import hashlib
import importlib.util
import json
from pathlib import Path
import sys
import time

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


with lab.Desktop(*sys.argv[1:]) as t:
    stalled = t.work / 'a'
    stalled.mkdir()
    other = t.work / 'b'
    other.mkdir()
    (other / 'ok.txt').write_bytes(b'synthetic')
    trace = t.home / 'statx'
    t.launch(lab.statx_delay(stalled, trace))
    t.frame('rows=2 ', kind='layout')
    t.key('Home', 'Down')
    t.frame('cursor=1 ', kind='layout')
    submitted = time.time()
    for _ in range(8):
        start = t.trace.stat().st_size
        t.key('Return')
        t.frame('loading=true', 'depth=0', offset=start)
        start = t.trace.stat().st_size
        t.key('Escape')
        t.frame('loading=false', 'depth=0', offset=start)
    t.key('F11', 'F12')
    t.frame('dark=true', 'language=English', 'loading=false')
    t.key('Down')
    t.frame('cursor=2 ', kind='layout')
    changed = time.time()
    t.key('Return')
    t.frame('rows=1 ', kind='layout')
    t.frame('loading=false', 'depth=0')
    installed = time.time()
    # Even a superseded result arriving on the next tick cannot replace b.
    lab.wait(lambda: any(lab.delayed_calls(trace)), 'delayed navigation')
    time.sleep(.2)
    t.frame('rows=1 ', kind='layout')
    t.frame('loading=false', 'depth=0')
    t.quit()
    calls = sorted(lab.delayed_calls(trace))
    blocked = [(a, delay) for a, delay in calls if submitted <= a and delay >= 4.99]
    assert blocked and blocked[0][0] <= changed <= installed < blocked[0][0] + blocked[0][1]
    result = dict(backend=t.backend, cancelled=8, blocked_calls=len(blocked),
                  latest_rows=1, switch_upper_ms=round((installed-changed)*1000, 1),
                  input_ms=round((changed-submitted)*1000, 1),
                  elf=hashlib.sha256(t.exe.read_bytes()).hexdigest())
    print(json.dumps(result), flush=True)
    (t.out / 'navigation.json').write_text(json.dumps(result, indent=2) + '\n')
    assert len(blocked) == 1, 'cancelled navigations launched unbounded file-system reads'
