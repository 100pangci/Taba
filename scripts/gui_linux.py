"""在单独的 rootful Xwayland 内驱动真实 GPUI 窗口，绝不向宿主会话注入事件。"""
import os, sys, tempfile, subprocess as sp, time, secrets, struct, select, json, zipfile
import runpy
from pathlib import Path
from Xlib import X, XK
from Xlib.ext import xtest

exe=Path(sys.argv[1]).resolve(strict=True)
out=Path(sys.argv[2]).resolve()
out.mkdir(parents=True,exist_ok=True)
mode=sys.argv[3]
fixture=Path(__file__).resolve().parents[1]/'crates/taba-core/tests/data/打印机驱动.zip'
os.umask(0o077)

def pack(data):return struct.pack('!H',len(data))+data
with tempfile.TemporaryDirectory(prefix='taba-x-') as tmp:
    root=Path(tmp);work=root/'样本';work.mkdir()
    (work/fixture.name).write_bytes(fixture.read_bytes())
    auth=root/'auth';cookie=secrets.token_bytes(16)
    def record(number):return b'\xff\xff'+pack(b'')+pack(number)+pack(b'MIT-MAGIC-COOKIE-1')+pack(cookie)
    auth.write_bytes(record(b''))
    r,w=os.pipe()
    server=sp.Popen(['/usr/bin/Xwayland','-displayfd',str(w),'-nolisten','tcp','-geometry','1200x800','-auth',auth,'-noreset'],pass_fds=(w,),stdout=sp.DEVNULL,stderr=sp.DEVNULL)
    os.close(w)
    app=None
    try:
        assert select.select([r],[],[],10)[0]
        n=os.read(r,32).strip();os.close(r);assert n.isdigit()
        name=':'+n.decode();assert name!=os.environ.get('DISPLAY')
        auth=root/'client-auth'
        auth.write_bytes(record(n)+b'\x01\x00'+pack(os.uname().nodename.encode())+pack(n)+pack(b'MIT-MAGIC-COOKIE-1')+pack(cookie))
        os.environ.update(DISPLAY=name,XAUTHORITY=str(auth),HOME=tmp,XDG_CONFIG_HOME=tmp+'/cfg',XDG_STATE_HOME=tmp+'/state',XDG_CACHE_HOME=tmp+'/cache',XDG_RUNTIME_DIR=tmp,XDG_SESSION_TYPE='x11')
        os.environ.pop('WAYLAND_DISPLAY',None)
        # Chinese OCR fixtures must not inherit the host language or dark mode.
        config=root/'cfg/taba/settings.json'
        config.parent.mkdir(exist_ok=True,parents=True)
        config.write_text(json.dumps({'language':'zh-CN','theme':'light'}))
        desktop = runpy.run_path(str(Path(__file__).with_name('desktop_linux.py')))
        d = desktop['private_display'](name, server)
        screen = d.screen().root
        trace = root / 'events'
        with trace.open('wb') as sink:
            app = sp.Popen([exe, '--gui', '--', work], cwd=work, stdout=sp.DEVNULL,
                           stderr=sink, env=dict(os.environ, TABA_UI_PROBE='1'))
        for _ in range(150):
            assert app.poll() is None and server.poll() is None
            wins=[i for i in screen.query_tree().children if i.get_attributes().map_state==X.IsViewable and i.get_geometry().width>=780 and i.get_geometry().height>=500]
            if wins:break
            time.sleep(.08)
        assert wins,'未出现 Taba 窗口'
        window=wins[0];d.sync();time.sleep(.65)
        geom=window.get_geometry();keys=clicks=0
        def capture(label):
            time.sleep(.32)
            sp.run(['magick','import','-silent','-window',str(window.id),'-strip',out/f'{mode}-{label}.png'],check=True,timeout=8)
        def key(*names):
            global keys
            for k in names:
                code=d.keysym_to_keycode(XK.string_to_keysym(k));assert code
                xtest.fake_input(d,X.KeyPress,code);xtest.fake_input(d,X.KeyRelease,code);d.sync();time.sleep(.18);keys+=1
        def click(x,y,count=1):
            global clicks
            xtest.fake_input(d,X.MotionNotify,x=geom.x+x,y=geom.y+y);d.sync()
            for _ in range(count):
                xtest.fake_input(d,X.ButtonPress,1);xtest.fake_input(d,X.ButtonRelease,1);d.sync();clicks+=1;time.sleep(.06)
            time.sleep(.3)
        capture('main')
        if mode=='keyboard':
            key('Return','Return','Down','Return');capture('folder')
            key('space','Down','space','F6');capture('extract');key('Return');capture('result')
            key('Escape','BackSpace','BackSpace','BackSpace');capture('return')
        elif mode=='mouse':
            for y in [194,194,218]:click(110,y,2)
            capture('folder');click(19,194);click(19,218);click(115,48);capture('extract')
            x, y, w, h = desktop['probe_box'](trace, app, 'Ok')
            boundary = trace.stat().st_size
            click(x + w//2, y + h//2)
            x, y, w, h = desktop['probe_box'](trace, app, 'Ok', offset=boundary, only=True)
            capture('result')
            click(x + w//2, y + h//2)
            for _ in range(3):click(85,115)
            capture('return')
        elif mode=='mouse-rar':
            click(42,53);click(814,303);capture('choices');click(318,382);capture('format')
            click(181,480);click(568,548);capture('submitted');click(960,15);capture('tasks')
        elif mode=='rar':
            key('F2','Tab','Tab','Tab','Right','Right');capture('rar');key('Tab','Tab','Return');capture('advanced')
        if mode in ('mouse','keyboard'):
            files=[p for p in work.rglob('*') if p.is_file() and p.suffix!='.zip']
            assert len(files)==2,[p.name for p in files]
            assert {p.name for p in files} == {'打印机.cat', '打印机.inf'}
            with zipfile.ZipFile(fixture) as z:
                for p in files:assert z.read('Drivers/x64/'+p.name)==p.read_bytes()
        print(json.dumps(dict(host='isolated Xwayland',width=geom.width,height=geom.height,keys=keys,mouse=clicks)))
    finally:
        for p in [app,server]:
            if p and p.poll() is None:
                p.terminate()
                try:p.wait(timeout=5)
                except sp.TimeoutExpired:p.kill();p.wait()
