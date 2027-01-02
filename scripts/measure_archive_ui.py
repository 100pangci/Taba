"""Time XTEST input to confirmed GPUI layout with a fixtures.large_files ZIP."""
import hashlib
import importlib.util
import json
from pathlib import Path
import shutil
import sys
import time

spec = importlib.util.spec_from_file_location('lab', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def measure(t, key, kind, *conditions):
    """Bypass the normal key helper's settling delay for the timed event."""
    offset = t.trace.stat().st_size
    code = t.d.keysym_to_keycode(lab.XK.string_to_keysym(key))
    assert code
    start = time.monotonic()
    for event in (lab.X.KeyPress, lab.X.KeyRelease):
        lab.xtest.fake_input(t.d, event, code)
    t.d.sync()
    while time.monotonic() - start < 60:
        line = t.latest(kind, offset)
        if all(condition in line for condition in conditions):
            return round((time.monotonic() - start) * 1000, 2)
        time.sleep(.004)
    raise AssertionError((key, conditions, line[:120]))


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def sample_process(t):
    proc = Path('/proc') / str(t.app.pid)
    metrics = {line.split(':')[0]: int(line.split()[1])
               for line in (proc / 'status').read_text().splitlines()
               if line.startswith(('VmHWM:', 'VmRSS:', 'RssAnon:', 'RssFile:', 'Threads:',
                                   'voluntary_ctxt_switches:', 'nonvoluntary_ctxt_switches:'))}
    metrics['fd'] = len(list((proc / 'fd').iterdir()))
    metrics.update({line.split(':')[0]: int(line.split()[1])
                    for line in (proc / 'io').read_text().splitlines()})
    ticks = (proc / 'stat').read_text().rsplit(')', 1)[1].split()
    metrics['cpu_ticks'] = int(ticks[11]) + int(ticks[12])
    return metrics


def run(exe, archive, count, output):
    assert __debug__ and count in (100000, 1000000)
    with lab.Desktop(exe, output, 'x11') as t:
        sample = t.work / 'sample.zip'
        shutil.copyfile(archive, sample)
        result = dict(rows=count, archive=digest(sample), elf=digest(t.exe))
        start = time.monotonic()
        t.launch()
        result['launch_ms'] = round((time.monotonic() - start) * 1000, 2)
        result['initial'] = sample_process(t)
        t.key('Home', 'Down')
        result['open_ms'] = measure(t, 'Return', 'layout', f'rows={count} ')
        t.frame('loading=false', 'busy=false')
        result['opened'] = sample_process(t)
        result['end_ms'] = measure(t, 'End', 'layout', f'cursor={count} ')
        t.key('Tab', 'Tab', 'Tab', 'Tab')
        t.frame('focus=Header')
        # The folder stays first. The previously last document becomes row two.
        result['sort_ms'] = measure(t, 'Return', 'layout', 'cursor=2 ', f'rows={count} ')
        t.frame('loading=false', 'busy=false', 'focus=List')
        result['sorted'] = sample_process(t)
        # F3 recursively searches the archive. This is not a local filter.
        t.key('F3')
        t.frame('depth=1', 'field=query')
        t.key(*'099998')
        result['filter_ms'] = measure(t, 'Return', 'layout', 'rows=1 ')
        t.frame('loading=false', 'depth=0')
        result['found'] = sample_process(t)
        t.quit()
        assert digest(sample) == result['archive']
        print(json.dumps(result), flush=True)


if __name__ == '__main__':
    run(sys.argv[1], Path(sys.argv[2]), int(sys.argv[3]), sys.argv[4])
