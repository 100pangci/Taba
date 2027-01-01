"""Repeated real archive navigation on a disposable desktop."""
import importlib.util
import json
import os
from pathlib import Path
import sys
import time
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)

def child_count(proc):
    total = 0
    for task in (proc/'task').glob('*/children'):
        try:
            total += len(task.read_text().split())
        except (FileNotFoundError, ProcessLookupError):
            continue
    return total


with lab.Desktop(*sys.argv[1:4]) as t:
    seconds = int(sys.argv[4])
    assert seconds > 0 and __debug__
    with zipfile.ZipFile(t.work/'sample.zip', 'w') as z:
        for i in range(128):
            z.writestr(f'文档 {i}.txt', str(i))
    tmp = t.home/'tmp'
    tmp.mkdir()
    t.env['TMPDIR'] = str(tmp)
    t.launch()
    original = (t.work/'sample.zip').read_bytes()
    proc = Path('/proc')/str(t.app.pid)
    start = time.monotonic()
    count = 0
    while time.monotonic() - start < seconds:
        now = time.monotonic()
        boundary = t.trace.stat().st_size
        t.key('Home', 'Down', 'Return')
        t.frame('rows=128 ', kind='layout', offset=boundary)
        opened = time.monotonic() - now
        if count % 4 == 0:
            boundary = t.trace.stat().st_size
            t.key('Home', 'Down', 'F4')
            t.frame('ViewFind@', kind='layout', offset=boundary)
            t.key('Escape')
            t.frame('depth=0', 'busy=false', offset=boundary)
        if count % 6 == 0:
            t.key('Alt_L+Return')
            t.frame('Decode@', kind='layout', offset=boundary)
            t.key('Shift_L+Tab', 'Return', 'Up', 'Return')
            t.frame('Apply@', kind='layout', offset=boundary)
            t.key('Escape')
            t.frame('depth=0', 'busy=false', offset=boundary)
        boundary = t.trace.stat().st_size
        t.key('F9', 'Escape', 'BackSpace')
        t.frame('rows=1 ', kind='layout', offset=boundary)
        t.frame('loading=false', 'busy=false', 'depth=0', 'menu=None', offset=boundary)
        if count % 12 == 0:
            t.key('F11', 'F12')
            dark = count % 24 == 0
            if not dark:
                t.frame('language=Traditional')
                t.key('F11', 'F12')
                t.frame('language=Japanese')
                t.key('F12', 'F12')
            t.frame('dark=true' if dark else 'dark=false', 'language=English' if dark else 'language=Chinese')
            if count < 24:
                t.capture('dark-en' if dark else 'light-zh')
        status = {line.split()[0][:-1]: int(line.split()[1]) for line in
                  (proc/'status').read_text().splitlines() if line.startswith(('VmRSS:', 'VmHWM:', 'Threads:'))}
        ticks = (proc/'stat').read_text().rsplit(')', 1)[1].split()
        cpu = (int(ticks[11]) + int(ticks[12])) / os.sysconf('SC_CLK_TCK')
        count += 1
        print(json.dumps(dict(status, elapsed=time.monotonic()-start, cycle=time.monotonic()-now,
                              count=count, fd=len(list((proc/'fd').iterdir())),
                              children=child_count(proc), cpu=cpu, opened=opened,
                              tmp=sum(p.stat().st_size for p in tmp.rglob('*') if p.is_file()))), flush=True)
        time.sleep(3)
    t.quit()
    assert (t.work/'sample.zip').read_bytes() == original
    assert not proc.exists()
    # F4 creates a private per-user reader root, shared across live processes.
    # rmdir refuses any surviving reader, note, lock or payload.
    root = tmp / f'taba-layers-{os.geteuid()}'
    assert root.is_dir() and not root.is_symlink()
    assert root.stat().st_uid == os.geteuid() and root.stat().st_mode & 0o077 == 0
    root.rmdir()
    assert not list(tmp.iterdir())
    print('clean exit', count, time.monotonic()-start, flush=True)
