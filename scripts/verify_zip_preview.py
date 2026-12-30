"""Compare ZIP choices on GPUI at native and fractional X11 scales."""
import importlib.util
from pathlib import Path
import sys
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)

def capture(scale, dark):
    with lab.Desktop(sys.argv[1], sys.argv[2], "x11") as app:
        app.env['GPUI_X11_SCALE_FACTOR'] = str(scale)
        app.env['TMPDIR'] = str(app.home)
        archive = app.work/'example.zip'
        with zipfile.ZipFile(archive, 'w') as z:
            z.writestr('cafe.txt', 'untouched')
            z.writestr('manual.txt', 'guide')
        original = archive.read_bytes().replace(b'cafe.txt', '中文.txt'.encode('gbk'))
        archive.write_bytes(original)
        app.launch()
        app.win.configure(x=0, y=0, width=int(940*scale), height=int(590*scale))
        app.d.sync()
        print(app.frame(f'scale={scale} ', kind='layout'), flush=True)
        if dark:
            app.key('F11', 'F12')
            app.frame('dark=true', 'language=English')
        app.key('Home', 'Down', 'Return')
        app.frame('rows=2 ', kind='layout')
        app.key('Alt_L+Return')
        app.frame('Decode@', kind='layout')
        app.key('Shift_L+Tab', 'Return', 'Down', 'Down', 'Return')
        before = sys.argv[4:] == ['--before']
        print(app.frame('Decode@' if before else 'Apply@', kind='layout'), flush=True)
        app.capture('dark-en-150' if dark else 'light-zh-100',
                    f'{int(940*scale)}x{int(455*scale)}+0+{int(135*scale)}')
        if before:
            app.key('Escape')
        else:
            app.key('Tab', 'Return')
            app.frame('depth=0', 'loading=false', 'busy=false')
            app.key('Alt_L+Return')
            app.frame('Decode@', kind='layout')
            app.key('Escape')
        app.quit()
        assert archive.read_bytes() == original


capture(1.5 if sys.argv[3] == "dark" else 1, sys.argv[3] == "dark")
