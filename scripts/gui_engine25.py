"""在单独的 rootful Xwayland 内驱动真实 GPUI 窗口，绝不向宿主会话注入事件。"""
import fcntl
import runpy
import os, sys, subprocess as sp, time, secrets, struct, json, shutil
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
workspace = runpy.run_path(str(Path(__file__).with_name("verify_smart_worker.py")))["isolated_ui_workspace"]
with workspace(exe, 'taba-x-') as tmp:
    root=Path(tmp);work=root/'样本';work.mkdir()
    roots_rar=len(sys.argv)>4 and sys.argv[4]=='79'
    advanced_rar=len(sys.argv)>4 and sys.argv[4]=='76'
    level=int(sys.argv[4])-70 if len(sys.argv)>4 and sys.argv[4] in ('70','71','72','73','74','75') else None
    level_names=('存储','最快','快速','标准','较好','最大')
    fmt={'create':'rar','zip':'zip','7z':'7z'}.get(sys.argv[4] if len(sys.argv)>4 else '')
    if roots_rar or level is not None or advanced_rar:fmt='rar'
    create=bool(fmt)
    batch=len(sys.argv)>4 and sys.argv[4].startswith('batch')
    scenario=sys.argv[4] if len(sys.argv)>4 else ''
    live=scenario=='appearance-job'
    if live:
        scenario='141'
        if sys.argv[3]!='keyboard':raise RuntimeError('偏好切换使用键盘路线')
    if scenario=='301':
        routes30=runpy.run_path(str(Path(__file__).with_name('routes30.py')))
        routes30['prepare'](work)
    elif scenario=='icon-theme':
        for i in range(55):
            if i%7==0:(work/f'folder{i:02d}').mkdir()
            else:(work/(f'note{i:02d}.'+('txt' if i%3==1 else 'tabafallback'))).write_bytes(b'test')
    elif scenario in ('recovery-multiple','salvage'):
        multi=scenario=='recovery-multiple'
        entry,output,verify=runpy.run_path(str(Path(__file__).with_name('repair_ui.py')))['prepare_partial'](work,out,multi)
    elif scenario=='recovery':
        verify_recovery=runpy.run_path(str(Path(__file__).with_name('repair_ui.py')))['prepare_recovery'](work, out)
    elif scenario=='202':
        verify_repaired=runpy.run_path(str(Path(__file__).with_name('repair_ui.py')))['prepare'](work, out)
    elif scenario=='102':
        (work/'inside').mkdir()
        (work/'inside'/'needle.txt').write_bytes(b'found')
        (work/'inside'/'other.txt').write_bytes(b'other')
        (work/'outside.txt').write_bytes(b'outside')
    elif scenario=='131':
        front=runpy.run_path(str(Path(__file__).with_name('foreground26.py')))['Foreground'](work,out)
    elif scenario in ('77','78'):
        import random
        secret=secrets.token_hex(12)
        payload=random.Random(2678).randbytes(11*1024*1024)
        (work/'data.bin').write_bytes(payload)
    elif scenario in ('141','142'):
        import zipfile
        jobs=root/'state/taba/jobs-v1'
        blocks=1024 if live else 256
        if scenario=='141':
            with (work/'payload.bin').open('wb') as stream:
                block=bytes(range(256))*4096
                for _ in range(blocks):stream.write(block)
        else:
            for stem in ('first','second'):
                with zipfile.ZipFile(work/(stem+'.zip'),'w') as archive:archive.writestr('note.txt',stem.encode())
        def observe_job():
            files=list(jobs.glob('*.json'))
            if len(files)!=1:raise RuntimeError('后台任务数不符')
            data=json.loads(files[0].read_bytes())
            if data['attempt']!=1 or len(data['children'])!=(1 if scenario=='141' else 2):raise RuntimeError('后台子项或重试次数不符')
            return data['job_id'],[v['status'] for v in data['children']]
        def verify_pause(job):
            for _ in range(120):
                if observe_job()==(job,['running']) and json.loads((jobs/(job+'.json')).read_bytes())['paused']:return
                time.sleep(.05)
            raise RuntimeError('未观察到原任务暂停',observe_job()[1])
        def verify_background(job):
            for _ in range(600 if live else 180):
                current,states=observe_job()
                if current!=job:raise RuntimeError('任务 ID 变化')
                if all(status=='completed' for status in states):break
                time.sleep(.1)
            else:raise RuntimeError('任务未完成',states)
            if scenario=='141':
                with zipfile.ZipFile(work/'payload.zip') as archive:
                    assert archive.namelist()==['payload.bin']
                    with archive.open('payload.bin') as stream:
                        for _ in range(blocks):assert stream.read(len(block))==block
                        assert not stream.read(1)
            else:
                assert {str(f.relative_to(work)):f.read_bytes() for f in work.rglob('note.txt')}=={'first/note.txt':b'first','second/note.txt':b'second'}
    elif scenario=='111':
        import zipfile
        dest=work/'pair';dest.mkdir();archive=work/'pair.zip'
        previous={'a.txt':b'first','b.txt':b'second'}
        incoming={'a.txt':b'new one','b.txt':b'new two'}
        with zipfile.ZipFile(archive,'w') as z:
            for filename,data in incoming.items():
                z.writestr(filename,data);(dest/filename).write_bytes(previous[filename])
        original=archive.read_bytes()
        def replace_conflict():
            changed=root/'external';changed.write_bytes(b'other process');changed.replace(dest/'a.txt')
            previous['a.txt']=b'other process'
        def verify_conflict(stage):
            files={p.name:p.read_bytes() for p in dest.iterdir()}
            expected=incoming if stage=='overwrite' else previous
            if any(files.get(k)!=v for k,v in expected.items()) or archive.read_bytes()!=original:raise RuntimeError('冲突处理改变了受保护文件',stage)
            extras={k:v for k,v in files.items() if k not in expected}
            if sorted(extras.values())!=(sorted(incoming.values()) if stage in ('rename','overwrite') else []):raise RuntimeError('改名副本不符',stage)
            return {k:((dest/k).stat().st_ino,(dest/k).stat().st_mtime_ns) for k in extras}
    elif scenario=='201':
        for i in range(4):(work/f'item{i}.txt').write_text(str(i))
    elif scenario in ('101','161'):(work/'pick.txt').write_bytes(b'picker')
    elif scenario=='151':
        import zipfile
        sample=work/'sample.zip'
        with zipfile.ZipFile(sample,'w') as z:z.writestr('note.txt',b'new')
        original=sample.read_bytes()
        dest=work/'sample';dest.mkdir();old=dest/'note.txt';old.write_bytes(b'old')
        jobs=root/'state/taba/jobs-v1'
        def observe(status,attempt):
            deadline=time.monotonic()+9
            while time.monotonic()<deadline:
                for path in jobs.glob('*.json'):
                    data=json.loads(path.read_bytes())
                    if data['attempt']==attempt and data['children'][0]['status']==status:return data
                time.sleep(.05)
            raise RuntimeError('未观察到后台状态',status,attempt)
        def verify_delivery():
            outputs=[f for f in dest.iterdir() if f!=old]
            if len(outputs)!=1 or outputs[0].read_bytes()!=b'new' or old.read_bytes()!=b'old' or sample.read_bytes()!=original:raise RuntimeError('冲突改名交付错误')
            stat=outputs[0].stat()
            return (stat.st_dev,stat.st_ino,stat.st_mtime_ns)
    elif scenario=='54':
        import zipfile
        (work/'data.txt').write_bytes(b'new')
        with zipfile.ZipFile(work/'data.zip','w') as z:z.writestr('old.txt',b'old')
        old=(work/'data.zip').read_bytes()
    elif scenario=='53':
        import random,hashlib,zipfile
        secret=secrets.token_hex(12)
        payload=random.Random(2605).randbytes(11*1024*1024)
        (work/'data.bin').write_bytes(payload)
    elif scenario=='12':
        import hashlib
        (root/'drop.txt').write_bytes(b'drop')
        (root/'keep.txt').write_bytes(b'keep')
        copies=[]
        for kind in ('zip','7z','rar'):
            folder=work if kind=='zip' else root/kind
            folder.mkdir(exist_ok=True)
            archive=folder/('copy.'+kind)
            args=['rar','a','-cfg-','-idq'] if kind=='rar' else ['7z','a','-t'+kind]
            sp.run([*args,'--',archive,'drop.txt','keep.txt'],cwd=root,env=dict(os.environ,HOME=tmp),check=True,capture_output=True,timeout=15)
            copies.append((kind,archive,archive.read_bytes()))
    elif scenario in ('3','11','13'):
        import zipfile,random
        with zipfile.ZipFile(work/'sample.zip','w') as z:
            for i in range(99998 if scenario=='3' else 2):z.writestr(f'item{i:06}.txt',str(i).encode())
            if scenario=='3':
                z.writestr('nested/needle.txt',b'PREVIEW TARGET 24680')
                z.writestr('nested/sibling.txt',b'not selected')
        if scenario=='11':
            (work/'sample').mkdir();(work/'sample/item000000.txt').write_bytes(b'old')
    elif scenario=='15':
        (root/'note').write_bytes(b'locked')
        secret=secrets.token_hex(12)
        sp.run([exe,'create',work/'locked.7z',root/'note','--encrypt-names','--password-stdin','--json'],input=(secret+'\n').encode(),cwd=root,env=dict(os.environ,HOME=tmp,XDG_CONFIG_HOME=tmp+'/cfg',XDG_STATE_HOME=tmp+'/state',XDG_RUNTIME_DIR=tmp),capture_output=True,check=True,timeout=20)
    elif scenario in ('8','10'):
        import random,zipfile
        (root/'sample.bin').write_bytes(random.Random(26).randbytes(390000))
        extras=['needle.txt'] if scenario=='8' else []
        if extras:(root/'needle.txt').write_bytes(b'volume selection')
        sp.run(['rar','a','-cfg-','-idq','-m0','-v128k','--',work/'set.rar','sample.bin',*extras],cwd=root,env=dict(os.environ,HOME=tmp),check=True,timeout=20)
        parts=sorted(work.glob('*.rar'))
        if len(parts)<3:raise RuntimeError('真实卷组不足')
        if scenario=='8':
            secret=secrets.token_hex(12)
            sp.run([exe,'create',work/'zzz.rar',root/'sample.bin','--volume-size','240KiB','--encrypt-names','--password-stdin','--json'],input=(secret+'\n').encode(),cwd=root,env=dict(os.environ,HOME=tmp,XDG_CONFIG_HOME=tmp+'/cfg',XDG_STATE_HOME=tmp+'/state',XDG_RUNTIME_DIR=tmp),capture_output=True,check=True,timeout=30)
            locked=sorted(work.glob('zzz*.rar'))
            if len(locked)!=2:raise RuntimeError('加密分卷夹具数量异常')
        if scenario=='10':
            secret=secrets.token_hex(12)
            parts[1].rename(root/parts[1].name)
            (work/'bad.zip').write_bytes(b'PK-broken')
            with zipfile.ZipFile(work/'good.zip','w') as z:z.writestr('note.txt',b'good')
            sp.run([exe,'create',work/'locked.7z',root/'sample.bin','--encrypt-names','--password-stdin','--json'],input=(secret+'\n').encode(),cwd=root,env=dict(os.environ,HOME=tmp,XDG_CONFIG_HOME=tmp+'/cfg',XDG_STATE_HOME=tmp+'/state',XDG_RUNTIME_DIR=tmp),capture_output=True,check=True,timeout=20)
    elif batch:
        import zipfile
        proof=sys.argv[4]=='batch2proof'
        destination='packs/out' if proof else 'out'
        base=work
        (base/'packs/sub').mkdir(parents=True)
        if proof:
            import random,os,hashlib
            payload=random.Random(2609).randbytes(300000)
            (root/'b.txt').write_bytes(payload)
            sp.run(['rar','a','-cfg-','-idq','-m0','-v128k','--',base/'packs/sub/b.rar','b.txt'],cwd=root,env=dict(os.environ,HOME=tmp),timeout=20,check=True)
            volumes=sorted((base/'packs/sub').glob('*.rar'))
            assert len(volumes)==3
            (base/destination).mkdir()
            sentinel=base/destination/'existing.zip'
            with zipfile.ZipFile(sentinel,'w') as z:z.writestr('unexpected.txt',b'not input')
            originals={f:f.read_bytes() for f in [sentinel,*volumes]}
        for loc in ['packs/a.zip','packs/sub/b.zip','c.zip']:
            if proof and loc=='packs/sub/b.zip':continue
            with zipfile.ZipFile(work/loc,'w') as z:z.writestr(Path(loc).stem+'.txt',loc.encode())
    elif create:
        if roots_rar:
            for folder in ('left','right'):
                (work/folder).mkdir()
                (work/folder/'same.txt').write_bytes(folder.encode())
        else:
            (work/'a.txt').write_text('中文 日本語')
            (work/'b.txt').write_bytes(b'taba')
            if level is not None or advanced_rar:(work/'b.txt').write_bytes(b'taba'*65536)
    elif not scenario:
        (root/'record.txt').write_bytes(b'RAR read check')
        (work/'verify').write_bytes(b'create check')
        sp.run(['rar','a','-cfg-','-idq','--',work/'source.rar','record.txt'],cwd=root,env=dict(os.environ,HOME=tmp),check=True,timeout=12)
    else:(work/fixture.name).write_bytes(fixture.read_bytes())
    if scenario=='10':
        shutil.copyfile(work/'locked.7z',work/'cancel.7z')
        shutil.copyfile(work/'good.zip',work/'00.zip')
        jobs=root/'state/taba/jobs-v1'
        def mixed_state(attempt):
            deadline=time.monotonic()+12
            states=[]
            while time.monotonic()<deadline:
                for path in jobs.glob('*.json'):
                    data=json.loads(path.read_bytes())
                    if data['attempt']!=attempt:continue
                    states=[c['status'] for c in data['children']]
                    if not set(states).intersection(('queued','running')):return data,states
                time.sleep(.05)
            raise RuntimeError('混合批次未稳定',states)
    auth=root/'auth';cookie=secrets.token_bytes(16)
    def record(number):return b'\xff\xff'+pack(b'')+pack(number)+pack(b'MIT-MAGIC-COOKIE-1')+pack(cookie)
    auth.write_bytes(record(b''))
    # 多个批次共享宿主合成器，独占测试窗口直到进程退出。
    socket=Path(os.environ.get('WAYLAND_DISPLAY','wayland-0'))
    guard_dir=socket.parent if socket.is_absolute() and os.environ.get('TABA_VIRTUAL_KWIN')=='1' else Path(__file__).resolve().parent
    guard=os.open(guard_dir,os.O_RDONLY|os.O_DIRECTORY)
    fcntl.flock(guard,fcntl.LOCK_EX)
    r,w=os.pipe()
    server=sp.Popen(['/usr/bin/Xwayland','-displayfd',str(w),'-nolisten','tcp','-geometry','1200x800','-auth',auth,'-noreset'],pass_fds=(w,),stdout=sp.DEVNULL,stderr=sp.DEVNULL)
    os.close(w)
    app=bus=None
    tty_master=tty_slave=probe_fd=None
    try:
        try:
            desktop = runpy.run_path(str(Path(__file__).with_name('desktop_linux.py')))
            n = desktop['display_number'](r)
        finally:
            os.close(r)
        name=':'+n.decode();assert name!=os.environ.get('DISPLAY')
        auth=root/'client-auth'
        auth.write_bytes(record(n)+b'\x01\x00'+pack(os.uname().nodename.encode())+pack(n)+pack(b'MIT-MAGIC-COOKIE-1')+pack(cookie))
        os.environ.update(DISPLAY=name,XAUTHORITY=str(auth),HOME=tmp,XDG_CONFIG_HOME=tmp+'/cfg',XDG_STATE_HOME=tmp+'/state',XDG_CACHE_HOME=tmp+'/cache',XDG_RUNTIME_DIR=tmp,XDG_SESSION_TYPE='x11')
        os.environ.pop('WAYLAND_DISPLAY',None)
        # Chinese OCR fixtures must not inherit the host language or dark mode.
        config=root/'cfg/taba/settings.json'
        config.parent.mkdir(exist_ok=True,parents=True)
        config.write_text(json.dumps({'language':'zh-CN','theme':'light'}))
        if scenario=='icon-theme':
            icon_config = root/'cfg/kdeglobals'
            icon_config.write_text('[Icons]\nTheme=breeze\n')
        if scenario=='101':
            # KDE 的 KIO 需要独立会话总线，避免借用现有桌面的选择器进程。
            bus=sp.Popen(['dbus-daemon','--session','--nofork','--print-address=1'],stdout=sp.PIPE,stderr=sp.DEVNULL,start_new_session=True)
            os.environ['DBUS_SESSION_BUS_ADDRESS']=bus.stdout.readline().decode().strip()
            if not os.environ['DBUS_SESSION_BUS_ADDRESS']:raise RuntimeError('隔离总线启动失败')
        d = desktop['private_display'](name, server)
        screen = d.screen().root
        trace=root/'events'
        if scenario=='131':
            # Keep GPUI's own probe output out of the process disk-write counter.
            probe_fd=os.memfd_create('taba-foreground-probe')
            trace=Path(f'/proc/self/fd/{probe_fd}')
        def wait_frame(*conditions,after=0):
            deadline=time.monotonic()+8
            while time.monotonic()<deadline and app.poll() is None:
                frames=[line for line in trace.read_bytes()[after:].decode(errors='replace').splitlines() if line.startswith('TABA_UI frame ')]
                if frames and all(c in frames[-1] for c in conditions):return
                time.sleep(.04)
            raise RuntimeError('窗口状态未就绪',conditions)
        cold_probe = scenario == 'recovery-multiple' and os.getenv('TABA_TEST_DELAY_RAR') == '1'
        def launch(cwd,tag=''):
            global app,window,geom
            with trace.open('ab') as sink:
                boundary=sink.tell()
                prefix = []
                if cold_probe:
                    prefix = ['strace','-qq','-f','--seccomp-bpf','--kill-on-exit','-T',
                              '-P',shutil.which('rar'),'-e','trace=statx','-e','inject=statx:delay_enter=1900ms:when=1',
                              '-o',root/'delay']
                app=sp.Popen([*prefix,exe,'--gui','--',cwd],cwd=cwd,stdin=tty_slave,stdout=sp.DEVNULL,stderr=sink,env=dict(os.environ,TABA_UI_PROBE='1'))
            for _ in range(150):
                assert app.poll() is None and server.poll() is None
                wins=[i for i in screen.query_tree().children if i.get_attributes().map_state==X.IsViewable and i.get_geometry().width>=780 and i.get_geometry().height>=500]
                if wins:break
                time.sleep(.08)
            assert wins,'未出现 Taba 窗口'
            window,=wins
            # 隔离 X 服务器没有窗口管理器，仅激活应用顶层窗口。
            before=d.get_input_focus().focus
            window.set_input_focus(X.RevertToParent,X.CurrentTime);d.sync()
            (out/(tag+'activation.json')).write_text(json.dumps(dict(active_before=before==window,active_after=d.get_input_focus().focus==window)))
            wait_frame('active=true','loading=false','depth=0',after=boundary)
            geom=window.get_geometry()
        if scenario=='161':
            import pty,termios
            tty_master,tty_slave=pty.openpty()
            initial_tty=termios.tcgetattr(tty_slave)
        launch(work)
        keys=clicks=text=0;start=time.monotonic()
        def failure_counts(exc_type,value,traceback):
            import hashlib
            details=dict(elf=hashlib.sha256(exe.read_bytes()).hexdigest(),keys=keys,mouse=clicks,text=text)
            (out/'incomplete.json').write_text(json.dumps(details)+'\n')
            sys.__excepthook__(exc_type,value,traceback)
        sys.excepthook=failure_counts
        def wait_result_window():
            # GPUI 渲染事件早于 X11 窗口更新。等待创建表单的蓝色标题栏消失。
            deadline=time.monotonic()+8
            while time.monotonic()<deadline and app.poll() is None:
                pixel=window.get_image(200,120,1,1,X.ZPixmap,0xffffffff).data
                if pixel[:3]!=form_pixel[:3]:return
                time.sleep(.04)
            raise RuntimeError('创建表单仍在屏幕上')
        marks={}
        def capture(label):
            time.sleep(.32)
            sp.run(['magick','import','-silent','-window',str(window.id),'-strip',out/f'{mode}-{label}.png'],check=True,timeout=8)
            if scenario=='201':
                frames=[l for l in trace.read_text(errors='replace').splitlines() if l.startswith('TABA_UI frame ')]
                marks[label]=int(frames[-1].split(' marked=')[1].split()[0])
        def require_text(stage,geometry,expected,options=(),language='chi_sim',psm='7'):
            pixels=sp.check_output(['magick',out/f'{mode}-{stage}.png','-crop',geometry,'+repage',*options,'png:-'],timeout=8)
            text=sp.check_output(['tesseract','stdin','stdout','-l',language,'--psm',psm],input=pixels,timeout=10).decode()
            if any(token not in ''.join(text.split()) for token in expected):raise RuntimeError('截图文字不符',stage)
        def key(*names):
            global keys
            for k in names:
                if d.get_input_focus().focus!=window:raise RuntimeError('测试窗口失活')
                code=d.keysym_to_keycode(XK.string_to_keysym(k));assert code
                xtest.fake_input(d,X.KeyPress,code);xtest.fake_input(d,X.KeyRelease,code);d.sync();time.sleep(.18);keys+=1
        def click(x,y,count=1):
            global clicks
            xtest.fake_input(d,X.MotionNotify,x=geom.x+x,y=geom.y+y);d.sync()
            for _ in range(count):
                xtest.fake_input(d,X.ButtonPress,1);xtest.fake_input(d,X.ButtonRelease,1);d.sync();clicks+=1;time.sleep(.06)
            time.sleep(.3)
        def current_layout():
            return [line for line in trace.read_text(errors='replace').splitlines() if line.startswith('TABA_UI layout ')][-1]
        def control_box(identifier, group='buttons'):
            return desktop['probe_box'](trace, app, identifier, group)
        def click_control(identifier, group='buttons'):
            x, y, width, height = control_box(identifier, group)
            click(x+width//2, y+height//2)
        def input_box(name):
            control_box('Field('+name+')', 'targets')
            boxes = [v.split('@')[1] for v in current_layout().split('targets=')[1].split('|')
                     if v.startswith('Field('+name+')@')]
            return tuple(map(int,boxes[-1].split(',')))
        def field_click(name, clear=False):
            x,y,w,h=input_box(name)
            click(x+w+24 if clear else x+w//2,y+h//2)
        def pick(name,index,stage=None):
            x,y,w,h=input_box(name)
            click(x+w-12,y+h//2)
            if stage:capture(stage)
            click(x+30,y+h+(h+2)*index+h//2)
        def accept():
            if mouse:click_control('Ok')
            else:focus_field('-');key('Return')
        def focus_field(name):
            for _ in range(48):
                frame = [line for line in trace.read_text(errors='replace').splitlines()
                         if line.startswith('TABA_UI frame ')][-1]
                if f'field={name} ' in frame:
                    return
                key('Tab')
            raise RuntimeError('无法切换到目标字段', name)
        def submit_background():
            if mouse:
                click_control('Field(background)', 'targets')
                wait_frame('field=background')
                click_control('Ok')
            else:
                focus_field('background')
                key('space', 'Tab')
                focus_field('-')
                key('Return')
        def task_action(button, shortcut):
            if mouse:
                click_control('ViewOptions')
                wait_frame('depth=2')
                click_control(button)
            else:
                key(shortcut)
        def task_details(row, stage):
            click_control(f'Item({row})', 'targets')
            wait_frame('depth=2')
            capture(stage)
            click_control('Ok')
            wait_frame('depth=1')
        def tasks_open():
            if mouse:
                click_control('Command(Tasks)', 'targets')
            else:
                key('F8')
            wait_frame('depth=1')
            control_box('ViewOptions')
        def tasks_exit():
            if mouse:
                click_control('Ok')
            else:
                key('Escape')
            wait_frame('depth=0')
        mouse=mode=='mouse'
        mixed=mode=='mixed' and scenario in ('driver','appearance')
        if not mixed and mode not in ('keyboard','mouse'):raise RuntimeError('无效输入路线')
        def settings(label):
            if mouse:click(200,15);click(220,40)
            else:key('F9','Right','Right','Right','Return')
            if not scenario:
                wait_frame('field=format')
                for _ in range(2):
                    if mouse:click(820,100)
                    else:key('Next')
            capture(label)
        def write_path(value):
            global text
            for ch in value:
                name={'/':'slash','-':'minus','.':'period'}.get(ch,ch)
                code=d.keysym_to_keycode(XK.string_to_keysym(name));assert code
                xtest.fake_input(d,X.KeyPress,code);xtest.fake_input(d,X.KeyRelease,code);d.sync();time.sleep(.025);text+=1
        checks={}
        if scenario in ('141','142'):
            if scenario=='141':
                if mouse:click(19,194);click(42,53)
                else:key('space','F2')
                wait_frame('field=name');capture('create')
                submit_background()
            else:
                if mouse:click(19,194);click(19,218);click(115,48)
                else:key('space','Down','space','F6')
                wait_frame('field=path','loading=false');capture('batch')
                submit_background()
            wait_frame('depth=1','field=-');control_box('ViewOptions');capture('submitted');job,_=observe_job()
            if live:
                for _ in range(100):
                    if observe_job()==(job,['running']):break
                    time.sleep(.03)
                assert observe_job()==(job,['running'])
                key('F11','F12');wait_frame('depth=1','language=English','dark=true')
                capture('running-en')
                prefs=json.loads(config.read_bytes())
                assert (prefs['theme'],prefs['language'])==('dark','en')
                key('F12','F12','F12','F12');wait_frame('depth=1','language=Chinese','dark=true')
                key('F11','F11');wait_frame('dark=false')
                assert observe_job()==(job,['running'])
            if scenario=='141':
                task_action('Pause', 'space')
                verify_pause(job);capture('paused')
            tasks_exit()
            if mouse:click(25,15);click(75,240)
            else:key('F9',*['Down']*8,'Return')
            assert app.wait(timeout=5)==0
            other=root/'client';other.mkdir();launch(other,'client-')
            tasks_open();capture('reconnected')
            if scenario=='141':
                verify_pause(job)
                # 状态在可变宽度的任务编号之前，重连后同时核对子项状态。
                # 即使截图断言失败，也通过原界面释放自己暂停的任务，避免孤立 worker。
                try:
                    for row, offset in [(0, 13), (1, 40)]:
                        x, y, _, height = control_box(f'Item({row})', 'targets')
                        options = ['-resize','300%']
                        if not row:options.append('-negate')
                        options.extend(['-colorspace','gray','-contrast-stretch','1%x1%'])
                        require_text('reconnected', f'54x{height}+{x+offset}+{y}', ['已暂停'], options)
                finally:
                    task_action('Resume', 'space')
                capture('resumed')
            verify_background(job)
            if mouse:click_control('Refresh')
            else:key('Escape','F8')
            capture('completed')
            tasks_exit()
            checks=['create_reconnected','resume_after_exit'] if scenario=='141' else ['batch_reconnected']
            if live:
                assert observe_job()==(job,['completed'])
                checks=dict(job=job,switched_while_running=True,reconnected=True,completed_bytes=blocks*len(block))
        elif scenario=='111':
            if mouse:click(110,218,2)
            else:key('Down','Return')
            wait_frame('loading=false','depth=0');capture('opened')
            for stage in ('cancel','replace','rename','overwrite'):
                if mouse:click(115,48)
                else:key('F6')
                wait_frame('field=path');capture(stage+'-request')
                if mouse:click_control('Ok')
                else:key('Return')
                wait_frame('depth=2');capture(stage+'-conflict')
                if stage=='replace':replace_conflict()
                if stage in ('rename','overwrite'):
                    if mouse:field_click('all')
                    else:
                        shift=d.keysym_to_keycode(XK.string_to_keysym('Shift_L'))
                        xtest.fake_input(d,X.KeyPress,shift);key('Tab');xtest.fake_input(d,X.KeyRelease,shift);d.sync();keys+=1;key('space','Tab')
                    capture(stage+'-all')
                boundary=trace.stat().st_size
                if mouse:click_control({'cancel':'Close','rename':'Rename'}.get(stage,'Overwrite'))
                else:key(*['Tab']*{'cancel':0,'rename':2}.get(stage,3),'Return')
                wait_frame('depth=1','busy=false','field=-',after=boundary);capture(stage+'-result')
                top=int(current_layout().split(' modal=')[1].split(',')[1])
                require_text(stage+'-result',f'180x30+158+{top}',['解压到',{'cancel':'已取消','replace':'失败'}.get(stage,'完成')],['-resize','300%','-colorspace','gray','-negate','-contrast-stretch','1%x1%'])
                copies=verify_conflict(stage)
                if stage=='rename':saved=copies
                if stage=='overwrite' and copies!=saved:raise RuntimeError('已有副本被修改')
                if mouse:click_control('Ok')
                else:key('Escape')
                wait_frame('depth=0','loading=false')
            checks=['cancel_preserved','replacement_rejected','rename_pair','overwrite_pair']
        elif scenario=='301':
            checks=routes30['desktop'](work,out,mode,trace,click,click_control,key,write_path,wait_frame,capture)
        elif scenario in ('recovery-multiple','salvage'):
            if mouse:click(19,195)
            else:key('space')
            if cold_probe:
                # Open while probing. A pending snapshot must stay inert even
                # if the actual engine completes before the click.
                boundary=trace.stat().st_size
                if mouse:click(145,15)
                else:key('F9','Right','Right')
                wait_frame('menu=Some(Main(2))','repair_ready=false',after=boundary)
                wait_frame('menu=Some(Main(2))','repair_ready=true',after=boundary)
                if mouse:click_control('Repair','entries')
                else:key('Return')
                wait_frame('depth=0','menu=None','marked=1',after=boundary)
                assert b'TABA_UI command Repair' not in trace.read_bytes()[boundary:]
                assert b'(DELAYED)' in (root/'delay').read_bytes()
            if multi:
                # Wait on the real capability, not an elapsed startup delay.
                # Disabled entries in an older menu snapshot never activate.
                wait_frame('marked=1','repair_ready=true','depth=0','menu=None')
            for cancel in (True,False):
                if mouse:
                    click(145,15);click_control('Repair' if multi else 'Salvage','entries')
                elif multi:key('F9','Right','Right','Return')
                else:
                    alt=d.keysym_to_keycode(XK.string_to_keysym('Alt_L'))
                    xtest.fake_input(d,X.KeyPress,alt);key('s');xtest.fake_input(d,X.KeyRelease,alt);d.sync();keys+=1
                wait_frame('field=output');capture('scope-'+str(cancel))
                boundary=trace.stat().st_size
                if mouse:click_control('Close' if cancel else 'Ok')
                else:key('Escape' if cancel else 'Return')
                if cancel:
                    wait_frame('depth=0',after=boundary);verify(True)
            deadline=time.monotonic()+25
            while not output.exists() and time.monotonic()<deadline:time.sleep(.1)
            wait_frame('depth=1','busy=false','field=-',after=boundary)
            capture('checked');checks=verify(False)
            if mouse:click_control('Ok')
            else:key('Escape')
        elif scenario=='recovery':
            if mouse:click(19,218)
            else:key('Down','space')
            for cancel in (True,False):
                if mouse:click(145,15);click(183,41)
                else:key('F9','Right','Right','Return')
                wait_frame('field=output');capture('suggestion-'+str(cancel))
                if mouse:click_control('Close' if cancel else 'Ok')
                else:key('Escape' if cancel else 'Return')
                if cancel:
                    wait_frame('depth=0')
                    verify_recovery(True)
            deadline=time.monotonic()+20
            while not (work/'Archive.part2.rar').exists() and time.monotonic()<deadline:time.sleep(.1)
            wait_frame('depth=1','busy=false','field=-')
            capture('recovered')
            checks=verify_recovery(False)
            if mouse:click_control('Ok')
            else:key('Escape')
        elif scenario=='202':
            if mouse:click(19,194);click(145,15);click(899,589)
            else:key('space','F9','Right','Right','Escape')
            wait_frame('marked=1','repair_ready=true','depth=0','menu=None')
            if mouse:click(145,15);click_control('Repair','entries')
            else:key('F9','Right','Right','Return')
            capture('repair')
            if mouse:click(703,403)
            else:key('Return')
            deadline=time.monotonic()+20
            while not (work/'broken.repaired.rar').exists() and time.monotonic()<deadline:time.sleep(.1)
            time.sleep(.3);capture('result')
            checks=verify_repaired()
            if mouse:click(792,411)
            else:key('Return')
        elif scenario=='201':
            cfg=root/'cfg/taba/settings.json'
            def menu(group,index):
                position=index+int(group==2)
                if mouse:
                    x=145 if group==2 else 200
                    click(x,15);capture(f'menu-{group}-{index}');click(x+38,41+26*position)
                else:key('F9',*['Right']*group,*['Down']*position,'Return')
            capture('start')
            if mouse:click(19,194);capture('one');click(882,14)
            else:key('space');capture('one');key('Menu')
            capture('context')
            if mouse:click(156,458)
            else:key('Up','Right')
            capture('selection-submenu')
            if mouse:click(156,198)
            else:key('Down','Return')
            capture('toggled')
            if mouse:click(120,194)
            else:key('Home','Down')
            menu(2,5)
            if mouse:click(120,242)
            else:key('Down','Down')
            menu(2,6);capture('range')
            menu(2,4);capture('inverted')
            menu(2,2);capture('all')
            menu(2,3);capture('clear')
            menu(3,1);wait_frame('depth=1');capture('layout')
            if mouse:click(805,271);click(370,271)
            else:key('Tab','Tab','Tab')
            wait_frame('field=width');write_path('23');capture('width')
            if mouse:click(704,522)
            else:key('Return')
            wait_frame('depth=0');capture('resized')
            assert json.loads(cfg.read_bytes())['widths'][0]==23
            menu(3,2);capture('reset')
            assert json.loads(cfg.read_bytes())['widths'][0]==36
            for stage,count in [('one',1),('toggled',0),('range',3),('inverted',1),('all',4),('clear',0)]:
                assert marks[stage]==count,(stage,marks[stage])
                if count:
                    require_text(stage,'95x22+4+636',[f'已选{count}项'],['-resize','300%'])
                else:
                    require_text(stage,'190x22+4+636',['0文件夹','4文件','4B'],['-resize','300%'])
            (out/'selection.json').write_text(json.dumps(marks,indent=2)+'\n')
            commands=[line.split()[-1] for line in trace.read_text(errors='replace').splitlines() if line.startswith('TABA_UI command ')]
            if commands[-9:]!=['Actions','Select','Anchor','Range','Invert','All','Clear','Layout','Reset']:raise RuntimeError('选区操作顺序不符')
            checks=['marked_one','context_toggle','column_width','layout_reset','selection_counts']
        elif scenario=='161':
            cfg=root/'cfg/taba/settings.json'
            def presets():return json.loads(cfg.read_bytes()).get('presets',[]) if cfg.exists() else []
            if presets():raise RuntimeError('初始预设非空')
            if mouse:click(19,194);click(42,53)
            else:key('space','F2')
            wait_frame('field=name');capture('empty')
            if mouse:click_control('SavePreset')
            else:
                shift=d.keysym_to_keycode(XK.string_to_keysym('Shift_L'))
                xtest.fake_input(d,X.KeyPress,shift);key('Tab');xtest.fake_input(d,X.KeyRelease,shift);d.sync();keys+=1;key('Return')
            wait_frame('depth=2','field=name');capture('name')
            if mouse:click(360,310)
            write_path('sample')
            if mouse:click(704,404)
            else:key('Return')
            wait_frame('depth=1');capture('saved')
            if [v['name'] for v in presets()]!=['sample'] or b'pick.txt' in cfg.read_bytes():raise RuntimeError('保存预设不符')
            if mouse:click_control('Close');click(25,15);click(75,240)
            else:key('Escape','F9',*['Down']*8,'Return')
            assert app.wait(timeout=5)==0
            launch(work,'restart-');capture('restart');settings('settings')
            if mouse:pick('preset',1)
            else:key('Tab','Tab','Tab','Right')
            capture('selected')
            if mouse:field_click('delete_preset')
            else:key('Tab','Tab','space')
            capture('remove')
            accept()
            wait_frame('depth=0');capture('deleted')
            if presets() or (work/'pick.zip').exists():raise RuntimeError('删除预设或取消建包失败')
            if mouse:click(257,15);click(275,40)
            else:key('F1')
            wait_frame('depth=1');capture('help')
            if mouse:click(793,618)
            else:key('Escape')
            wait_frame('depth=0','focus=List');capture('restored')
            require_text('help','90x22+255+63',['Linuxx64'],['-resize','300%'],'eng')
            if 'TABA_UI command Help' not in trace.read_text(errors='replace'):raise RuntimeError('未打开帮助')
            checks=['preset_saved','preset_deleted','restarted','focus_restored','help']
        elif scenario=='101':
            import zipfile
            capture('start');(work/'refresh.txt').write_bytes(b'new')
            if mouse:click(897,116)
            else:key('F5')
            wait_frame('loading=false');capture('refresh')
            if mouse:click(19,194);click(42,53)
            else:key('space','F2')
            wait_frame('field=name');capture('draft')
            main=window
            def activate(target):
                global window,geom
                window=target;geom=window.get_geometry()
                window.set_input_focus(X.RevertToParent,X.CurrentTime);d.sync()
            def native(parent):
                for _ in range(100):
                    dialogs=[w for w in screen.query_tree().children if w not in (main,parent) and w.get_attributes().map_state==X.IsViewable and w.get_geometry().width>180 and w.get_geometry().height>70]
                    if len(dialogs)==1:
                        activate(dialogs[0]);return dialogs[0]
                    time.sleep(.05)
                raise RuntimeError('未发现隔离显示中的选择器')
            for cancel in (True,False):
                if mouse:field_click('browse')
                else:key('Tab','Tab','Return') if cancel else key('Return')
                picker=native(main);capture('picker-'+str(cancel))
                if cancel:
                    if mouse:click(817,517)
                    else:key('Escape')
                    time.sleep(.25);activate(main);capture('cancelled')
            if mouse:
                xtest.fake_input(d,X.MotionNotify,x=geom.x+300,y=geom.y+160)
                xtest.fake_input(d,X.ButtonPress,3);xtest.fake_input(d,X.ButtonRelease,3);d.sync();clicks+=1
                time.sleep(.35)
                xtest.fake_input(d,X.MotionNotify,x=geom.x+462,y=geom.y+178);d.sync();time.sleep(.6)
                # KIO adjusts the first popup's width to the installed actions.
                menus=[w.get_geometry() for w in screen.query_tree().children
                       if w not in (main,picker) and w.get_attributes().map_state==X.IsViewable
                       and w.get_geometry().width>100 and w.get_geometry().height>60]
                if len(menus)<2:raise RuntimeError('未展开新建子菜单')
                folder=max(menus,key=lambda g:g.x)
                click(folder.x-geom.x+54,folder.y-geom.y+18)
            else:
                shift=d.keysym_to_keycode(XK.string_to_keysym('Shift_L'))
                xtest.fake_input(d,X.KeyPress,shift);key('Tab','Tab');xtest.fake_input(d,X.KeyRelease,shift);d.sync();keys+=1
                key('Menu','Down','Right')
                key('Return')
            native(picker);capture('mkdir')
            if mouse:click(561,67);click(151,65)
            write_path('chosen')
            # KIO 检查目录名时，确定按钮暂时不可用。
            for _ in range(80):
                rgb=window.get_image(416,143,1,1,X.ZPixmap,0xffffffff).data
                if rgb[0]-rgb[2]>12:break
                time.sleep(.06)
            capture('ready')
            if mouse:click(444,150)
            else:key('Return')
            for _ in range(100):
                if (work/'chosen').is_dir():break
                time.sleep(.06)
            else:
                sp.run(['magick','import','-silent','-window','root','-strip',out/'fault.png'],check=True,timeout=8)
                raise RuntimeError('新目录未创建')
            activate(picker);capture('chosen')
            if mouse:click(728,517)
            else:
                alt=d.keysym_to_keycode(XK.string_to_keysym('Alt_L'))
                xtest.fake_input(d,X.KeyPress,alt);key('o');xtest.fake_input(d,X.KeyRelease,alt);d.sync();keys+=1
            for _ in range(60):
                if picker not in screen.query_tree().children:break
                time.sleep(.05)
            else:
                capture('still-open');raise RuntimeError('目录选择尚未完成')
            activate(main);wait_frame('active=true');capture('destination')
            boundary=trace.stat().st_size
            if mouse:click_control('Ok')
            else:key('Return')
            wait_frame('busy=false','field=-',after=boundary);capture('published')
            with zipfile.ZipFile(work/'chosen/pick.zip') as z:assert z.namelist()==['pick.txt'] and z.read('pick.txt')==b'picker'
            if mouse:click_control('Ok')
            else:key('Escape')
            wait_frame('depth=0','loading=false');capture('output')
            if (work/'pick.zip').exists() or (work/'pick.txt').read_bytes()!=b'picker':raise RuntimeError('原件或输出位置不符')
            if mouse:click(85,115);click(817,115)
            else:
                key('BackSpace')
                xtest.fake_input(d,X.KeyPress,alt);key('Down');xtest.fake_input(d,X.KeyRelease,alt);d.sync();keys+=1
            wait_frame('depth=1');capture('history')
            if mouse:click(302,310)
            else:key('Return')
            wait_frame('depth=0','focus=Address');boundary=trace.stat().st_size
            if mouse:click(861,115)
            else:key('Return')
            wait_frame('depth=0','loading=false','focus=List',after=boundary);capture('revisited')
            for stage in ('output','revisited'):
                require_text(stage,'105x22+64+183',['pick.zip'],['-resize','300%'],'eng')
            require_text('refresh','115x22+64+207',['refresh.txt'],['-resize','300%'],'eng')
            for stage in ('draft','cancelled'):
                require_text(stage,'138x22+282+195',['pick.zip'],['-resize','300%'],'eng')
            checks=['refresh','picker_cancel','created_directory','picker_history']
        elif scenario=='151':
            if mouse:click(19,218);click(115,48)
            else:key('Down','space','F6')
            wait_frame('depth=1','field=path');capture('extract')
            submit_background()
            first=observe('conflict',1);capture('pending')
            tasks_exit()
            wait_frame('depth=0')
            if mouse:click(25,15);click(75,240)
            else:key('F9',*['Down']*8,'Return')
            assert app.wait(timeout=5)==0
            other=root/'second';other.mkdir();launch(other,'second-')
            tasks_open();capture('reconnected')
            assert observe('conflict',1)['job_id']==first['job_id']
            if mouse:task_details(1, 'child')
            else:key('Down')
            wait_frame('depth=1')
            task_action('Cancel', 'c')
            assert observe('cancelled',1)['job_id']==first['job_id'];capture('cancelled')
            task_action('Retry', 't')
            retry=observe('conflict',2);assert retry['parent']==first['job_id']
            if mouse:click_control('Refresh')
            else:key('Escape','F8')
            wait_frame('depth=1');control_box('Item(3)', 'targets');capture('retried')
            if mouse:task_details(1, 'retry-child')
            else:key('Home','Down')
            wait_frame('depth=1')
            task_action('Resolve', 'v')
            wait_frame('depth=2');capture('resolve')
            if mouse:click_control('Rename')
            else:wait_frame('field=all');key('Tab','Tab','Tab','Return')
            completed=observe('completed',2);assert completed['job_id']==retry['job_id'];identity=verify_delivery();capture('delivered')
            if mouse:click_control('Item(0)', 'targets')
            else:key('Home','Return')
            wait_frame('depth=2');capture('parent')
            if mouse:click_control('ClearRecord')
            else:key('Tab','Tab','Return')
            wait_frame('depth=3');capture('clear')
            if mouse:click_control('Confirm')
            else:key('Tab','Return')
            wait_frame('depth=1');capture('cleared')
            assert not (jobs/(retry['job_id']+'.json')).exists() and observe('cancelled',1)['job_id']==first['job_id'] and verify_delivery()==identity
            checks=['conflict_reconnect','child_cancel','child_retry','clear_preserved']
            tasks_exit()
        elif scenario=='54':
            if mouse:click(19,194);click(42,53)
            else:key('space','F2')
            wait_frame('depth=1','field=name');capture('existing')
            boundary=trace.stat().st_size
            if mouse:click_control('Ok')
            else:key('Return')
            wait_frame('depth=1','busy=false',after=boundary);capture('rejected')
            require_text('rejected','550x25+168+542',['已存在'],['-resize','220%','-colorspace','gray','-contrast-stretch','1%x1%'],'chi_sim+eng','6')
            if (work/'data.zip').read_bytes()!=old:raise RuntimeError('原件被覆盖')
            if mouse:field_click('name',clear=True);field_click('name')
            else:
                ctrl=d.keysym_to_keycode(XK.string_to_keysym('Control_L'))
                xtest.fake_input(d,X.KeyPress,ctrl);key('a');xtest.fake_input(d,X.KeyRelease,ctrl);d.sync()
            wait_frame('field=name');write_path('copy.zip');capture('rename');boundary=trace.stat().st_size
            if mouse:click_control('Ok')
            else:key('Return')
            wait_frame('depth=1','busy=false','field=-',after=boundary);capture('renamed')
            if (work/'data.zip').read_bytes()!=old:raise RuntimeError('更名后原件改变')
            with zipfile.ZipFile(work/'copy.zip') as z:
                if z.namelist()!=['data.txt'] or z.read('data.txt')!=b'new':raise RuntimeError('副本内容错误')
            if mouse:click(793,422)
            else:key('Escape')
            checks=['duplicate_rejected','rename_after_conflict']
        elif scenario=='53':
            if mouse:click(19,194);click(42,53);pick('format',1);field_click('advanced')
            else:key('space','F2','Tab','Tab','Tab','Right');focus_field('advanced');key('Return')
            wait_frame('depth=2','field=dict');capture('advanced')
            if mouse:
                pick('dict',2,'dict-list')
                pick('split',1,'split-list')
                field_click('pass');wait_frame('field=pass');write_path(secret)
                field_click('again');wait_frame('field=again');write_path(secret)
                field_click('headers')
            else:
                key('Right','Right','Tab','Right','Tab','Tab','Tab');wait_frame('field=pass');write_path(secret)
                key('Tab');wait_frame('field=again');write_path(secret)
                key('Tab','Tab','space','Tab','Tab')
            accept()
            wait_frame('depth=1');capture('configured');boundary=trace.stat().st_size
            form_pixel=window.get_image(200,120,1,1,X.ZPixmap,0xffffffff).data
            accept()
            wait_frame('depth=1','busy=false','field=-',after=boundary);wait_result_window();capture('created')
            parts=sorted(work.glob('data.7z.*'))
            if len(parts)!=2 or parts[0].stat().st_size!=10*1024*1024:raise RuntimeError('分卷大小不符')
            dest=root/'readback';dest.mkdir()
            wrong=sp.run(['7z','l','--',parts[0]],cwd=dest,input=b'wrong\n',capture_output=True,timeout=12)
            if not wrong.returncode or b'data.bin' in wrong.stdout:raise RuntimeError('加密头未受保护')
            verified=sp.run(['7z','x','--',parts[0]],cwd=dest,input=(secret+'\n').encode(),capture_output=True,timeout=12)
            if verified.returncode or (dest/'data.bin').read_bytes()!=payload:raise RuntimeError('独立读回失败')
            if mouse:click(793,422)
            else:key('Escape')
            wait_frame('depth=0','loading=false');capture('volumes')
            if mouse:click(110,194,2)
            else:key('Home','Down','Return')
            wait_frame('depth=1','field=pass');capture('locked')
            for attempt,value in enumerate(('wrong',secret)):
                if mouse:click(346,310);wait_frame('field=pass')
                write_path(value);boundary=trace.stat().st_size
                if mouse:click(700,408)
                else:key('Return')
                if attempt==0:
                    wait_frame('depth=1','field=pass',after=boundary);capture('retry')
                else:
                    wait_frame('depth=0','loading=false',after=boundary);capture('unlocked')
            if secret.encode() in trace.read_bytes():raise RuntimeError('口令出现在诊断中')
            require_text('created','655x92+167+254',['LZMA2:20','1.0MiB'],['-resize','220%','-colorspace','gray','-contrast-stretch','1%x1%'],'chi_sim+eng','6')
            require_text('retry','180x29+159+217',['重试密码'],['-resize','300%','-colorspace','gray','-negate','-contrast-stretch','1%x1%'])
            (out/'volumes.json').write_text(json.dumps(dict(lengths=[v.stat().st_size for v in parts],sha256=hashlib.sha256((dest/'data.bin').read_bytes()).hexdigest())))
            checks=['encrypted_split_volumes','header_encrypted_and_content','wrong_password_retry','dictionary_verified']
        elif scenario=='12':
            checks=[]
            def command12(action):
                boundary=trace.stat().st_size
                if mouse:click(*{'delete':(345,50),'cancel':(680,400),'confirm':(780,400)}[action])
                elif action=='confirm':key('Tab','Return')
                else:key('Escape' if action=='cancel' else 'Delete')
                return boundary
            for kind,archive,before in copies:
                if kind!='zip':
                    if mouse:click(25,15);click(75,240)
                    else:key('F9',*['Down']*8,'Return')
                    assert app.wait(timeout=5)==0
                    launch(archive.parent,kind+'-')
                boundary=trace.stat().st_size
                if mouse:click(110,194,2)
                else:key('Return')
                wait_frame('loading=false','depth=0',after=boundary)
                if mouse:click(19,194)
                else:key('space')
                capture(kind+'-marked')
                if kind=='rar':
                    boundary=command12('delete');capture('rar-protected')
                    wait_frame('depth=0','busy=false')
                    assert archive.read_bytes()==before and b'TABA_UI command Delete' not in trace.read_bytes()[boundary:]
                    checks.append('rar_delete_disabled');continue
                for stage in (1,2,3):
                    wait_frame('depth=1',after=command12('delete'));capture(kind+'-first'+str(stage))
                    if stage>1:
                        wait_frame('depth=2',after=command12('confirm'));capture(kind+'-second'+str(stage))
                    if stage<3:
                        if stage==2:wait_frame('depth=1',after=command12('cancel'))
                        wait_frame('depth=0',after=command12('cancel'));capture(kind+'-cancel'+str(stage))
                        assert archive.read_bytes()==before
                wait_frame('depth=1','busy=false',after=command12('confirm'));capture(kind+'-deleted')
                dest=root/('verify-'+kind);dest.mkdir()
                sp.run(['7z','x','-t'+kind,'--',archive],cwd=dest,check=True,capture_output=True,timeout=15)
                assert {str(f.relative_to(dest)):f.read_bytes() for f in dest.rglob('*') if f.is_file()}=={'keep.txt':b'keep'}
                if mouse:click_control('Ok')
                else:key('Escape')
                wait_frame('depth=0','loading=false');capture(kind+'-kept')
                checks.append(kind+'_delete_both')
        elif scenario in ('3','11','13'):
            import hashlib
            original=hashlib.sha256((work/'sample.zip').read_bytes()).hexdigest()
            capture('main')
            if scenario=='13':
                if mouse:click(195,50)
                else:key('F7')
                wait_frame('depth=1');capture('test');boundary=trace.stat().st_size
                if mouse:click(701,403)
                else:key('Return')
                wait_frame('depth=1','busy=false',after=boundary);capture('result')
                if mouse:click_control('Ok')
                else:key('Escape')
                checks=['foreground_test']
            else:
                boundary=trace.stat().st_size;opened=time.monotonic()
                if mouse:click(110,218 if scenario=='11' else 194,2)
                else:key(*(['Down'] if scenario=='11' else []),'Return')
                wait_frame('loading=false','depth=0',after=boundary)
                delay=time.monotonic()-opened
                capture('open')
                if scenario=='3':
                    boundary=trace.stat().st_size
                    if mouse:click(88,145)
                    else:key('Tab','Tab','Tab','Tab','Return')
                    wait_frame('loading=false','depth=0','focus=List',after=boundary);capture('sorted')
                    if mouse:
                        xtest.fake_input(d,X.MotionNotify,x=geom.x+230,y=geom.y+290)
                        for _ in range(4):
                            xtest.fake_input(d,X.ButtonPress,5);xtest.fake_input(d,X.ButtonRelease,5);clicks+=1
                        d.sync()
                    else:key('Next','Next')
                    capture('scrolled')
                    def search(stage):
                        wait_frame('depth=1','field=query');capture(stage+'-dialog')
                        if mouse:click(360,310);wait_frame('field=query','type=edit')
                        write_path('needle');capture(stage+'-text')
                        boundary=trace.stat().st_size
                        if mouse:click(702,408)
                        else:key('Return')
                        wait_frame('depth=0','loading=false','focus=List',after=boundary);capture(stage)
                    if mouse:click(423,50)
                    else:key('F3')
                    search('found')
                    if mouse:click(270,50)
                    else:key('F4')
                    wait_frame('depth=1','busy=false');capture('preview')
                    layout=current_layout()
                    assert 'ViewFind@' in layout and 'ViewHash@' in layout
                    left,top,width,height=map(int,layout.split(' modal=')[1].split()[0].split(','))
                    assert width>=410 and height>=75
                    if mouse:click_control('Ok')
                    else:key('Escape')
                    wait_frame('depth=0')
                    if mouse:click(85,15);capture('commands');click(121,216)
                    else:key('F9','Right',*['Down']*7,'Return')
                    wait_frame('depth=0','loading=false');capture('located')
                    if mouse:click(145,15);capture('tools');click(182,242)
                    else:key('F9','Right','Right',*['Down']*8,'Return')
                    search('filtered')
                if mouse:click(19,194)
                else:key('space')
                if mouse:click(115,48)
                else:key('F6')
                wait_frame('depth=1','field=path');capture('extract');boundary=trace.stat().st_size
                if mouse:click_control('Ok')
                else:key('Return')
                if scenario=='11':
                    wait_frame('depth=2',after=boundary);capture('conflict');boundary=trace.stat().st_size
                    if mouse:click_control('Skip')
                    else:key('Tab','Return')
                wait_frame('busy=false','depth=1','field=-',after=boundary);capture('result')
                files=[f for f in work.rglob('*.txt')]
                if len(files)!=1 or files[0].read_bytes()!=(b'old' if scenario=='11' else b'PREVIEW TARGET 24680'):raise RuntimeError('交付内容不符')
                if scenario=='3':
                    stat=Path(f'/proc/{app.pid}/status').read_text()
                    peak=int(next(line.split()[1] for line in stat.splitlines() if line.startswith('VmHWM:')))
                    (out/'scale.json').write_text(json.dumps(dict(entries=100000,seconds=delay,peak_kib=peak)))
                    def read_crop(stage,geometry,alphabet):
                        pixels=sp.check_output(['magick',out/f'{mode}-{stage}.png','-crop',geometry,'+repage','-channel','R','-separate','-resize','400%','-contrast-stretch','1%x1%','-bordercolor','white','-border','20','png:-'],timeout=8)
                        return sp.check_output(['tesseract','stdin','stdout','--psm','7','-c','tessedit_char_whitelist='+alphabet],input=pixels,timeout=10).decode().strip()
                    observed={}
                    for stage,y in [('sorted',218),('sorted',242),('scrolled',170),('found',194),('located',194),('located',218),('filtered',194)]:
                        observed[f'{stage}-{y}']=read_crop(stage,f'210x22+64+{y-11}','abcdefghijklmnopqrstuvwxyz0123456789./')
                    # Skip the line-number gutter, then read the whole first
                    # line from the saved frame, independently of the UI probe.
                    observed['preview']=read_crop('preview',f'350x30+{left+60}+{top+45}','ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789')
                    observed['only_output']=files[0].name
                    observed['sha256']=hashlib.sha256(files[0].read_bytes()).hexdigest()
                    (out/'observed.json').write_text(json.dumps(observed,indent=2))
                    if observed['sorted-218']!='item099997.txt' or observed['sorted-242']!='item099996.txt':raise RuntimeError('未观察到降序')
                    if observed['scrolled-170']==observed['sorted-218']:raise RuntimeError('鼠标滚动未移动到后续条目')
                    if not observed['scrolled-170'].startswith('item0999'):raise RuntimeError('滚动后未看到列表')
                    if observed['found-194']!='nested/needle.txt' or observed['preview']!='PREVIEWTARGET24680':raise RuntimeError('查找或预览内容不符')
                    if observed['located-194']!='sibling.txt' or observed['located-218']!='needle.txt':raise RuntimeError('定位后的目录不符')
                    if observed['filtered-194']!='needle.txt' or files[0].name!='needle.txt':raise RuntimeError('过滤结果不符')
                    checks=['large_open','single_extract','marked_one','timing','memory','sort_and_scroll','recursive_find','preview_and_locate','current_filter','locate_single_extract']
                else:checks=['skip_preserved']
                if mouse:click_control('Ok')
                else:key('Escape')
        elif scenario in ('14','15'):
            if mouse:click(195,50)
            else:key('F7')
            wait_frame('depth=1');capture('test')
            if mouse:click(182,338);click(701,403)
            else:
                shift=d.keysym_to_keycode(XK.string_to_keysym('Shift_L'))
                xtest.fake_input(d,X.KeyPress,shift);key('Tab');xtest.fake_input(d,X.KeyRelease,shift);d.sync()
                key('space','Tab','Return')
            def job_state(expected):
                deadline=time.monotonic()+7
                while time.monotonic()<deadline:
                    files=list((root/'state/taba/jobs-v1').glob('*.json'))
                    if len(files)==1:
                        job=json.loads(files[0].read_bytes())
                        if job['children'][0]['status']==expected and job['attempt']==1:return job['job_id']
                    time.sleep(.08)
                capture('unexpected');raise RuntimeError('后台测试未达预期')
            expected='completed' if scenario=='14' else 'password'
            job=job_state(expected);capture('submitted')
            tasks_exit()
            if mouse:click(25,15);click(75,240)
            else:key('F9',*['Down']*8,'Return')
            if app.wait(timeout=5)!=0:raise RuntimeError('退出失败')
            other=root/'second';other.mkdir();launch(other,'second-')
            tasks_open();capture('reconnect')
            if job_state(expected)!=job or b'TABA_UI command Tasks' not in trace.read_bytes():raise RuntimeError('重连不符')
            checks=['same_job' if scenario=='14' else 'password_reconnect']
            if scenario=='15':
                if mouse:click_control('Item(1)', 'targets')
                else:key('Down','Return')
                wait_frame('depth=2');capture('details')
                if mouse:click_control('Ok')
                else:key('Escape')
                wait_frame('depth=1')
                task_action('Password', 'p')
                wait_frame('depth=2','field=pass');capture('password-dialog')
                if mouse:click_control('Field(pass)', 'targets');wait_frame('field=pass')
                write_path(secret)
                if mouse:click_control('Ok')
                else:key('Return')
                wait_frame('depth=1')
                if job_state('completed')!=job:raise RuntimeError('补密后任务标识变化')
                if mouse:click_control('Refresh')
                else:key('Escape','F8')
                wait_frame('depth=1');capture('completed')
                if secret.encode() in trace.read_bytes() or any(secret.encode() in f.read_bytes() for f in (root/'state').rglob('*') if f.is_file()):raise RuntimeError('口令出现在持久记录')
                checks+=['child_details','password_completed']
            tasks_exit()
        elif scenario=='8':
            original_volume=parts[1].read_bytes()
            for stage in ('missing-volume','damaged-volume','restored-volume'):
                if stage=='missing-volume':parts[1].rename(root/'withheld')
                elif stage=='damaged-volume':
                    damaged=bytearray(original_volume);damaged[65536]^=1;parts[1].write_bytes(damaged)
                else:
                    (root/'withheld').replace(parts[1])
                    if parts[1].read_bytes()!=original_volume:raise RuntimeError('补卷内容不符')
                if mouse:click(195,50)
                else:key('F7')
                wait_frame('depth=1');capture(stage+'-request');boundary=trace.stat().st_size
                if mouse:click(701,403)
                else:key('Return')
                wait_frame('depth=1','busy=false',after=boundary);capture(stage)
                expected={'missing-volume':'缺少首卷或中间卷','damaged-volume':'数据或校验码损坏','restored-volume':'完整性测试通过'}[stage]
                require_text(stage,'310x22+168+'+('271' if stage=='missing-volume' else '282'),[expected],['-resize','300%'])
                if mouse:click(793,420 if stage=='missing-volume' else 404)
                else:key('Escape')
                wait_frame('depth=0')
            if mouse:click(110,194+24*(len(parts)+1),2)
            else:key('End','Return')
            wait_frame('depth=1','field=pass');capture('locked')
            for attempt,value in enumerate(('wrong',secret)):
                if mouse:click(346,310);wait_frame('field=pass')
                write_path(value);boundary=trace.stat().st_size
                if mouse:click(700,408)
                else:key('Return')
                if not attempt:
                    wait_frame('depth=1','field=pass',after=boundary);capture('retry')
                    require_text('retry','180x29+159+217',['重试密码'],['-resize','300%','-colorspace','gray','-negate','-contrast-stretch','1%x1%'])
                else:
                    wait_frame('depth=0','loading=false',after=boundary);capture('unlocked')
                    require_text('unlocked','180x23+60+183',['sample.bin'],['-resize','300%','-contrast-stretch','1%x1%'],'eng')
            if secret.encode() in trace.read_bytes():raise RuntimeError('口令出现在诊断中')
            boundary=trace.stat().st_size
            if mouse:click(85,115)
            else:key('BackSpace')
            wait_frame('loading=false','depth=0',after=boundary);capture('main');boundary=trace.stat().st_size
            if mouse:click(110,218,2)
            else:key('Home','Down','Down','Return')
            wait_frame('loading=false','depth=0',after=boundary);capture('middle')
            if mouse:click(115,48)
            else:key('F6')
            wait_frame('depth=1','field=path');capture('extract')
            boundary=trace.stat().st_size
            if mouse:click_control('Ok')
            else:key('Return')
            wait_frame('busy=false','depth=1','field=-',after=boundary);capture('result')
            files=list(work.rglob('sample.bin'))
            if len(files)!=1 or files[0].read_bytes()!=(root/'sample.bin').read_bytes():raise RuntimeError('中间卷解压内容不符')
            checks=['middle_open','whole_extract']
            if mouse:click_control('Ok')
            else:key('Escape')
            needle,=work.rglob('needle.txt')
            if needle.read_bytes()!=b'volume selection':raise RuntimeError('整包缺少第二项')
            files[0].rename(root/'whole.bin');needle.rename(root/'whole.txt')
            wait_frame('depth=0','loading=false')
            if mouse:click(195,50)
            else:key('F7')
            wait_frame('depth=1');capture('test');boundary=trace.stat().st_size
            if mouse:click(701,403)
            else:key('Return')
            wait_frame('depth=1','busy=false',after=boundary);capture('tested')
            if mouse:click_control('Ok')
            else:key('Escape')
            wait_frame('depth=0')
            if mouse:click(423,50)
            else:key('F3')
            wait_frame('depth=1','field=query')
            if mouse:click(360,310)
            write_path('needle');capture('query');boundary=trace.stat().st_size
            if mouse:click(702,408)
            else:key('Return')
            wait_frame('depth=0','loading=false','focus=List',after=boundary);capture('found')
            if mouse:click(19,194);click(115,48)
            else:key('space','F6')
            wait_frame('depth=1','field=path');capture('selection');boundary=trace.stat().st_size
            if mouse:click_control('Ok')
            else:key('Return')
            wait_frame('busy=false','depth=1','field=-',after=boundary);capture('partial')
            if mouse:click_control('Ok')
            else:key('Escape')
            require_text('tested','121x22+168+281',['完整性测试通过'],['-resize','300%'])
            selected,=work.rglob('needle.txt')
            if selected.read_bytes()!=b'volume selection' or list(work.rglob('sample.bin')):raise RuntimeError('部分提取范围错误')
            require_text('found','180x23+60+183',['needle.txt'],['-resize','300%','-contrast-stretch','1%x1%'],'eng')
            checks.extend(['volume_test','volume_search','volume_selection','missing_volume','wrong_volume_password','volume_corruption','volume_restored'])
        elif scenario=='102':
            def command(menu,item):
                item+=int(menu==2)
                if mouse:click(24+57*menu,15);click(66+57*menu,41+26*item)
                else:key('F9',*['Right']*menu,*['Down']*item,'Return')
            command(0,0);wait_frame('field=path');capture('open-dialog')
            if mouse:click(714,300);click(365,300)
            else:
                ctrl=d.keysym_to_keycode(XK.string_to_keysym('Control_L'))
                xtest.fake_input(d,X.KeyPress,ctrl);key('a');xtest.fake_input(d,X.KeyRelease,ctrl);d.sync();keys+=1
            write_path('inside');capture('path');boundary=trace.stat().st_size
            if mouse:click(701,405)
            else:key('Return')
            wait_frame('depth=0','loading=false',after=boundary);capture('opened')
            for index,label in [(3,'back'),(4,'next')]:
                boundary=trace.stat().st_size;command(0,index);wait_frame('depth=0','loading=false','focus=List',after=boundary);capture(label)
            command(0,5);wait_frame('focus=Address');capture('address')
            if mouse:click(861,115)
            else:key('Return')
            wait_frame('focus=List','loading=false')
            if mouse:click(423,50)
            else:key('F3')
            wait_frame('field=query')
            if mouse:click(360,310)
            write_path('needle');capture('query');boundary=trace.stat().st_size
            if mouse:click(702,395)
            else:key('Return')
            wait_frame('depth=0','loading=false',after=boundary);capture('filtered')
            command(2,8);wait_frame('depth=0','loading=false');capture('unfiltered')
            command(4,1);wait_frame('depth=1');capture('about')
            if mouse:click_control('Ok')
            else:key('Escape')
            for label,y,token in [('opened',183,'needle.txt'),('back',207,'outside.txt'),('next',183,'needle.txt'),('filtered',183,'needle.txt'),('unfiltered',207,'other.txt')]:
                require_text(label,f'145x22+64+{y}',[token],['-resize','300%','-contrast-stretch','1%x1%'],'eng')
            require_text('about','180x45+166+154',['Linux'],['-resize','300%','-contrast-stretch','1%x1%'],'eng','6')
            def sample_background():
                return window.get_image(502,410,1,1,X.ZPixmap,0xffffffff).data[:3].hex()
            wait_frame('depth=0','dark=false','language=Chinese')
            before=sample_background()
            if mouse:
                click(200,15)
                click_control('CycleTheme','entries')
            else:key('F11')
            wait_frame('depth=0','dark=true','language=Chinese')
            capture('theme')
            after=sample_background()
            assert before!=after and json.loads(config.read_bytes())['theme']=='dark'
            if mouse:
                click(200,15)
                click_control('CycleLanguage','entries')
            else:key('F12')
            wait_frame('depth=0','dark=true','language=English')
            capture('language')
            opts=['-negate','-resize','400%','-contrast-stretch','1%x1%']
            require_text('language','88x26+55+1',['Commands'],opts,'eng')
            require_text('language','145x22+64+183',['needle.txt'],opts,'eng')
            prefs=json.loads(config.read_bytes())
            assert (prefs['theme'],prefs['language'])==('dark','en')
            (out/'appearance.json').write_text(json.dumps(dict(
                before=before,after=after,theme='dark',language='en',directory='inside')))
            checks=['navigation_commands','theme','language']
        elif scenario=='131':
            for stage in ('cancel','resume'):
                if mouse:click(42,53)
                else:key('F2')
                wait_frame('depth=1','field=name');capture(stage+'-create');boundary=trace.stat().st_size
                if mouse:click_control('Ok')
                else:key('Return')
                wait_frame('busy=true','depth=1',after=boundary);capture(stage+'-running')
                if mouse:click_control('Pause')
                else:key('Left','Left','space')
                capture(stage+'-paused')
                x, y, w, h = control_box('Pause')
                require_text(stage+'-paused',f'{w-7}x{h-6}+{x+4}+{y+3}',['继续'],['-resize','300%','-negate','-colorspace','gray','-contrast-stretch','1%x1%'])
                front.observe(app.pid,stage);boundary=trace.stat().st_size
                if mouse:click_control('Cancel' if stage=='cancel' else 'Pause')
                elif stage=='cancel':key('Right','Right','Right','space')
                else:key('space')
                wait_frame('busy=false','depth=1',after=boundary);capture(stage+'-result')
                if stage=='cancel':front.cancelled()
                else:front.created()
                if mouse:click_control('Ok')
                else:key('Escape')
                wait_frame('depth=0','loading=false');capture(stage+'-return')
            if mouse:click(195,50)
            else:key('F7')
            wait_frame('depth=1');capture('test');boundary=trace.stat().st_size
            if mouse:click_control('Ok')
            else:key('Return')
            wait_frame('depth=1','busy=false',after=boundary);capture('tested')
            require_text('tested','121x22+168+281',['完整性测试通过'],['-resize','300%'])
            if mouse:click_control('Ok');click_control('Command(Extract)', 'targets')
            else:key('Escape','F6')
            wait_frame('depth=1','field=path');capture('extract');boundary=trace.stat().st_size
            if mouse:click_control('Ok')
            else:key('Return')
            wait_frame('depth=1','busy=false',after=boundary);capture('extracted');checks=front.delivered()
            if mouse:click_control('Ok')
            else:key('Escape')
        elif scenario=='10':
            capture('mixed')
            if mouse:click(19,147);click(115,48)
            else:
                ctrl=d.keysym_to_keycode(XK.string_to_keysym('Control_L'))
                xtest.fake_input(d,X.KeyPress,ctrl);key('a');xtest.fake_input(d,X.KeyRelease,ctrl);d.sync();key('F6')
            wait_frame('layout=Some(0)','loading=false');capture('preview')
            if mouse:click(685,614)
            else:key(*['Tab']*7,'Return')
            wait_frame('depth=2');capture('exclude')
            if mouse:click(181,360);click(702,457)
            else:key('Tab','space','Tab','Return')
            wait_frame('depth=1','loading=false');capture('excluded')
            if mouse:click(181,519);click(581,614)
            else:key(*['Tab']*6,'space','Tab','Tab','Return')
            first,states=mixed_state(1);capture('queue')
            if states!=['failed','password','completed','password','failed']:raise RuntimeError('混合状态不符',states)
            def good_identity():
                import hashlib
                f=work/'good/note.txt';st=f.stat()
                if f.read_bytes()!=b'good':raise RuntimeError('成功项内容不符')
                return st.st_dev,st.st_ino,st.st_mtime_ns,hashlib.sha256(f.read_bytes()).hexdigest()
            import hashlib
            before=good_identity();transitions=[states]
            def verify_mixed(expected):
                for _ in range(100):
                    current,statuses=mixed_state(1)
                    if current['job_id']==first['job_id'] and statuses==expected:
                        transitions.append(statuses);return
                    time.sleep(.05)
                raise RuntimeError('混合状态不符',statuses)
            if mouse:task_details(2, 'child')
            else:key('Home', 'Down', 'Down')
            task_action('Cancel', 'c')
            verify_mixed(['failed','cancelled','completed','password','failed']);capture('cancelled')
            if mouse:task_details(4, 'child-password')
            else:key('Escape','F8','Home',*['Down']*4)
            task_action('Password', 'p')
            wait_frame('depth=2','field=pass');capture('password')
            if mouse:click_control('Field(pass)', 'targets')
            write_path(secret)
            if mouse:click_control('Ok')
            else:key('Return')
            verify_mixed(['failed','cancelled','completed','completed','failed'])
            import zipfile
            with zipfile.ZipFile(root/'repair.zip','w') as repaired:repaired.writestr('fixed.txt',b'repaired')
            (root/'repair.zip').replace(work/'bad.zip');(root/parts[1].name).rename(parts[1])
            capture('answered')
            tasks_exit()
            tasks_open()
            if not mouse:key('Home')
            task_action('Retry', 't')
            wait_frame('depth=2');capture('confirm')
            if any(json.loads(f.read_bytes())['attempt']==2 for f in jobs.glob('*.json')):raise RuntimeError('未经确认即重试')
            if mouse:click_control('Confirm')
            else:key('Tab','Return')
            retry,statuses=mixed_state(2)
            if statuses!=['completed','completed'] or retry['parent']!=first['job_id']:raise RuntimeError('失败重试范围不符',statuses)
            if before!=good_identity() or (work/'bad/fixed.txt').read_bytes()!=b'repaired' or (work/'set/sample.bin').read_bytes()!=(root/'sample.bin').read_bytes():raise RuntimeError('交付不符')
            if (work/'00').exists() or (work/'cancel').exists():raise RuntimeError('跳过或取消项产生输出')
            if retry['job_id']==first['job_id'] or any(secret.encode() in f.read_bytes() for f in jobs.rglob('*') if f.is_file()):raise RuntimeError('重试 ID 或口令存储异常')
            if (work/'locked'/'sample.bin').read_bytes()!=(root/'sample.bin').read_bytes():raise RuntimeError('补密后内容不符')
            def token(job_id):return hashlib.sha256(job_id.encode()).hexdigest()
            proof=dict(transitions=transitions,attempts=[first['attempt'],retry['attempt']],retry=statuses,
                       ids=[token(first['job_id']),token(retry['parent']),token(retry['job_id'])],
                       before=before,after=good_identity(),excluded=[(work/name).exists() for name in ('00','cancel')],
                       fixed=hashlib.sha256((work/'bad/fixed.txt').read_bytes()).hexdigest(),
                       restored=hashlib.sha256((work/'set/sample.bin').read_bytes()).hexdigest())
            (out/'mixed-batch.json').write_text(json.dumps(proof))
            checks=['mixed_preview','excluded','cancel_child','answered','confirmed','failed_only','kept_good']
            capture('completed')
            tasks_exit()
        elif batch:
            if mouse:click(19,194);click(19,218);click(115,48)
            else:key('space','Down','space','F6')
            wait_frame('depth=1');capture('initial')
            if mouse:click(181,441);click(716,360);click(340,360);write_path(destination)
            else:
                ctrl=d.keysym_to_keycode(XK.string_to_keysym('Control_L'))
                xtest.fake_input(d,X.KeyPress,ctrl);key('a');xtest.fake_input(d,X.KeyRelease,ctrl);d.sync();write_path(destination)
                key(*['Tab']*4,'space',*['Tab']*9)
            wait_frame('layout=Some(0)','loading=false');capture('recursive')
            choice=2 if proof else int(sys.argv[4][5:] or '4')
            previous=(out/f'{mode}-recursive.png').read_bytes()
            for i in range(choice):
                if mouse:click(818,391);capture('dropdown'+str(i));click(370,[453,484,515,422][i])
                else:
                    key('Right')
                    if i==3:
                        wait_frame('layout=Some(4)','loading=false');capture('smart');key('Right')
                wait_frame(f'layout=Some({(i+1)%4})','loading=false');capture('layout'+str(i))
                current=(out/f'{mode}-layout{i}.png').read_bytes()
                assert current!=previous, '布局操作后画面未变化'
                previous=current
            if mouse:click(686,610)
            else:key(*['Tab']*7,'Return')
            capture('exclude')
            if mouse:click(181,360);click(702,457)
            else:key('Tab','space','Tab','Return')
            wait_frame('depth=1','loading=false');capture('preview')
            boundary=trace.stat().st_size
            if mouse:click(584,610)
            else:key('Tab','Tab','Return')
            wait_frame('busy=false','depth=1','layout=None',after=boundary)
            capture('result')
            left,right={1:('out/a/a.txt','out/sub/b/b.txt'),2:('out/a.txt','out/b.txt'),3:('packs/a/a.txt','packs/sub/b/b.txt'),4:('out/a/a.txt','out/b/b.txt')}[choice]
            if proof:
                assert all(f.read_bytes()==v for f,v in originals.items())
                assert {str(f.relative_to(base)):f.read_bytes() for f in base.rglob('*') if f.is_file() and f not in originals and f.suffix!='.zip'}=={'packs/out/a.txt':b'packs/a.zip','packs/out/b.txt':payload}
            else:
                assert {str(p.relative_to(work)):p.read_bytes() for p in work.rglob('*') if p.is_file() and p.suffix!='.zip'}=={left:b'packs/a.zip',right:b'packs/sub/b.zip'}
            checks=['scan','recursive','exclude','two_outputs','layout_'+str(choice)]
            if proof:
                checks+=['volume_group_once','output_not_scanned']
                (Path(sys.argv[2])/'group.json').write_text(json.dumps(dict(volumes=[f.name for f in volumes],output=destination,sha256=hashlib.sha256((base/'packs/out/b.txt').read_bytes()).hexdigest(),sentinel=hashlib.sha256(sentinel.read_bytes()).hexdigest())))
            if choice==4:checks.append('four_layouts')
            if mouse:click(793,422)
            else:key('Escape')
        elif scenario=='icon-theme':
            import hashlib, re
            def pixels():
                time.sleep(.22)
                return hashlib.sha256(window.get_image(20,184,68,373,X.ZPixmap,0xffffffff).data).hexdigest()
            def icon_state():
                lines=trace.read_text(errors='replace').splitlines()
                last=next(line for line in reversed(lines) if line.startswith('TABA_UI layout '))
                return {k:int(v) for k,v in re.findall(r'(top|cursor|cached|pending|loaded|system)=(\d+)',last)}
            def stable_icons():
                for _ in range(90):
                    state=icon_state()
                    if state['pending']==0 and 0<state['loaded']<state['cached']<=128:return state
                    time.sleep(.05)
                raise RuntimeError('Cache did not settle with a hit and a miss')
            def change(theme):
                tmp=icon_config.with_suffix('.next')
                tmp.write_text('[Icons]\nTheme='+theme+'\n')
                tmp.replace(icon_config)
            key('Page_Down','space')
            wait_frame('marked=1')
            base=stable_icons()
            assert base['top']>0
            initial=pixels()
            capture('before')
            for theme in ['Papirus','breeze-dark','Papirus']:
                change(theme)
            for _ in range(24):
                if pixels()!=initial and icon_state()['pending']==0:break
            else:raise RuntimeError('Same icon pixels after atomic theme replacement')
            after=stable_icons()
            assert after['system'] == base['system'] + 1
            def invalidations(state):
                return sum(f"cached=0 pending=3 loaded=0 system={state['system']} " in line
                           for line in trace.read_text(errors='replace').splitlines())
            assert invalidations(after) >= 1
            before_app = invalidations(after)
            assert all(after[k]==base[k] for k in ('top','cursor'))
            wait_frame('marked=1','dark=false')
            capture('after')
            key('F11')
            wait_frame('marked=1','dark=true')
            assert stable_icons()['system']==after['system']
            assert invalidations(after)>before_app
            icon_config.unlink()
            for _ in range(60):
                if icon_state()['system']>after['system']:break
                time.sleep(.05)
            else:raise RuntimeError('Missing theme was not detected')
            final=stable_icons()
            assert invalidations(final)>=1
            wait_frame('marked=1','dark=true')
            assert all(final[k]==base[k] for k in ('top','cursor'))
            capture('fallback')
            checks=dict(before=base,after=after,missing=final,changed_pixels=True)
        elif scenario=='appearance':
            import zipfile,hashlib
            if not mixed:raise RuntimeError('外观测试需要 mixed 输入')
            capture('start')
            key('Return','Return','Down','Return','space','Down','space')
            wait_frame('marked=2','loading=false','language=Chinese','dark=false')
            capture('marked')
            key('F11','F12')
            wait_frame('marked=2','loading=false','language=English','dark=true')
            capture('switched')
            require_text('switched','140x25+0+634',['2selected','58B'],['-negate','-resize','350%','-contrast-stretch','1%x1%'],'eng')
            key('F7')
            wait_frame('depth=1','language=English','marked=2')
            capture('integrity')
            require_text('integrity','132x27+153+232',['Testarchive'],['-negate','-resize','350%','-contrast-stretch','1%x1%'],'eng')
            key('Escape')
            wait_frame('depth=0','marked=2')
            xtest.fake_input(d,X.MotionNotify,x=geom.x+110,y=geom.y+218)
            xtest.fake_input(d,X.ButtonPress,3);xtest.fake_input(d,X.ButtonRelease,3);d.sync();clicks+=1
            wait_frame('marked=2','menu=Some(Context)');capture('context')
            require_text('context','139x25+141+245',['Extract','(2)'],['-negate','-resize','350%','-contrast-stretch','1%x1%'],'eng')
            require_text('context','176x25+141+271',['Testentirearchive'],['-negate','-resize','350%','-contrast-stretch','1%x1%'],'eng')
            click_control('Extract','entries')
            wait_frame('field=path','depth=1','marked=2')
            ctrl=d.keysym_to_keycode(XK.string_to_keysym('Control_L'))
            xtest.fake_input(d,X.KeyPress,ctrl);key('a');xtest.fake_input(d,X.KeyRelease,ctrl);d.sync()
            write_path('delivery')
            for language in ('Traditional', 'Japanese'):
                key('F11','F12')
                wait_frame('language='+language,'field=path','marked=2')
                capture('form-'+language)
            key('F11','F12','F12','F12')
            wait_frame('dark=true','language=English','field=path','marked=2')
            capture('form')
            boundary=trace.stat().st_size;key('Return')
            wait_frame('busy=false','field=-','depth=1',after=boundary);capture('result')
            with zipfile.ZipFile(fixture) as z:
                expected={n:hashlib.sha256(z.read('Drivers/x64/'+n)).hexdigest() for n in ('打印机.cat','打印机.inf')}
            files={p.relative_to(work/'delivery').as_posix():hashlib.sha256(p.read_bytes()).hexdigest()
                   for p in work.rglob('*') if p.is_file() and p!=work/fixture.name}
            assert files==expected and (work/fixture.name).read_bytes()==fixture.read_bytes()
            key('Escape','F8');wait_frame('language=English','depth=1');capture('tasks')
            key('F12','F12','F12','F12');wait_frame('language=Chinese','depth=1');capture('tasks-zh')
            key('Escape','F9',*['Down']*8,'Return')
            assert app.wait(timeout=5)==0
            prefs=json.loads(config.read_bytes())
            assert (prefs['theme'],prefs['language'])==('dark','zh-CN')
            launch(work,'restarted-')
            wait_frame('language=Chinese','dark=true','active=true')
            capture('restart')
            checks=dict(sha256=files,selection=True,form=True,tasks=True,restart=True)
        elif sys.argv[4:]==['driver']:

            import zipfile, hashlib
            capture('main')
            if mixed:
                click(110,194,2);wait_frame('depth=0','loading=false')
                key('Return','Down','Return');capture('folder')
                click(19,194);key('Down','space');capture('marked')
                click(115,48);wait_frame('depth=1','field=path');capture('extract')
                boundary=trace.stat().st_size;key('Return')
            elif mouse:
                for y in [194,194,218]:
                    boundary=trace.stat().st_size
                    click(110,y,2)
                    wait_frame('loading=false','depth=0',after=boundary)
                click(787,115);wait_frame('focus=Address');capture('folder')
                click(905,115);wait_frame('focus=List')
                click(19,194);click(19,218);click(115,48);capture('extract')
                boundary=trace.stat().st_size;click_control('Ok')
            else:
                key('Return','Return','Down','Return')
                ctrl=d.keysym_to_keycode(XK.string_to_keysym('Control_L'))
                xtest.fake_input(d,X.KeyPress,ctrl);key('l');xtest.fake_input(d,X.KeyRelease,ctrl);d.sync();keys+=1
                wait_frame('focus=Address');capture('folder')
                key('Escape');wait_frame('focus=List')
                key('space','Down','space','F6');capture('extract');boundary=trace.stat().st_size;key('Return')
            wait_frame('busy=false','depth=1','field=-',after=boundary);capture('result')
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
        elif scenario in ('77','78'):
            if mouse:click(19,194);click(42,53);pick('format',2);field_click('advanced')
            else:key('space','F2','Tab','Tab','Tab','Right','Right');focus_field('advanced');key('Return')
            wait_frame('depth=2','field=dict');capture('advanced')
            if mouse:
                if scenario=='78':pick('split',1,'split-list')
                field_click('pass');wait_frame('field=pass');write_path(secret)
                field_click('again');wait_frame('field=again');write_path(secret)
                if scenario=='78':field_click('headers')
            else:
                focus_field('split')
                if scenario=='78':key('Right')
                key('Tab','Tab','Tab');wait_frame('field=pass');write_path(secret)
                key('Tab');wait_frame('field=again');write_path(secret)
                key('Tab','Tab')
                if scenario=='78':key('space')

            capture('options')
            accept()

            wait_frame('depth=1');capture('configured');boundary=trace.stat().st_size
            accept()

            wait_frame('busy=false','depth=1','field=-',after=boundary);capture('result')
            verify=runpy.run_path(str(Path(__file__).with_name('rar_readback26.py')))['verify']
            parts=verify(work,root/'readback',payload,secret,scenario=='78')
            if mouse:click(793,422)
            else:key('Escape')
            wait_frame('depth=0','loading=false');capture('published')
            checks=['data_encrypted']
            if scenario=='78':
                if mouse:click(110,218,2)
                else:key('End','Return')
                wait_frame('depth=1','field=pass');capture('locked')
                for attempt,value in enumerate(('wrong',secret)):
                    if mouse:click(346,310);wait_frame('field=pass')
                    write_path(value);boundary=trace.stat().st_size
                    if mouse:click(700,408)
                    else:key('Return')
                    if not attempt:
                        wait_frame('depth=1','field=pass',after=boundary);capture('retry')
                        require_text('retry','180x29+159+217',['重试密码'],['-resize','300%','-colorspace','gray','-negate','-contrast-stretch','1%x1%'])
                    else:
                        wait_frame('depth=0','loading=false',after=boundary);capture('unlocked')
                        require_text('unlocked','180x23+60+183',['data.bin'],['-resize','300%','-contrast-stretch','1%x1%'],'eng')
                checks.extend(['encrypted_names','rar_volumes','wrong_retry'])
            if secret.encode() in trace.read_bytes():raise RuntimeError('口令出现在诊断中')
        elif create:
            capture('main')
            index=['zip','7z','rar'].index(fmt)
            if mouse:
                click(19,194);click(19,218);click(42,53)
                if index:pick('format',index,'choices')
            else:key('space','Down','space','F2','Tab','Tab','Tab',*['Right']*index)
            if advanced_rar:
                if mouse:field_click('advanced')
                else:focus_field('advanced');key('Return')
                wait_frame('depth=2','field=dict');capture('advanced')
                if mouse:field_click('solid');field_click('recovery');wait_frame('field=recovery');write_path('3')
                else:focus_field('solid');key('space','Tab');wait_frame('field=recovery');write_path('3')
                capture('options')
                accept()

                wait_frame('depth=1')
            if level is not None:
                if mouse:pick('level',level,'levels')
                else:focus_field('level');key(*['Left']*3,*['Right']*level)
            wait_frame('depth=1');capture('format')
            boundary=trace.stat().st_size
            accept()

            deadline=time.monotonic()+5
            while not list(work.glob('*.'+fmt)) and time.monotonic()<deadline:time.sleep(.05)
            wait_frame('busy=false','depth=1','field=-',after=boundary);capture('result')
            archive,=work.glob('*.'+fmt)
            dest=root/'readback';dest.mkdir()
            tool=shutil.which('rar' if fmt=='rar' else '7z');assert tool
            for verb in ['t','x']:
                flags=['-cfg-','-idq'] if fmt=='rar' else ['-t'+fmt]
                sp.run([tool,verb,*flags,'--',archive],cwd=dest,check=True,capture_output=True,stdin=sp.DEVNULL,timeout=10)
            checks={fmt+'_create':True,fmt+'_independent_readback':True}
            if scenario=='create':
                import hashlib
                actual={f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in dest.iterdir()}
                (out/'readback.json').write_text(json.dumps(actual))
            if roots_rar:
                expected={d+'/same.txt':d.encode() for d in ('left','right')}
                if {f.relative_to(dest).as_posix():f.read_bytes() for f in dest.rglob('*') if f.is_file()}!=expected:
                    raise RuntimeError('两目录同名文件交付不符')
                checks['two_directories']=True
            else:
                assert {f.name:f.read_bytes() for f in dest.iterdir()}=={'a.txt':'中文 日本語'.encode(),'b.txt':b'taba'*(65536 if level is not None or advanced_rar else 1)}
            if advanced_rar:
                detail=sp.run(['rar','lt','-cfg-','--',archive],cwd=dest,check=True,capture_output=True,stdin=sp.DEVNULL,timeout=10).stdout.lower()
                if b'solid' not in detail or b'recovery' not in detail:raise RuntimeError('成品缺少固实或恢复记录')
                checks.update(solid=True,recovery=True)
            if level is not None:
                listing=sp.run(['rar','lt','-cfg-','--',archive],cwd=dest,check=True,capture_output=True,stdin=sp.DEVNULL,timeout=10).stdout
                if f'-m{level} '.encode() not in listing:raise RuntimeError('实际 RAR 压缩等级不符',level)
                checks[f'level_{level}']=True
            if mouse:click(793,422)
            else:key('Escape')
            if fmt in ('zip','7z'):
                wait_frame('depth=0','loading=false');capture('selected')
                if mouse:click(500,51)
                else:
                    alt=d.keysym_to_keycode(XK.string_to_keysym('Alt_L'))
                    xtest.fake_input(d,X.KeyPress,alt);key('Return');xtest.fake_input(d,X.KeyRelease,alt);d.sync()
                wait_frame('depth=1','busy=false');capture('info')
                if mouse:click(793,420)
                else:key('Escape')
                wait_frame('depth=0')
                if mouse:click(195,50)
                else:key('F7')
                wait_frame('depth=1');capture('test');boundary=trace.stat().st_size
                if mouse:click(701,403)
                else:key('Return')
                wait_frame('depth=1','busy=false',after=boundary);capture('tested')
                if mouse:click_control('Ok')
                else:key('Escape')
                require_text('tested','121x22+168+281',['完整性测试通过'],['-resize','300%'])
                require_text('info','400x128+169+251',['Store' if fmt=='zip' else 'LZMA2'],['-channel','R','-separate','-resize','300%','-contrast-stretch','2%x2%'],'chi_sim+eng','6')
                checks[fmt+'_ui_test_info_open']=True
        else:
            capture('main');settings('auto')
            path=os.environ.get('TABA_TEST_RAR_PATH') or shutil.which('rar')
            assert Path(path).is_absolute()
            cfg=root/'cfg/taba/settings.json'
            for label,value in [('explicit',path),('missing','/usr/bin/notrar'),('reset','')]:
                if mouse:
                    if label!='explicit':field_click('rar',clear=True)
                    field_click('rar')
                else:
                    focus_field('rar')
                    if label!='explicit':
                        for name in ('Control_L','a'):
                            xtest.fake_input(d,X.KeyPress,d.keysym_to_keycode(XK.string_to_keysym(name)))
                        for name in ('a','Control_L'):
                            xtest.fake_input(d,X.KeyRelease,d.keysym_to_keycode(XK.string_to_keysym(name)))
                        keys+=2;d.sync();time.sleep(.1);key('BackSpace')
                wait_frame('depth=1','field=rar','type=edit');write_path(value);capture(label+'-edit')
                if mouse:click_control('Ok')
                else:key('Return')
                wait_frame('depth=0');capture(label+'-saved')
                assert cfg.exists() and (json.loads(cfg.read_bytes()).get('rar_engine') or '')==value,label
                settings(label)
                if label=='missing':
                    if mouse:click_control('Close')
                    else:key('Escape')
                    wait_frame('depth=0')
                    if mouse:click(110,194,2)
                    else:key('Return')
                    wait_frame('depth=0','loading=false');capture('read-disabled')
                    if mouse:click(115,48)
                    else:key('F6')
                    wait_frame('field=path');capture('read-target');boundary=trace.stat().st_size
                    if mouse:click_control('Ok')
                    else:key('Return')
                    wait_frame('busy=false','depth=1','field=-',after=boundary);capture('read-result')
                    if (work/'source/record.txt').read_bytes()!=b'RAR read check':raise RuntimeError('缺引擎时读取失败')
                    if mouse:click_control('Ok');click(85,115)
                    else:key('Escape','BackSpace')
                    wait_frame('depth=0','loading=false');capture('back')
                    if mouse:click(19,218);click(19,242);click(42,53);pick('format',2)
                    else:key('End','space','F2','Tab','Tab','Tab','Right','Right')
                    wait_frame('depth=1','field=format');capture('retained')
                    require_text('retained','125x23+167+144',['RAR引擎不可用'],['-resize','300%'])
                    require_text('retained','590x88+166+75',['1个来源verify','RAR'],['-channel','R','-separate','-resize','300%','-contrast-stretch','1%x1%'],'chi_sim+eng','6')
                    accept()

                    wait_frame('depth=1','busy=false');capture('refused')
                    if mouse:click_control('Explain')
                    else:key('F1')
                    wait_frame('depth=2');capture('error-details')
                    if mouse:click(794,400)
                    else:key('Escape')
                    wait_frame('depth=1');capture('after-error')
                    require_text('error-details','125x23+167+282',['RAR引擎不可用'],['-resize','300%'],'chi_sim+eng')
                    require_text('refused','110x24+166+566',['RAR引擎不可用'],['-resize','300%'],'chi_sim+eng')
                    for page in ['retained','refused','after-error']:
                        require_text(page,'140x24+280+214',['verify.rar'],['-resize','300%'],'chi_sim+eng')
                    if (work/'verify.rar').exists() or (work/'verify').read_bytes()!=b'create check':raise RuntimeError('拒绝后文件改变')
                    if mouse:click_control('Close')
                    else:key('Escape')
                    wait_frame('depth=0');settings('recheck')
            if mouse:click_control('Close')
            else:key('Escape')
        wait_frame('depth=0','loading=false','busy=false');capture('return')
        if not scenario:
            for stage,expected in [('auto',['RAR引擎可用','PATH']),('explicit',['RAR引擎可用','设置']),('missing',['RAR引擎不可用']),('recheck',['RAR引擎不可用']),('reset',['RAR引擎可用','PATH'])]:
                # 只读引擎状态行，避免上方随机缓存目录被识别为状态的一部分。
                require_text(stage,f'625x24+166+{89 if mouse else 67}',expected,['-resize','300%'],'chi_sim+eng','7')
            checks=dict(explicit=True,missing=True,reset=True,automatic=True,rechecked=True,read_disabled=True,form_retained=True)
        if mouse:click(25,15);click(75,240)
        else:key('F9',*['Down']*8,'Return')

        if scenario=='301':
            wait_frame('depth=1','busy=false')
            capture('clipboard-exit')
            if mouse:click_control('Quit')
            else:key('Left','Return')
        assert app.wait(timeout=4)==0
        if scenario=='161':
            if termios.tcgetattr(tty_slave)!=initial_tty:raise RuntimeError('启动终端属性改变')
            checks.append('termios_restored')
        if mixed:
            if not keys or not clicks:raise RuntimeError('缺少混合输入')
        elif (keys if mouse else clicks)!=0:raise RuntimeError('混入其他输入')
        import hashlib
        print(json.dumps(dict(checks=checks,created=create,mouse=clicks,keys=keys,text=text,elf=hashlib.sha256(exe.read_bytes()).hexdigest(),elapsed=time.monotonic()-start)))
    finally:
        if app:
            (out/'events.txt').write_bytes(b''.join(l for l in trace.read_bytes().splitlines(True) if l.startswith(b'TABA_UI ')))
        for fd in (tty_master,tty_slave,probe_fd):
            if fd is not None:os.close(fd)
        for p in [app,bus,server]:
            if p and p.poll() is None:
                p.terminate()
                try:p.wait(timeout=5)
                except sp.TimeoutExpired:p.kill();p.wait()
        if bus:
            mount=root/'doc'
            for _ in range(40):
                if not mount.is_mount():break
                time.sleep(.05)
            if mount.is_mount() and sp.check_output(['findmnt','-rn','-M',mount,'-o','FSTYPE']).strip()==b'fuse.portal':
                sp.run(['fusermount3','-u',mount],check=True,timeout=5)
