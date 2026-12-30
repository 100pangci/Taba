"""Run under isolated-kde.sh with python-xlib, the Taba executable and an output directory."""
import importlib.util
import json
from pathlib import Path
import sys
import time
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


with lab.Desktop(sys.argv[1], sys.argv[2], 'x11') as t:
    def edit(*args):
        return json.loads(t.run(t.exe, 'edit', *args, '--json'))['data']

    archive = t.work / 'siblings.zip'
    expected = {'a.txt': b'hello\n', 'b.txt': b'hello\n', 'other.txt': b'sentinel'}
    with zipfile.ZipFile(archive, 'w') as z:
        for name, content in expected.items():
            z.writestr(name, content)
    docs = {}
    windows = {}
    for name in ('a.txt', 'b.txt'):
        docs[name] = edit('checkout', archive, '--entry', name)
        t.spawn(['kwrite', docs[name]['file']])
        windows[name] = lab.wait(lambda: next((w for w in t.windows() if w not in windows.values()
                                and w.get_wm_class() and 'kwrite' in w.get_wm_class()[0].lower()), None),
                                'new KWrite window')
        time.sleep(.8)
    for name, letter in [('a.txt', 'x'), ('b.txt', 'y'), ('a.txt', 'z')]:
        t.activate(windows[name])
        t.key('Control_L+Home', 'Delete', letter, 'Control_L+s')
        expected[name] = (letter + 'ello\n').encode()
        lab.wait(lambda: Path(docs[name]['file']).read_bytes() == expected[name], 'KWrite save')
        state = edit('check', docs[name]['id'])
        assert state['changed']
        assert not edit('apply', state['id'], '--sha256', state['sha256'])['changed']
        with zipfile.ZipFile(archive) as z:
            assert z.testzip() is None and len(z.namelist()) == len(expected)
            assert {n: z.read(n) for n in z.namelist()} == expected
    print('KWrite two live documents, Taba CLI A/B/A and ZIP readback OK')
