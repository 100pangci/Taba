"""在单独的 rootful Xwayland 内驱动真实 GPUI 窗口，绝不向宿主会话注入事件。"""
import os, sys, tempfile, subprocess as sp, time, secrets, struct, select, json, shutil
from pathlib import Path
from Xlib import display, X, XK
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
    fmt={'create':'rar','zip':'zip','7z':'7z'}.get(sys.argv[4] if len(sys.argv)>4 else '')
    create=bool(fmt)
    batch=len(sys.argv)>4 and sys.argv[4].startswith('batch')
    if batch:
        import zipfile
        (work/'packs/sub').mkdir(parents=True)
        for loc in ['packs/a.zip','packs/sub/b.zip','c.zip']:
            with zipfile.ZipFile(work/loc,'w') as z:z.writestr(Path(loc).stem+'.txt',loc.encode())
    elif create:
        (work/'a.txt').write_text('中文 日本語')
        (work/'b.txt').write_bytes(b'taba')
    else:(work/fixture.name).write_bytes(fixture.read_bytes())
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
        auth.write_bytes(record(n)+b'\x01\x00'+pack(os.uname().nodename.encode())+pack(n)+pack(b'MIT-MAGIC-COOKIE-1')+pack(cookie))
        os.environ.update(DISPLAY=name,XAUTHORITY=str(auth),HOME=tmp,XDG_CONFIG_HOME=tmp+'/cfg',XDG_STATE_HOME=tmp+'/state',XDG_CACHE_HOME=tmp+'/cache',XDG_RUNTIME_DIR=tmp,XDG_SESSION_TYPE='x11')
        os.environ.pop('WAYLAND_DISPLAY',None)
        d=display.Display(name);screen=d.screen().root
        app=sp.Popen([exe,work],cwd=work,stdout=sp.DEVNULL)
        for _ in range(150):
            assert app.poll() is None and server.poll() is None
            wins=[i for i in screen.query_tree().children if i.get_attributes().map_state==X.IsViewable and i.get_geometry().width>=780 and i.get_geometry().height>=500]
            if wins:break
            time.sleep(.08)
        assert wins,'未出现 Taba 窗口'
        window=wins[0];d.sync();time.sleep(.65)
        geom=window.get_geometry();keys=clicks=text=0;start=time.monotonic()
        def failure_counts(exc_type,value,traceback):
            import hashlib
            details=dict(elf=hashlib.sha256(exe.read_bytes()).hexdigest(),keys=keys,mouse=clicks,text=text)
            (out/'incomplete.json').write_text(json.dumps(details)+'\n')
            sys.__excepthook__(exc_type,value,traceback)
        sys.excepthook=failure_counts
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
        mouse=mode=='mouse'
        assert mode in ('keyboard','mouse')
        def settings(label):
            if mouse:click(200,15);click(220,40)
            else:key('F9','Right','Right','Right','Return')
            capture(label)
        def write_path(value):
            global text
            for ch in value:
                name={'/':'slash','-':'minus','.':'period'}.get(ch,ch)
                code=d.keysym_to_keycode(XK.string_to_keysym(name));assert code
                xtest.fake_input(d,X.KeyPress,code);xtest.fake_input(d,X.KeyRelease,code);d.sync();time.sleep(.025);text+=1
        checks={}
        if batch:
            if mouse:click(19,194);click(19,218);click(115,48)
            else:key('space','Down','space','F6')
            capture('initial')
            if mouse:click(181,441);click(716,360);click(340,360);write_path('out')
            else:
                ctrl=d.keysym_to_keycode(XK.string_to_keysym('Control_L'))
                xtest.fake_input(d,X.KeyPress,ctrl);key('a');xtest.fake_input(d,X.KeyRelease,ctrl);d.sync();write_path('out')
                key(*['Tab']*4,'space',*['Tab']*9)
            capture('recursive')
            choice=int(sys.argv[4][5:] or '4')
            previous=(out/f'{mode}-recursive.png').read_bytes()
            for i in range(choice):
                if mouse:click(818,391);capture('dropdown'+str(i));click(370,[453,484,515,422][i])
                else:key('Right')
                capture('layout'+str(i))
                current=(out/f'{mode}-layout{i}.png').read_bytes()
                assert current!=previous, '布局操作后画面未变化'
                previous=current
            if mouse:click(686,610)
            else:key(*['Tab']*7,'Return')
            capture('exclude')
            if mouse:click(181,360);click(702,457)
            else:key('Tab','space','Tab','Return')
            capture('preview')
            if mouse:click(584,610)
            else:key('Tab','Tab','Return')
            capture('result')
            left,right={1:('out/a/a.txt','out/sub/b/b.txt'),2:('out/a.txt','out/b.txt'),3:('packs/a/a.txt','packs/sub/b/b.txt'),4:('out/a/a.txt','out/b/b.txt')}[choice]
            assert {str(p.relative_to(work)):p.read_bytes() for p in work.rglob('*') if p.is_file() and p.suffix!='.zip'}=={left:b'packs/a.zip',right:b'packs/sub/b.zip'}
            checks=['scan','recursive','exclude','two_outputs','layout_'+str(choice)]
            if choice==4:checks.append('four_layouts')
            if mouse:click(793,422)
            else:key('Escape')
        elif sys.argv[4:]==['driver']:

            import zipfile, hashlib
            capture('main')
            if mouse:
                for y in [194,194,218]:click(110,y,2)
                capture('folder');click(19,194);click(19,218);click(115,48);capture('extract')
                click(702,462)
            else:
                key('Return','Return','Down','Return');capture('folder')
                key('space','Down','space','F6');capture('extract');key('Return')
            capture('result')
            if mouse:
                click(793,422)
                for _ in range(3):click(85,115)
            else:key('Escape','BackSpace','BackSpace','BackSpace')
            with zipfile.ZipFile(fixture) as z:
                expected={n:hashlib.sha256(z.read('Drivers/x64/'+n)).hexdigest() for n in ('打印机.cat','打印机.inf')}
            files=[p for p in work.rglob('*') if p.is_file() and p!=work/fixture.name]
            assert len(files)==2 and {p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in files}==expected
            assert not any(p.is_dir() and p.name.lower()=='arm64' for p in work.rglob('*'))
            checks=dict(extract_selected=True,content_match=True,return_to_archive=True)
        elif create:
            capture('main')
            index=['zip','7z','rar'].index(fmt)
            if mouse:
                click(19,194);click(19,218);click(42,53)
                if index:click(814,303);capture('choices');click(318,320+31*index)
            else:key('space','Down','space','F2','Tab','Tab','Tab',*['Right']*index,*['Tab']*5)
            capture('format')
            if mouse:click(568,548 if fmt=='rar' else 523)
            else:key('Return')
            deadline=time.monotonic()+5
            while not list(work.glob('*.'+fmt)) and time.monotonic()<deadline:time.sleep(.05)
            capture('result')
            archive,=work.glob('*.'+fmt)
            dest=root/'readback';dest.mkdir()
            tool=shutil.which('rar' if fmt=='rar' else '7z');assert tool
            for verb in ['t','x']:
                flags=['-cfg-','-idq'] if fmt=='rar' else ['-t'+fmt]
                sp.run([tool,verb,*flags,'--',archive],cwd=dest,check=True,capture_output=True,stdin=sp.DEVNULL,timeout=10)
            checks={fmt+'_create':True,fmt+'_independent_readback':True}
            assert {f.name:f.read_bytes() for f in dest.iterdir()}=={'a.txt':'中文 日本語'.encode(),'b.txt':b'taba'}
            if mouse:click(793,422)
            else:key('Escape')
        else:
            capture('main');settings('auto')
            path=os.environ.get('TABA_TEST_RAR_PATH') or shutil.which('rar')
            assert Path(path).is_absolute()
            cfg=root/'cfg/taba/settings.json'
            for label,value in [('explicit',path),('missing','/usr/bin/notrar'),('reset','')]:
                if mouse:
                    if label!='explicit':click(805,480)
                    click(390,480)
                else:
                    key(*['Tab']*8)
                    if label!='explicit':
                        for name in ('Control_L','a'):
                            xtest.fake_input(d,X.KeyPress,d.keysym_to_keycode(XK.string_to_keysym(name)))
                        for name in ('a','Control_L'):
                            xtest.fake_input(d,X.KeyRelease,d.keysym_to_keycode(XK.string_to_keysym(name)))
                        keys+=2;d.sync();time.sleep(.1);key('BackSpace')
                write_path(value);capture(label+'-edit')
                if mouse:click(700,577)
                else:key('Return')
                capture(label+'-saved')
                assert cfg.exists() and (json.loads(cfg.read_bytes()).get('rar_engine') or '')==value,label
                settings(label)
            if mouse:click(792,577)
            else:key('Escape')
        capture('return')
        if mouse:click(25,15);click(75,240)
        else:key('F9',*['Down']*8,'Return')

        assert app.wait(timeout=4)==0
        assert (keys if mouse else clicks)==0
        import hashlib
        print(json.dumps(dict(checks=checks,created=create,mouse=clicks,keys=keys,text=text,elf=hashlib.sha256(exe.read_bytes()).hexdigest(),elapsed=time.monotonic()-start)))
    finally:
        for p in [app,server]:
            if p and p.poll() is None:
                p.terminate()
                try:p.wait(timeout=5)
                except sp.TimeoutExpired:p.kill();p.wait()
