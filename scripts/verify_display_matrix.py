"""Capture only synthetic desktop controls and PTY rows on private displays."""
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import termios


def module(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name+'.py'))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


lab, ui = module('desktop_linux'), module('pty_linux')
ui.exe = Path(sys.argv[1]).resolve(strict=True)
out = Path(sys.argv[2]).resolve()
out.mkdir(exist_ok=True, parents=True)
root_arg = 'capture_root' if os.getenv('TABA_VIRTUAL_KWIN') == '1' else 'xvfb_root'
with tempfile.TemporaryDirectory(prefix='taba-display-',dir='/tmp') as temp, lab.Desktop(
        ui.exe, out, 'x11', **{root_arg:temp}) as t:
    cfg = t.home / 'config/taba/settings.json'
    for ext in ('inf','cat'):
        (t.work / ('device.'+ext)).write_bytes(b'layout sample')
    for tag,language,theme,scale,title in [
            ('zh-CN','Chinese','light',1,'文件'),
            ('zh-TW','Traditional','dark',1.25,'檔案'),
            ('en','English','dark',1,'File'),
            ('ja','Japanese','light',1.25,'ファイル')]:
        cfg.write_text(json.dumps(dict(language=tag, theme=theme,terminal_theme=theme)))
        t.env['GPUI_X11_SCALE_FACTOR'] = str(scale)
        if tag == 'en':
            t.env['TABA_RAR'] = str(t.home / 'missing-rar')
        else:
            t.env.pop('TABA_RAR', None)
        t.launch()
        t.win.configure(x=0,y=0,width=int(1000*scale),height=int(660*scale))
        t.d.sync()
        t.frame('language='+language, 'dark='+str(theme=='dark').lower())
        t.frame('viewport=1000x660',f'scale={scale} ',kind='layout')
        assert t.win.get_geometry().x == t.win.get_geometry().y == 0
        t.key('Home','Down','space','Down','space')
        t.frame('marked=2')
        frame = t.capture(tag+'-source',f'{int(1000*scale)}x{int(660*scale)}+0+0',private=True)
        t.run('magick' if shutil.which('magick') else 'convert',frame,'-strip',
              '-fill','#323943','-draw',f'rectangle 0,{int(86*scale)-1} {int(1000*scale)},{int(118*scale)+1}',
              out/(tag+'-main.png'))
        t.key('F9','Right','Right','Right','Return')
        t.frame('depth=1','field=format')
        layout=t.frame('Ok@',kind='layout')
        x,y,w,h=map(int,re.search(r'modal=([0-9,]+)',layout)[1].split(','))
        assert w==704 and h>400 and x==148, layout.split('modal=')[-1][:22]
        # Remove the entire dynamic header, including wrapped engine and path labels.
        area=f'{int(w*scale)}x{int(h*scale)}+{int(x*scale)}+{int(y*scale)}'
        frame=t.capture(tag+'-dialog',area,private=True)
        t.run('magick' if shutil.which('magick') else 'convert',frame,'-strip',
              '-fill','#323943','-draw',f'rectangle 0,{int(36*scale)} {int(w*scale)},{int(160*scale)}',
              out/(tag+'-settings.png'))
        t.key('Escape')
        t.frame('depth=0','marked=2')
        width, height = (1280, 800) if tag == 'en' else (900, 600)
        t.win.configure(width=int(width*scale), height=int(height*scale))
        t.d.sync()
        t.frame(f'viewport={width}x{height}', kind='layout')
        t.key('F2')
        t.frame('depth=1', 'field=name')

        def packing_frame(label):
            layout = t.frame('Ok@', 'Close@', kind='layout')
            x, y, w, h = map(int, re.search(r'modal=([0-9,]+)',layout)[1].split(','))
            assert 0 <= x < x+w <= width and 0 <= y < y+h <= height
            assert t.win.get_geometry().x == t.win.get_geometry().y == 0
            area = f'{int(w*scale)}x{int(h*scale)}+{int(x*scale)}+{int(y*scale)}'
            t.capture(f'{tag}-{label}-{width}x{height}', area)

        packing_frame('general')
        if tag == 'en':
            t.key('Tab', 'Tab', 'Tab')
            t.frame('field=format')
            t.key('Right', 'Right', 'Control_L+Page_Down')
            t.frame('depth=1', 'field=dict')
            packing_frame('rar-missing')
        t.key('Escape')
        t.frame('depth=0', 'marked=2')
        t.win.configure(width=int(1000*scale),height=int(660*scale))
        t.d.sync()
        t.frame('viewport=1000x660', kind='layout')
        if scale == 1:
            # The isolated work directory contains synthetic names only.
            # Record the actual viewport before exporting any full frame.
            for i in range(42):
                (t.work / f'{i:02}-驱动ドライバ-release-notes.log').write_bytes(b'x' * i)
            t.key('F5')
            t.frame('rows=44 ',kind='layout')
            t.frame('marked=2')
            t.key('Escape')
            t.frame('marked=0')
            t.key('Home','Down','space','Down','space')
            t.frame('marked=2')
            for width,height in [(900,600),(1280,800)]:
                t.win.configure(x=0,y=0,width=width,height=height)
                t.d.sync()
                t.frame(f'viewport={width}x{height}', 'scale=1 ', 'rows=44 ',kind='layout')
                assert t.win.get_geometry().x == t.win.get_geometry().y == 0
                t.capture(f'{tag}-{width}x{height}',f'{width}x{height}+0+0')
            for path in t.work.glob('*.log'):
                path.unlink()
        t.quit()
        env = dict(t.env, TERM='xterm-256color')
        for var in ('DISPLAY','WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS'):
            env.pop(var,None)
        a=ui.Terminal(t.work,110,32,env=env,root=t.home,prefix=tag)
        try:
            for width,height in [(110,32),(57,15)]:
                a.resize(width,height)
                screen=a.wait_for(title,predicate=lambda text:'device.inf' in text and 'device.cat' in text)
                rows=screen.splitlines()[1:]
                rows[2]=''
                safe='\n'.join(rows)
                assert str(t.home) not in safe and 'taba-display-' not in safe
                (out/f'{tag}-{width}x{height}.txt').write_text(safe+'\n')
            a.key('f2')
            screen = a.read(.5)
            assert 'device.' in screen
            (out/f'{tag}-general-57x15.txt').write_text(
                re.sub(r'[^\s│]*display-[a-z0-9_-]+/clients', '<fixture>', screen.replace(str(t.home), '<fixture>'))+'\n')
            a.key('esc')
            a.wait_for(title)
            a.key('q')
            assert a.process.wait(timeout=8)==0 and termios.tcgetattr(a.fd)==a.initial_termios
        finally:
            a.close()
        print(tag,theme,scale,'passed',flush=True)
