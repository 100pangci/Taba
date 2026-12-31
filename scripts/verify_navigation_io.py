"""Bound cancelled desktop navigation work while a file system is stalled."""
import hashlib
import importlib.util
import json
import re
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

    # Keep b's listing visibly distinct. Check a stalled read on another tab
    # without cancelling it from the keyboard. Both selection and scroll must
    # survive the physical return of statx, not just the initial switch.
    for index in range(63):
        (other / f'item-{index:03}.txt').write_bytes(b'synthetic')
    t.key('F5')
    t.frame('rows=64 ', kind='layout')
    t.frame('loading=false', 'depth=0')
    # The tab strip changes the viewport height. Establish it first so the
    # comparison covers the same number of visible rows on both backends.
    t.key('Control_L+t')
    t.frame('tabs=2 active_tab=2 ', 'rows=64 ', kind='layout')
    t.frame('loading=false', 'depth=0')
    t.key('Alt_L+p')
    t.frame('tabs=2 active_tab=1 ', 'rows=64 ', kind='layout')
    t.key('Home', 'Down', 'space', 'End', 'space', 'Up')
    t.frame('focus=List', 'loading=false', 'depth=0', 'marked=2')
    layout = t.frame('rows=64 ', kind='layout')
    position = re.search(r'rows=64 cursor=(\d+) top=(\d+) ', layout)
    assert position, layout
    cursor, top = map(int, position.groups())
    assert cursor == 63 and top > 0, layout
    expected = ('tabs=2 active_tab=1 ', position.group())

    t.key('Alt_L+n')
    t.frame('tabs=2 active_tab=2 ', 'rows=64 ', kind='layout')
    t.frame('loading=false', 'depth=0')
    t.key('BackSpace')
    t.frame('rows=2 ', kind='layout')
    t.frame('loading=false', 'depth=0')
    t.key('Home', 'Down')
    t.frame('cursor=1 ', kind='layout')
    requested = time.time()
    t.key('Return')
    t.frame('loading=true', 'depth=0')
    switched_at = t.trace.stat().st_size
    t.key('Alt_L+p')
    t.frame(*expected, kind='layout', offset=switched_at)
    idle = ('loading=false', 'focus=List', 'depth=0', 'marked=2')
    t.frame(*idle, offset=switched_at)
    visible = time.time()
    delayed = lab.wait(lambda: [(start, delay) for start, delay in lab.delayed_calls(trace)
                               if start >= requested and delay >= 4.99], 'second delayed read')
    assert len(delayed) == 1, delayed
    start, delay = delayed[0]
    assert start <= visible < start + delay, (requested, visible, delayed)
    returned_at = t.trace.stat().st_size
    t.key('Up', 'Down')
    t.frame(*expected, kind='layout', offset=returned_at)
    t.frame(*idle, offset=returned_at)
    t.key('Alt_L+n')
    t.frame('tabs=2 active_tab=2 ', kind='layout')
    t.key('Alt_L+p')
    t.frame(*expected, kind='layout')
    t.frame(*idle)
    closing = time.monotonic()
    t.quit()
    exit_ms = round((time.monotonic() - closing) * 1000, 1)
    # Returning to the interrupted tab may restart its listing. After the
    # second switch, no new syscall may follow an already blocked one.
    completed = sorted(lab.delayed_calls(trace))
    assert [(a, sec) for a, sec in completed
            if submitted <= a < requested and sec >= 4.99] == blocked
    resumed = [(a, sec) for a, sec in completed if a > start and sec >= 4.99]
    assert len(resumed) <= 1, resumed
    result = dict(backend=t.backend, delay_ms=round(delay * 1000), exit_ms=exit_ms,
                  visible_ms=round((visible - requested) * 1000, 1),
                  rows=64, cursor=cursor, top=top, marked=2, focus='List', elf=result['elf'])
    print(json.dumps(result), flush=True)
    (t.out / 'navigation-stale-switch.json').write_text(json.dumps(result, indent=2) + '\n')
