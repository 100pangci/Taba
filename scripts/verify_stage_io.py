"""Leave an inner archive during a delayed unlink in a private GPUI child."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import re
import sys
import time
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)

with lab.Desktop(*sys.argv[1:4]) as t:
    private = t.home / 'scratch'
    private.mkdir()
    t.env['TMPDIR'] = str(private)
    inner = io.BytesIO()
    with zipfile.ZipFile(inner, 'w') as z:
        for i in range(4):
            z.writestr(str(i), b'test')
    with zipfile.ZipFile(t.work / 'bundle.zip', 'w') as z:
        z.writestr('inner.zip', inner.getvalue())
        z.writestr('unused', b'other')
    trace = t.home / 'remove'
    t.launch(['strace', '-ff', '--seccomp-bpf', '--kill-on-exit', '-qq', '-yy', '-ttt', '-T',
              '-e', 'trace=unlinkat', '-e', 'inject=unlinkat:delay_enter=2400ms:when=1', '-o', trace])
    for rows in (2, 4):
        start = t.trace.stat().st_size
        t.key('Home', 'Down', 'Return')
        t.frame('rows=%d ' % rows, offset=start, kind='layout')
    (stage,) = private.rglob('.taba-*')
    assert (stage / '0').read_bytes() == inner.getvalue()
    start = t.trace.stat().st_size
    t.key('BackSpace')
    t.frame('rows=2 ', offset=start, kind='layout')
    time.sleep(.15)
    t.key('F11', 'Home')
    t.frame('dark=true', 'depth=0', 'loading=false', offset=start)
    t.frame('rows=2 ', 'cursor=0 ', offset=start, kind='layout')
    drawn = time.time()
    lab.wait(lambda: not stage.exists(), 'released nested stage', 12)
    t.quit()
    times = [tuple(map(float,m)) for stream in t.home.glob("remove.*")
             for line in stream.read_text().splitlines() if str(stage) in line
             for m in re.findall(r'(\d{10}\.\d+) unlinkat\(.*\(DELAYED\) <([\d.]+)>',line)]
    assert len(times) == 1, times
    when, elapsed = times[0]
    result = dict(backend=t.backend, delay_ms=round(elapsed * 1000),
                  drawn_ms=round((drawn-when)*1000), elf=hashlib.sha256(t.exe.read_bytes()).hexdigest())
    print(result)
    assert elapsed >= 2.39 and when < drawn < when + elapsed, 'return to parent blocked on stage deletion'
    assert not list(private.rglob('.taba-*'))
    (t.out / 'cleanup.json').write_text(json.dumps(result,indent=2) + '\n')
