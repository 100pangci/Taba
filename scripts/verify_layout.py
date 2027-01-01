"""Exercise desktop layout changes in a disposable X11 or Wayland session."""
import importlib.util
import json
from pathlib import Path
import re
import sys
import time

spec = importlib.util.spec_from_file_location('lab', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def drag(start, end):
    if t.wayland:
        x, y = 0, 46
    else:
        geo = t.win.get_geometry()
        x, y = geo.x, geo.y
    t.move(x + start[0], y + start[1])
    time.sleep(.12)
    t.button(True)
    try:
        for step in range(1, 9):
            t.move(x + start[0] + (end[0] - start[0]) * step // 8,
                   y + start[1] + (end[1] - start[1]) * step // 8)
            time.sleep(.055)
    finally:
        t.button(False)


def modal():
    return tuple(map(int, re.search(r'modal=([0-9,]+)', t.latest('layout'))[1].split(',')))


with lab.Desktop(*sys.argv[1:]) as t:
    cfg = t.home / 'config/taba/settings.json'
    (t.work / '样本.inf').write_text('sample')
    t.launch()
    t.frame('Command(Add)@5,28',kind='layout')
    drag((43, 60), (195, 60))
    t.frame('Command(Add)@157,28',kind='layout')
    assert json.loads(cfg.read_bytes())['tool_order'] == [1,2,0,3,4,5,6]
    t.frame('depth=0')
    t.capture('reordered')
    t.key('F9','Right','Right','Right','Return')
    t.frame('depth=1','field=format')
    x,y,w,h = modal()
    drag((x+w-8,y+h-8),(x+w+55,y+h-90))
    lab.wait(lambda: modal()[2] > w and modal()[3] < h, 'resized settings')
    t.capture('resized')
    t.key('Escape')
    t.frame('depth=0')
    t.quit()
    t.launch()
    t.frame('Command(Add)@157,28',kind='layout')
    t.quit()
    print(t.backend, 'toolbar order, modal resizing and restart OK')
