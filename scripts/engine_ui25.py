"""发行包真实 PTY：只使用 Classic 控件更改引擎设置。"""
import importlib.util
import json
import shutil
import subprocess as sp
from pathlib import Path
import sys
import runpy
import zipfile
import time, random, secrets, re

spec=importlib.util.spec_from_file_location('pty_linux',Path(__file__).with_name('pty_linux.py'))
ui=importlib.util.module_from_spec(spec)
spec.loader.exec_module(ui)
ui.exe=Path(sys.argv[1]).resolve(strict=True)
ui.output=Path(sys.argv[2]).resolve()
ui.output.mkdir(parents=True,exist_ok=True)
ui.mode=sys.argv[3]
mouse=ui.mode=='mouse'
assert ui.mode in ('mouse','keyboard')
start=time.monotonic()
workspace = runpy.run_path(str(Path(__file__).with_name("verify_smart_worker.py")))["isolated_ui_workspace"]
with workspace(ui.exe, 'engine-ui-', 'run') as tmp:
    root=Path(tmp);cwd=root/'work';cwd.mkdir();(root/'run').mkdir()
    roots_rar=len(sys.argv)>4 and sys.argv[4]=='79'
    advanced_rar=len(sys.argv)>4 and sys.argv[4]=='76'
    level=int(sys.argv[4])-70 if len(sys.argv)>4 and sys.argv[4] in ('70','71','72','73','74','75') else None
    level_names=('存储','最快','快速','标准','较好','最大')
    create=roots_rar or advanced_rar or level is not None or (len(sys.argv)>4 and sys.argv[4]=='create')
    batch=len(sys.argv)>4 and sys.argv[4].startswith('batch')
    if batch:
        proof=sys.argv[4]=='batch2proof'
        destination='packs/out' if proof else 'out'
        base=cwd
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
            with zipfile.ZipFile(cwd/loc,'w') as z:z.writestr(Path(loc).stem+'.txt',loc.encode())
    if create:
        if roots_rar:
            for folder in ('left','right'):
                (cwd/folder).mkdir()
                (cwd/folder/'same.txt').write_bytes(folder.encode())
        else:
            (cwd/'a.txt').write_text('中文 日本語');(cwd/'b.txt').write_bytes(b'taba')
            if level is not None or advanced_rar:(cwd/'b.txt').write_bytes(b'taba'*65536)
    env=ui.base_env(root);env.pop('TABA_RAR',None)
    scenario=sys.argv[4] if len(sys.argv)>4 else ''
    live=scenario=='appearance-job'
    if live:
        scenario='141'
        if sys.argv[3]!='keyboard':raise RuntimeError('偏好切换使用键盘路线')
        cfg=root/'cfg/taba/settings.json'
        cfg.parent.mkdir(parents=True,exist_ok=True)
        cfg.write_text(json.dumps(dict(language='zh-CN',terminal_theme='light')))
    secret=secrets.token_hex(12)
    if scenario == '301':
        routes30=runpy.run_path(str(Path(__file__).with_name('routes30.py')))
        routes30['prepare'](cwd)
    elif scenario in ('recovery-multiple','salvage'):
        multi=scenario=='recovery-multiple'
        entry,output,verify=runpy.run_path(str(Path(__file__).with_name('repair_ui.py')))['prepare_partial'](cwd,ui.output,multi)
    elif scenario=='recovery':
        verify_recovery=runpy.run_path(str(Path(__file__).with_name('repair_ui.py')))['prepare_recovery'](cwd, ui.output)
    elif scenario=='202':
        verify_repaired=runpy.run_path(str(Path(__file__).with_name('repair_ui.py')))['prepare'](cwd, ui.output)
    elif scenario=='102':
        cfg=root/'cfg/taba/settings.json'
        cfg.parent.mkdir(parents=True,exist_ok=True)
        cfg.write_text(json.dumps(dict(language='zh-CN',terminal_theme='light')))
        env.pop('NO_COLOR',None)
        (cwd/'inside').mkdir()
        (cwd/'inside'/'needle.txt').write_bytes(b'found')
        (cwd/'inside'/'other.txt').write_bytes(b'other')
        (cwd/'outside.txt').write_bytes(b'outside')
    elif scenario=='131':
        front=runpy.run_path(str(Path(__file__).with_name('foreground26.py')))['Foreground'](cwd,ui.output)
    elif scenario in ('77','78'):
        import random
        secret=secrets.token_hex(12)
        payload=random.Random(2678).randbytes(11*1024*1024)
        (cwd/'data.bin').write_bytes(payload)
    elif scenario in ('141','142'):
        import zipfile
        jobs=root/'state/taba/jobs-v1'
        blocks=1024 if live else 256
        if scenario=='141':
            with (cwd/'payload.bin').open('wb') as stream:
                block=bytes(range(256))*4096
                for _ in range(blocks):stream.write(block)
        else:
            for stem in ('first','second'):
                with zipfile.ZipFile(cwd/(stem+'.zip'),'w') as archive:archive.writestr('note.txt',stem.encode())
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
                with zipfile.ZipFile(cwd/'payload.zip') as archive:
                    assert archive.namelist()==['payload.bin']
                    with archive.open('payload.bin') as stream:
                        for _ in range(blocks):assert stream.read(len(block))==block
                        assert not stream.read(1)
            else:
                assert {str(f.relative_to(cwd)):f.read_bytes() for f in cwd.rglob('note.txt')}=={'first/note.txt':b'first','second/note.txt':b'second'}
    elif scenario=='111':
        import zipfile
        dest=cwd/'pair';dest.mkdir();archive=cwd/'pair.zip'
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
    if scenario=='201':
        for i in range(4):(cwd/f'item{i}.txt').write_text(str(i))
    if scenario in ('101','161'):(cwd/'pick.txt').write_bytes(b'picker')
    if not scenario:
        (root/'record.txt').write_bytes(b'RAR read check')
        (cwd/'verify').write_bytes(b'create check')
        sp.run(['rar','a','-cfg-','-idq','--',cwd/'source.rar','record.txt'],cwd=root,env=env,check=True,timeout=12)
    if scenario in ('8','10'):
        (root/'sample.bin').write_bytes(random.Random(26).randbytes(390000))
        extras=['needle.txt'] if scenario=='8' else []
        if extras:(root/'needle.txt').write_bytes(b'volume selection')
        sp.run(['rar','a','-cfg-','-idq','-m0','-v128k','--',cwd/'set.rar','sample.bin',*extras],cwd=root,env=env,check=True,timeout=20)
        parts=sorted(cwd.glob('*.rar'))
        if len(parts)<3:raise RuntimeError('真实 RAR 分卷不足')
        if scenario=='8':
            # 使用当前隔离会话的随机口令
            sp.run([ui.exe,'create',cwd/'zzz.rar',root/'sample.bin','--volume-size','240KiB','--encrypt-names','--password-stdin','--json'],input=(secret+'\n').encode(),cwd=root,env=env,capture_output=True,check=True,timeout=30)
            locked=sorted(cwd.glob('zzz*.rar'))
            if len(locked)!=2:raise RuntimeError('加密分卷夹具数量异常')
        if scenario=='10':
            parts[1].rename(root/parts[1].name)
            (cwd/'bad.zip').write_bytes(b'PK-broken')
    if scenario in ('10','14'):
        with zipfile.ZipFile(cwd/'good.zip','w') as z:z.writestr('note.txt',b'good')
    if scenario in ('10','15'):
        (root/'note').write_bytes(b'locked')
        sp.run([ui.exe,'create',cwd/'locked.7z',root/'note','--encrypt-names','--password-stdin','--json'],cwd=root,env=env,input=(secret+'\n').encode(),capture_output=True,check=True,timeout=20)
    if scenario=='151':
        import zipfile
        sample=cwd/'sample.zip'
        with zipfile.ZipFile(sample,'w') as z:z.writestr('note.txt',b'new')
        original=sample.read_bytes()
        dest=cwd/'sample';dest.mkdir();old=dest/'note.txt';old.write_bytes(b'old')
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
    elif scenario=='12':
        (root/'drop.txt').write_bytes(b'drop')
        (root/'keep.txt').write_bytes(b'keep')
        copies=[]
        for fmt in ('zip','7z','rar'):
            folder=cwd if fmt=='zip' else root/fmt
            folder.mkdir(exist_ok=True)
            archive=folder/('copy.'+fmt)
            args=['rar','a','-cfg-','-idq'] if fmt=='rar' else ['7z','a','-t'+fmt]
            sp.run([*args,'--',archive,'drop.txt','keep.txt'],cwd=root,env=env,check=True,capture_output=True,timeout=15)
            copies.append((fmt,archive,ui.digest(archive)))
    if scenario=='10':
        shutil.copyfile(cwd/'locked.7z',cwd/'cancel.7z')
        shutil.copyfile(cwd/'good.zip',cwd/'00.zip')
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
    def launch(path):return ui.Terminal(path,120,54 if scenario in ('','161') else 38,env=env,prefix='engine-'+ui.mode,root=root,secrets=[secret],counts=counts)
    counts=dict(keys=0,mouse=0,text=0)
    a=launch(cwd)
    def settings(name):
        a.menu(mouse,3,0,'设置…')
        a.wait_for('预设与引擎')
        a.wait_for(predicate=lambda s:'RAR 引擎可用' in s or 'RAR 引擎不可用' in s)
        return a.capture(name)
    try:
        a.wait_for('Taba')
        if scenario in ('141','142'):
            if scenario=='141':
                a.wait_for('payload.bin')
                if mouse:a.click_button('添加')
                else:a.key('f2')
                a.wait_for('payload.zip');a.capture('create')
                if mouse:a.click_text('后台提交');a.click_button('确定')
                else:a.key(*['tab']*7,'space',*['tab']*4,'enter')
            else:
                a.wait_for('second.zip')
                if mouse:a.click_mark('first.zip');a.click_mark('second.zip');a.click_button('解压到')
                else:a.key('space','down','space','f6')
                a.wait_for('批量解压到');a.settle();a.capture('batch')
                if mouse:a.click_text('后台提交');a.click_button('确定')
                else:a.key(*['tab']*4,'space','tab','tab','enter')
            a.wait_for('后台任务 · F8');job,_=observe_job();a.capture('submitted',job)
            if live:
                for _ in range(100):
                    if observe_job()==(job,['running']):break
                    time.sleep(.03)
                assert observe_job()==(job,['running'])
                a.key('f11','f12');a.capture('running-en',job)
                a.wait_for('F8 Manager')
                prefs=json.loads(cfg.read_bytes())
                assert (prefs['terminal_theme'],prefs['language'])==('dark','en')
                a.key('f12','f12','f12','f12');a.wait_for('后台任务 · F8')
                assert observe_job()==(job,['running'])
            if scenario=='141':
                if mouse:a.click_button('任务管理操作');a.click_button('暂停')
                else:a.key('space')
                verify_pause(job);a.wait_for('已暂停');a.capture('paused',job)
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            a.menu(mouse,0,8,'退出');assert a.process.wait(timeout=5)==0;a.close();a=launch(root);a.wait_for('Taba')
            if mouse:a.click_text('任务 F8')
            else:a.key('f8')
            a.wait_for(job);a.capture('reconnected',job)
            if scenario=='141':
                verify_pause(job)
                try:
                    a.wait_for('[1] 已暂停')
                    assert a.capture('reconnected',job).count('已暂停') == 2
                finally:
                    if mouse:a.click_button('任务管理操作');a.click_button('继续')
                    else:a.key('space')
                a.capture('resumed',job)
            verify_background(job)
            a.wait_for('已完成');a.capture('completed',job)
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            checks=['create_reconnected','resume_after_exit'] if scenario=='141' else ['batch_reconnected']
            if live:
                assert observe_job()==(job,['completed'])
                checks=dict(job=job,switched_while_running=True,reconnected=True,completed_bytes=blocks*len(block))
        elif scenario=='111':
            if mouse:a.open_row('pair.zip')
            else:a.key('down','enter')
            a.wait_for('b.txt');a.capture('opened')
            for stage in ('cancel','replace','rename','overwrite'):
                if mouse:a.click_button('解压到')
                else:a.key('f6')
                a.wait_for('目的地');a.capture(stage+'-request')
                if mouse:a.click_button('确定')
                else:a.key('enter')
                a.wait_for('文件冲突');a.capture(stage+'-conflict','a.txt')
                if stage=='replace':replace_conflict()
                if stage in ('rename','overwrite'):
                    if mouse:a.click_text('应用到后续同类冲突')
                    else:a.key('shift-tab','space','tab')
                    a.capture(stage+'-all')
                if mouse:a.click_button({'cancel':'取消','rename':'自动改名'}.get(stage,'覆盖'))
                else:a.key(*['tab']*{'cancel':0,'rename':2}.get(stage,3),'enter')
                a.wait_absent('文件冲突');a.settle();a.capture(stage+'-result',{'cancel':'已取消','replace':'目标已存在或已变化','rename':'改名 2','overwrite':'完成 2'}[stage])
                copies=verify_conflict(stage)
                if stage=='rename':saved=copies
                if stage=='overwrite' and copies!=saved:raise RuntimeError('已有副本被修改')
                if mouse:a.click_button('关闭')
                else:a.key('esc')
                a.wait_absent('关闭');a.settle()
            checks=['cancel_preserved','replacement_rejected','rename_pair','overwrite_pair']
        elif scenario=='301':
            checks=routes30['terminal'](a,mouse,cwd,ui.output)
        elif scenario in ('recovery-multiple','salvage'):
            a.wait_for(entry)
            if mouse:a.click_mark(entry)
            else:a.mark_by_name(entry)
            for cancel in (True,False):
                if multi:
                    if mouse:a.click_text('工具',max_y=2);a.click_text('修复 RAR…')
                    else:a.key('m','right','right','enter')
                elif mouse:a.click_text('工具',max_y=2);a.click_text('抢救可读文件')
                else:a.key('\x1bs')
                a.wait_for(output.name);a.capture('scope-'+str(cancel),output.name)
                if mouse:a.click_button('取消' if cancel else '确定')
                else:a.key('esc' if cancel else 'enter')
                if cancel:verify(True)
            a.wait_for('修复 RAR · 完成' if multi else '抢救可读文件 · 部分完成',timeout=25)
            a.capture('result');checks=verify(False)
            if mouse:a.click_button('关闭')
            else:a.key('enter')
        elif scenario=='recovery':
            a.wait_for('Archive.part1.rev')
            if mouse:a.click_mark('Archive.part1.rev')
            else:a.mark_by_name('Archive.part1.rev')
            for cancel in (True,False):
                if mouse:a.click_text('工具',max_y=2);a.click_text('修复 RAR…')
                else:a.key('m','right','right','enter')
                a.wait_for('Archive.part2.rar')
                a.capture('suggestion-'+str(cancel),'Archive.part2.rar')
                if mouse:a.click_button('取消' if cancel else '确定')
                else:a.key('esc' if cancel else 'enter')
                if cancel:verify_recovery(True)
            a.wait_for('修复 RAR · 完成',timeout=20);a.capture('recovered')
            checks=verify_recovery(False)
            if mouse:a.click_button('关闭')
            else:a.key('enter')
        elif scenario=='202':
            a.wait_for('broken.rar')
            if mouse:a.click_mark('broken.rar');a.click_text('工具',max_y=2);a.click_text('修复 RAR…')
            else:a.mark_by_name('broken.rar');a.key('m','right','right','enter')
            a.wait_for('另存为');a.capture('repair')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('修复 RAR · 完成',timeout=20);a.capture('result')
            checks=verify_repaired()
            if mouse:a.click_button('关闭')
            else:a.key('enter')
        elif scenario=='201':
            cfg=root/'cfg/taba/settings.json'
            a.wait_for('item3.txt');a.capture('start')
            if mouse:a.click_mark('item0.txt')
            else:a.mark_by_name('item0.txt')
            a.wait_for('已选 1 项');a.capture('one')
            if mouse:a.click_text('操作',max_y=2)
            else:a.key('\x1b[21;2~')
            a.wait_for('选择与高级操作');a.capture('context')
            if mouse:a.click_text('选择与高级操作')
            else:a.key('up','right')
            a.wait_for('切换标记');a.capture('selection-submenu')
            if mouse:a.click_text('切换标记')
            else:a.key('down','enter')
            a.wait_for('已选 0 项');a.capture('toggled')
            if mouse:a.click_text('item0.txt')
            else:a.move_to('item0.txt')
            a.menu(mouse,2,5,'设置范围起点')
            if mouse:a.click_text('item2.txt')
            else:a.key('down','down')
            for idx,label,count,stage in [(6,'选择至当前行',3,'range'),(4,'反选',1,'inverted'),(2,'全选',4,'all'),(3,'取消全选',0,'clear')]:
                a.menu(mouse,2,idx,label)
                a.wait_for(f'已选 {count} 项');a.capture(stage,f'已选 {count} 项')
            a.menu(mouse,3,1,'显示与排序');a.wait_for('宽度');a.capture('layout')
            if mouse:a.fill_field(True,'宽度','23')
            else:a.key('tab','tab','tab','ctrl-a');a.paste('23')
            a.capture('width')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_absent('显示与排序');a.settle();a.capture('resized')
            assert json.loads(cfg.read_bytes())['widths'][0]==23
            a.menu(mouse,3,2,'恢复默认布局');a.settle();a.capture('reset')
            assert json.loads(cfg.read_bytes())['widths'][0]==36
            checks=['marked_one','context_toggle','column_width','layout_reset','selection_counts']
        elif scenario=='161':
            import termios
            cfg=root/'cfg/taba/settings.json'
            def presets():return json.loads(cfg.read_bytes()).get('presets',[]) if cfg.exists() else []
            if presets():raise RuntimeError('初始预设非空')
            a.wait_for('pick.txt');a.capture('start')
            if mouse:a.click_mark('pick.txt');a.click_button('添加')
            else:a.mark_by_name('pick.txt');a.key('f2')
            a.wait_for('pick.zip');a.capture('empty','自定义')
            if mouse:a.click_text('另存为预设')
            else:a.key('shift-tab','enter')
            a.wait_for('预设名称');a.capture('name')
            if mouse:a.click_field('预设名称')
            a.paste('sample')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_absent('预设名称');a.capture('saved','pick.zip')
            if [v['name'] for v in presets()]!=['sample'] or b'pick.txt' in cfg.read_bytes():raise RuntimeError('保存预设不符')
            if mouse:a.click_button('取消')
            else:a.key('esc')
            a.menu(mouse,0,8,'退出');assert a.process.wait(timeout=5)==0
            if termios.tcgetattr(a.fd)!=a.initial_termios:raise RuntimeError('终端属性未恢复')
            a.close();a=launch(cwd);a.wait_for('pick.txt');a.capture('restart')
            settings('settings')
            if mouse:a.click_field('压缩预设',dx=45);a.click_text('sample',last=True)
            else:a.key('tab','tab','tab','right')
            a.wait_for('sample');a.capture('selected')
            if mouse:a.click_text('删除所选预设')
            else:a.key('tab','tab','space')
            a.capture('remove')
            if mouse:a.click_button('确定')
            else:a.key_button('确定')
            a.wait_absent('预设与引擎');a.capture('deleted')
            if presets() or (cwd/'pick.zip').exists():raise RuntimeError('删除预设或取消建包失败')
            a.menu(mouse,4,0,'按键与帮助');a.capture('preset-help','Linux x64')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            a.wait_absent('Linux x64');a.capture('restored','pick.txt')
            if not any(row.startswith('>') and 'pick.txt' in row for row in a.screen.display):raise RuntimeError('列表焦点未恢复')
            checks=['preset_saved','preset_deleted','restarted','termios_restored','focus_restored','help']
        elif scenario=='101':
            a.wait_for('pick.txt');a.capture('start')
            (cwd/'refresh.txt').write_bytes(b'new')
            if mouse:a.click_text('刷新')
            else:a.key('f5')
            a.wait_for('refresh.txt');a.capture('refresh')
            if mouse:a.click_mark('pick.txt');a.click_button('添加')
            else:a.mark_by_name('pick.txt');a.key('f2')
            a.wait_for('pick.zip');a.capture('draft','/work/pick.zip')
            for cancel in (True,False):
                if mouse:a.click_text('浏览')
                else:a.key('tab','tab','enter') if cancel else a.key('enter')
                a.wait_for('选择目的地');a.settle();a.capture('picker-'+str(cancel))
                if cancel:
                    if mouse:a.click_button('取消')
                    else:a.key('esc')
                    a.wait_for('添加到新压缩包');a.capture('cancelled','/work/pick.zip')
            if mouse:a.click_text('新建目录')
            else:a.key(*['tab']*4,'enter')
            a.wait_for('目录名称');a.capture('mkdir')
            if mouse:a.click_field('目录名称')
            a.paste('chosen')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('/chosen');a.capture('chosen')
            if mouse:a.click_button('确定')
            else:a.key('space')
            a.wait_for('添加到新压缩包');a.capture('destination','/chosen')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('添加 · 完成');a.capture('published')
            with zipfile.ZipFile(cwd/'chosen/pick.zip') as z:assert z.namelist()==['pick.txt'] and z.read('pick.txt')==b'picker'
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            if (cwd/'pick.zip').exists() or (cwd/'pick.txt').read_bytes()!=b'picker':raise RuntimeError('选择目录后写错位置或修改来源')
            checks=['refresh','picker_cancel','created_directory']
        elif scenario=='151':
            a.wait_for('sample.zip')
            if mouse:a.click_mark('sample.zip');a.click_button('解压到')
            else:a.key('down','space','f6')
            a.wait_for('目的地');a.capture('extract')
            if mouse:a.click_text('后台提交');a.click_button('确定')
            else:a.key(*['tab']*4,'space','tab','tab','enter')
            first=observe('conflict',1);a.wait_for('等待处理冲突');a.capture('pending',first['job_id'])
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            a.menu(mouse,0,8,'退出');assert a.process.wait(timeout=5)==0;a.close();a=launch(root);a.wait_for('Taba')
            if mouse:a.click_text('任务 F8')
            else:a.key('f8')
            a.wait_for(first['job_id']);a.capture('reconnected','等待处理冲突')
            if mouse:
                a.click_text('[1] 等待处理冲突');a.wait_for('后台任务详情');a.click_button('关闭')
                a.click_button('任务管理操作');a.click_button('取消')
            else:a.key('down','c')
            assert observe('cancelled',1)['job_id']==first['job_id'];a.wait_for('已取消');a.capture('cancelled')
            if mouse:a.click_button('任务管理操作');a.click_button('重试')
            else:a.key('t')
            retry=observe('conflict',2);assert retry['parent']==first['job_id'];a.wait_for(retry['job_id']);a.wait_for('[1] 等待处理冲突');a.capture('retried','第 2 次')
            if mouse:
                a.click_text('[1] 等待处理冲突');a.wait_for('后台任务详情');a.click_button('关闭')
                a.click_button('任务管理操作');a.click_button('冲突')
            else:a.key('home','down','v')
            a.wait_for('后台任务冲突');a.capture('resolve')
            if mouse:a.click_button('自动改名')
            else:a.key('tab','tab','tab','enter')
            completed=observe('completed',2);assert completed['job_id']==retry['job_id'];identity=verify_delivery();a.wait_for('已完成');a.capture('delivered')
            if mouse:a.click_text(retry['job_id'])
            else:a.key('home','enter')
            a.wait_for('清除记录');a.capture('parent',retry['job_id'])
            if mouse:a.click_button('清除记录…')
            else:a.key('tab','tab','enter')
            a.wait_for('确认清除');a.capture('clear',retry['job_id'])
            if mouse:a.click_button('确认清除')
            else:a.key('tab','enter')
            a.wait_absent(retry['job_id']);a.capture('cleared',first['job_id'])
            assert not (jobs/(retry['job_id']+'.json')).exists() and observe('cancelled',1)['job_id']==first['job_id'] and verify_delivery()==identity
            checks=['conflict_reconnect','child_cancel','child_retry','clear_preserved']
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        elif scenario=='12':
            checks=[]
            for fmt,archive,before in copies:
                if fmt!='zip':
                    a.menu(mouse,0,8,'退出')
                    assert a.process.wait(timeout=5)==0
                    a.close();a=launch(archive.parent)
                a.wait_for(archive.name)
                if mouse:a.open_row(archive.name)
                else:a.key('enter')
                a.wait_for('keep.txt')
                if mouse:a.click_mark('drop.txt')
                else:a.mark_by_name('drop.txt')
                a.settle();a.capture(fmt+'-marked','drop.txt')
                def delete():
                    if mouse:a.click_button('删除')
                    else:a.key('delete')
                def confirm():
                    if mouse:a.click_button('确认删除')
                    else:a.key('tab','enter')
                def cancel():
                    if mouse:a.click_button('取消')
                    else:a.key('esc')
                if fmt=='rar':
                    a.wait_for('·删除·');delete();a.settle()
                    screen=a.capture('rar-protected','·删除·')
                    assert '从压缩包移除' not in screen and ui.digest(archive)==before
                    checks.append('rar_delete_disabled')
                    continue
                delete();a.wait_for('从压缩包移除');cancel();a.wait_absent('从压缩包移除')
                assert ui.digest(archive)==before
                a.capture(fmt+'-cancel1','drop.txt')
                delete();a.wait_for('从压缩包移除');confirm();a.wait_for('再次确认删除')
                a.capture(fmt+'-second','再次确认删除');cancel();a.wait_for('从压缩包移除');cancel()
                a.wait_absent('从压缩包移除');assert ui.digest(archive)==before
                a.capture(fmt+'-cancel2','drop.txt')
                delete();a.wait_for('从压缩包移除');confirm();a.wait_for('再次确认删除');confirm()
                a.wait_for('删除 · 完成',timeout=20);a.capture(fmt+'-deleted','删除 · 完成')
                if mouse:a.click_button('关闭')
                else:a.key('enter')
                a.wait_absent('删除 · 完成');a.wait_for('keep.txt');a.settle()
                assert 'drop.txt' not in a.capture(fmt+'-kept','keep.txt')
                dest=root/('verify-'+fmt);dest.mkdir()
                sp.run(['7z','x','-t'+fmt,'--',archive],cwd=dest,env=env,check=True,capture_output=True,timeout=15)
                assert {str(f.relative_to(dest)):f.read_bytes() for f in dest.rglob('*') if f.is_file()}=={'keep.txt':b'keep'}
                checks.append(fmt+'_delete_both')
        elif scenario=='8':
            original_volume=parts[1].read_bytes()
            for stage in ('missing-volume','damaged-volume','restored-volume'):
                if stage=='missing-volume':parts[1].rename(root/'withheld')
                elif stage=='damaged-volume':
                    damaged=bytearray(original_volume);damaged[65536]^=1;parts[1].write_bytes(damaged)
                else:
                    (root/'withheld').replace(parts[1])
                    if parts[1].read_bytes()!=original_volume:raise RuntimeError('补卷内容不符')
                if mouse:a.click_button('测试')
                else:a.key('f7')
                a.wait_for('完整性测试');a.capture(stage+'-request')
                if mouse:a.click_button('确定')
                else:a.key('enter')
                expected={'missing-volume':'缺少首卷或中间卷','damaged-volume':'数据或校验码损坏','restored-volume':'完整性测试通过'}[stage]
                a.wait_for(expected);a.capture(stage,expected)
                if mouse:a.click_button('关闭')
                else:a.key('esc')
            if mouse:a.open_row(locked[-1].name)
            else:a.move_to(locked[-1].name);a.key('enter')
            for stage,title,value in [('locked','请输入密码','wrong'),('retry','请重试密码',secret)]:
                a.wait_for(title);a.capture(stage,title)
                if mouse:a.click(55,a.find('临时显示密码')[1]-1)
                a.paste(value)
                if mouse:a.click_button('确定')
                else:a.key('enter')
            a.wait_for('sample.bin');a.capture('unlocked','sample.bin')
            if mouse:a.click(10,4)
            else:a.key('back')
            a.wait_for(parts[1].name)
            if mouse:a.open_row(parts[1].name)
            else:a.move_to(parts[1].name);a.key('enter')
            a.wait_for('sample.bin');a.capture('middle','sample.bin')
            if mouse:a.click_button('解压到')
            else:a.key('f6')
            a.wait_for('目的地')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('完成');a.capture('extracted','完成')
            files=list(cwd.rglob('sample.bin'))
            if len(files)!=1 or files[0].read_bytes()!=(root/'sample.bin').read_bytes():raise RuntimeError('中间卷解压内容不符')
            checks=['middle_open','whole_extract']
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            needle,=cwd.rglob('needle.txt')
            if needle.read_bytes()!=b'volume selection':raise RuntimeError('整包缺少第二项')
            files[0].rename(root/'whole.bin');needle.rename(root/'whole.txt')
            a.wait_for('sample.bin')
            if mouse:a.click_button('测试')
            else:a.key('f7')
            a.wait_for('完整性测试');a.capture('test','完整性测试')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('测试 · 完成');a.capture('tested','测试 · 完成')
            if mouse:a.click_button('关闭');a.click_button('查找')
            else:a.key('esc','f3')
            a.wait_for('查找名称');a.paste('needle');a.capture('query','needle')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_absent('查找名称');a.wait_for('递归查找');a.capture('found','needle.txt')
            if a.has_entry('sample.bin'):raise RuntimeError('查找仍包含不匹配项')
            if mouse:a.click_mark('needle.txt');a.click_button('解压到')
            else:a.key('space','f6')
            a.wait_for('目的地');a.capture('selection','目的地')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('解压到 · 完成');a.capture('partial','完成 1')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            selected,=cwd.rglob('needle.txt')
            if selected.read_bytes()!=b'volume selection' or list(cwd.rglob('sample.bin')):raise RuntimeError('部分提取范围错误')
            checks.extend(['volume_test','volume_search','volume_selection','missing_volume','wrong_volume_password','volume_corruption','volume_restored'])
        elif scenario=='102':
            a.menu(mouse,0,0,'打开…');a.wait_for('打开目录或压缩包');a.capture('open-dialog')
            a.fill_field(mouse,'路径','inside');a.capture('path')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('needle.txt');a.capture('opened','other.txt')
            for index,label,stage,target in [(3,'后退','back','outside.txt'),(4,'前进','next','needle.txt')]:
                a.menu(mouse,0,index,label);a.wait_for(target);a.capture(stage,target)
            a.menu(mouse,0,5,'编辑地址');a.capture('address','清空')
            if mouse:a.click_text('转到',max_y=4)
            else:a.key('enter')
            a.settle()
            if mouse:a.click_button('查找')
            else:a.key('f3')
            a.wait_for('查找名称');a.paste('needle')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('当前目录 “needle”');a.capture('filtered','needle.txt')
            if a.has_entry('other.txt'):raise RuntimeError('查找未限定范围')
            a.menu(mouse,2,8,'返回查找前');a.wait_for('other.txt');a.capture('unfiltered','needle.txt')
            a.menu(mouse,4,1,'关于 Taba');a.wait_for('随包 7-Zip');a.capture('about','Linux x64')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            a.wait_for('needle.txt',absent='随包 7-Zip')
            before=a.screen.buffer[20][20].bg
            if mouse:a.menu(True,3,4,'切换主题')
            else:a.key('f11')
            a.capture('theme','other.txt')
            after=a.screen.buffer[20][20].bg
            assert before!=after and json.loads(cfg.read_bytes())['terminal_theme']=='dark'
            if mouse:a.menu(True,3,5,'切换语言')
            else:a.key('f12')
            english=a.capture('language','Commands')
            assert 'needle.txt' in english and 'other.txt' in english
            prefs=json.loads(cfg.read_bytes())
            assert (prefs['terminal_theme'],prefs['language'])==('dark','en')
            (ui.output/'appearance.json').write_text(json.dumps(dict(
                before=before,after=after,theme='dark',language='en',directory='inside')))
            if mouse:
                a.click_text('Options',max_y=2)
                a.click_text('Switch language',max_x=45)
                for menu, action in [('選項', '切換語言'), ('オプション', '言語を切り替え')]:
                    a.wait_for(menu)
                    a.click_text(menu,max_y=2)
                    a.click_text(action,max_x=45)
                a.wait_for('选项')
                a.menu(True,3,5,'切换语言')
            else:a.key('f12','f12','f12','f12')
            a.wait_for('文件')
            assert json.loads(cfg.read_bytes())['language']=='zh-CN'
            a.menu(mouse,3,3,'捕获鼠标');a.wait_for('鼠标已关闭');a.capture('mouse-off','鼠标已关闭')
            if not mouse:
                a.key('ctrl-g');a.wait_for('鼠标已开启');a.capture('mouse-on','鼠标已开启')
            checks=['navigation_commands','mouse_capture','theme','language']
        elif scenario=='131':
            for stage in ('cancel','resume'):
                a.wait_for('payload.bin')
                if mouse:a.click_button('添加')
                else:a.key('f2')
                a.wait_for('payload.zip');a.capture(stage+'-create')
                if mouse:a.click_button('确定')
                else:a.key('enter')
                a.wait_for('任务进度');a.capture(stage+'-running')
                if mouse:a.click_button('暂停')
                else:a.key('left','left','space')
                a.wait_for('已暂停');a.capture(stage+'-paused');front.observe(a.process.pid,stage)
                if mouse:a.click_button('取消任务' if stage=='cancel' else '继续')
                elif stage=='cancel':a.key('right','right','right','space')
                else:a.key('space')
                a.wait_for('添加 · 已取消' if stage=='cancel' else '添加 · 完成',timeout=60);a.capture(stage+'-result')
                if stage=='cancel':front.cancelled()
                else:front.created()
                if mouse:a.click_button('关闭')
                else:a.key('enter')
                a.settle();a.capture(stage+'-return')
            if mouse:a.click_button('测试')
            else:a.key('f7')
            a.wait_for('完整性测试');a.capture('test')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('完整性测试通过');a.capture('tested')
            if mouse:a.click_button('关闭');a.click_button('解压到')
            else:a.key('esc','f6')
            a.wait_for('目的地');a.capture('extract')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('解压到 · 完成');a.capture('extracted');checks=front.delivered()
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            a.settle();a.capture('return','payload')
        elif scenario=='10':
            a.wait_for('good.zip');a.capture('mixed','bad.zip')
            if mouse:
                for file in sorted(cwd.iterdir()):a.click_mark(file.name)
                a.click_button('解压到')
            else:a.key('all','f6')
            a.wait_for('批量解压到');a.capture('preview','批量解压到')
            if mouse:a.click_button('逐包调整…')
            else:a.key(*['tab']*7,'enter')
            a.wait_for('每次确定保存当前项');a.capture('exclude')
            if mouse:a.click_text('处理该压缩包');a.click_button('确定')
            else:a.key('tab','space','tab','enter')
            a.wait_for('5/6 个逻辑包');a.capture('excluded')
            if mouse:a.click_text('后台提交');a.click_button('确定')
            else:a.key(*['shift-tab']*3,'space','tab','tab','enter')
            first,states=mixed_state(1);a.settle();a.capture('queue')
            if states!=['failed','password','completed','password','failed']:raise RuntimeError('混合状态不符',states)
            def good_identity():
                import hashlib
                f=cwd/'good/note.txt';st=f.stat()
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
            if mouse:
                a.click_text('[2] 等待密码');a.wait_for('后台任务详情');a.capture('child');a.click_button('关闭')
                a.click_button('任务管理操作');a.click_button('取消')
            else:a.key('down','down','c')
            verify_mixed(['failed','cancelled','completed','password','failed']);a.wait_for('已取消');a.capture('cancelled')
            if mouse:
                a.click_text('[4] 等待密码');a.wait_for('后台任务详情');a.capture('child-password');a.click_button('关闭')
                a.click_button('任务管理操作');a.click_button('密码')
            else:a.key('home',*['down']*4,'p')
            a.wait_for('后台任务密码');a.capture('password')
            if mouse:a.click(55,a.find('临时显示密码')[1]-1)
            a.paste(secret)
            if mouse:a.click_button('确定')
            else:a.key('enter')
            verify_mixed(['failed','cancelled','completed','completed','failed'])
            import zipfile
            with zipfile.ZipFile(root/'repair.zip','w') as repaired:repaired.writestr('fixed.txt',b'repaired')
            (root/'repair.zip').replace(cwd/'bad.zip');(root/parts[1].name).rename(parts[1])
            a.capture('answered')
            if mouse:
                a.click_button('关闭');a.click_text('任务 F8');a.wait_for('后台任务 · F8')
                a.click_button('任务管理操作');a.click_button('重试')
            else:a.key('esc','f8','home','t')
            a.wait_for('确认重试已变化的任务');a.capture('confirm')
            if any(json.loads(f.read_bytes())['attempt']==2 for f in jobs.glob('*.json')):raise RuntimeError('未经确认即重试')
            if mouse:a.click_button('确认重试')
            else:a.key('tab','enter')
            retry,statuses=mixed_state(2)
            if statuses!=['completed','completed'] or retry['parent']!=first['job_id']:raise RuntimeError('失败重试范围不符',statuses)
            if before!=good_identity() or (cwd/'bad/fixed.txt').read_bytes()!=b'repaired' or (cwd/'set/sample.bin').read_bytes()!=(root/'sample.bin').read_bytes():raise RuntimeError('交付不符')
            if (cwd/'00').exists() or (cwd/'cancel').exists():raise RuntimeError('跳过或取消项产生输出')
            if retry['job_id']==first['job_id'] or any(secret.encode() in f.read_bytes() for f in jobs.rglob('*') if f.is_file()):raise RuntimeError('重试 ID 或口令存储异常')
            if (cwd/'locked'/'note').read_bytes()!=(root/'note').read_bytes():raise RuntimeError('补密后内容不符')
            def token(job_id):return hashlib.sha256(job_id.encode()).hexdigest()
            proof=dict(transitions=transitions,attempts=[first['attempt'],retry['attempt']],retry=statuses,
                       ids=[token(first['job_id']),token(retry['parent']),token(retry['job_id'])],
                       before=before,after=good_identity(),excluded=[(cwd/name).exists() for name in ('00','cancel')],
                       fixed=hashlib.sha256((cwd/'bad/fixed.txt').read_bytes()).hexdigest(),
                       restored=hashlib.sha256((cwd/'set/sample.bin').read_bytes()).hexdigest())
            (ui.output/'mixed-batch.json').write_text(json.dumps(proof))
            checks=['mixed_preview','excluded','cancel_child','answered','confirmed','failed_only','kept_good']
            a.settle();a.capture('completed')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        elif scenario in ('14','15'):
            a.wait_for('good.zip' if scenario=='14' else 'locked.7z')
            if mouse:a.click_button('测试')
            else:a.key('f7')
            a.wait_for('完整性测试');a.capture('test','后台提交')
            if mouse:a.click_text('后台提交');a.click_button('确定')
            else:a.key('shift-tab','space','tab','enter')
            expected='已完成' if scenario=='14' else '等待密码'
            a.wait_for(expected);screen=a.capture('submitted',expected)
            job=re.search(r'任务 ([0-9a-f]{32})',screen)[1]
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            a.menu(mouse,0,8,'退出')
            if a.process.wait(timeout=5)!=0:raise RuntimeError('首次退出失败')
            a.close();a=launch(root);a.wait_for('Taba')
            if mouse:a.click_text('任务 F8')
            else:a.key('f8')
            a.wait_for(job);screen=a.capture('reconnected',expected)
            if '第 1 次' not in screen:raise RuntimeError('尝试号变化')
            if scenario=='15':
                if mouse:
                    a.click_text('[1] 等待密码');a.wait_for('后台任务详情');a.capture('details','子项 #1');a.click_button('关闭')
                    a.click_button('任务管理操作');a.click_button('密码')
                else:a.key('down','enter');a.wait_for('后台任务详情');a.capture('details','子项 #1');a.key('esc','p')
                a.wait_for('后台任务密码')
                if mouse:a.click(55,a.find('临时显示密码')[1]-1)
                a.paste(secret)
                if mouse:a.click_button('确定')
                else:a.key('enter')
                a.wait_for('已完成');a.capture('completed',job)
            checks=['same_job'] if scenario=='14' else ['password_reconnect','child_details','password_completed']
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        elif batch:
            if mouse:a.click_mark('packs');a.click_mark('c.zip');a.click_button('解压到')
            else:a.key('space','down','space','f6')
            a.wait_for('批量解压到');a.capture('initial')
            if mouse:a.fill_field(True,'目的地',destination);a.click_text('递归扫描子目录')
            else:a.key('ctrl-a');a.paste(destination);a.key('tab','tab','tab','tab','space','shift-tab','shift-tab')
            a.wait_for('3/3 个逻辑包');a.capture('recursive')
            choice=2 if proof else int(sys.argv[4][5:] or '4')
            for i,layout in enumerate(['保留相对目录','全部合并到目的地','与原包同目录','每个压缩包单独目录'][:choice]):
                if mouse:
                    a.click_field('目录布局',dx=44);a.click_text(layout,last=True)
                else:
                    a.key('right')
                    if i==3:
                        a.wait_for('智能解压');a.capture('smart','智能解压');a.key('right')
                a.wait_for('3/3 个逻辑包');a.capture('layout'+str(i),layout)
            if mouse:a.click_button('逐包调整…')
            else:a.key(*['shift-tab']*4,'enter')
            a.wait_for('每次确定保存当前项');a.capture('exclude')
            if mouse:a.click_text('处理该压缩包');a.click_button('确定')
            else:a.key('tab','space','tab','enter')
            a.wait_for('2/3 个逻辑包');a.capture('preview')
            if mouse:a.click_button('确定')
            else:a.key('tab','tab','enter')
            a.wait_for('批量处理 · 完成');a.capture('batch-result','完成')
            left,right={1:('out/a/a.txt','out/sub/b/b.txt'),2:('out/a.txt','out/b.txt'),3:('packs/a/a.txt','packs/sub/b/b.txt'),4:('out/a/a.txt','out/b/b.txt')}[choice]
            if proof:
                assert all(f.read_bytes()==v for f,v in originals.items())
                assert {str(f.relative_to(base)):f.read_bytes() for f in base.rglob('*') if f.is_file() and f not in originals and f.suffix!='.zip'}=={'packs/out/a.txt':b'packs/a.zip','packs/out/b.txt':payload}
            else:
                assert {str(p.relative_to(cwd)):p.read_bytes() for p in cwd.rglob('*') if p.is_file() and p.suffix!='.zip'}=={left:b'packs/a.zip',right:b'packs/sub/b.zip'}
            checks=['scan','recursive','exclude','two_outputs','layout_'+str(choice)]
            if proof:
                checks+=['volume_group_once','output_not_scanned']
                (Path(sys.argv[2])/'group.json').write_text(json.dumps(dict(volumes=[f.name for f in volumes],output=destination,sha256=hashlib.sha256((base/'packs/out/b.txt').read_bytes()).hexdigest(),sentinel=hashlib.sha256(sentinel.read_bytes()).hexdigest())))
            if choice==4:checks.append('four_layouts')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        elif scenario in ('77','78'):
            a.wait_for('data.bin')
            if mouse:a.click_mark('data.bin');a.click_button('添加')
            else:a.key('space','f2')
            a.wait_for('添加到新压缩包')
            if mouse:a.click_field('压缩格式',dx=45);a.click_text('RAR',last=True);a.click_text('字典、分卷与密码')
            else:a.key('tab','tab','tab','right','right','tab','tab','enter')
            a.wait_for('分卷大小');a.capture('advanced')
            if mouse:
                if scenario=='78':a.click_field('分卷大小');a.click_text('10 MiB',last=True)
                a.click_field('设置密码');a.paste(secret);a.click_field('确认密码');a.paste(secret)
                if scenario=='78':a.click_field('加密文件名')
            else:
                a.key('tab');a.wait_for('› 分卷大小')
                if scenario=='78':a.key('right')
                a.key('tab','tab','tab');a.wait_for('› 设置密码');a.paste(secret)
                a.key('tab');a.wait_for('› 确认密码');a.paste(secret);a.key('tab','tab')
                if scenario=='78':a.key('space')

            a.capture('options')
            if mouse:a.click_button('确定')
            else:a.key_button('确定')
            a.wait_for('data.rar');a.capture('configured')
            if mouse:a.click_button('确定')
            else:a.key_button('确定')
            a.wait_for('添加 · 完成',timeout=30);a.capture('result')
            verify=runpy.run_path(str(Path(__file__).with_name('rar_readback26.py')))['verify']
            parts=verify(cwd,root/'readback',payload,secret,scenario=='78')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
            a.wait_for(parts[-1].name);a.capture('published');checks=['data_encrypted']
            if scenario=='78':
                if mouse:a.open_row(parts[-1].name)
                else:a.move_to(parts[-1].name);a.key('enter')
                for stage,title,value in [('locked','请输入密码','wrong'),('retry','请重试密码',secret)]:
                    a.wait_for(title);a.capture(stage,title)
                    if mouse:a.click(55,a.find('临时显示密码')[1]-1)
                    a.paste(value)
                    if mouse:a.click_button('确定')
                    else:a.key('enter')
                a.wait_absent('请重试密码');a.wait_for('data.bin');a.capture('unlocked','data.bin')
                checks.extend(['encrypted_names','rar_volumes','wrong_retry'])
        elif create:
            if mouse:
                a.click_mark('left' if roots_rar else 'a.txt');a.click_mark('right' if roots_rar else 'b.txt');a.click_button('添加')
            else:a.key('space','down','space','f2')
            a.wait_for('添加到新压缩包')
            if mouse:
                a.click_field('压缩格式',dx=45);a.capture('choices');a.click_text('RAR',last=True)
            else:a.key('tab','tab','tab','right','right')
            if advanced_rar:
                if mouse:a.click_text('字典、分卷与密码')
                else:a.key('tab','tab','enter')
                a.wait_for('固实压缩');a.capture('advanced')
                if mouse:a.click_field('固实压缩');a.click_field('恢复记录')
                else:a.key(*['tab']*8,'space','tab');a.wait_for('› 恢复记录')
                a.paste('3');a.capture('options')
                if mouse:a.click_button('确定')
                else:a.key_button('确定')
                a.wait_absent('固实压缩（7z、RAR）')
            if level is not None:
                if mouse:a.click_field('压缩等级',dx=45);a.click_text(level_names[level],last=True)
                else:a.key('tab',*['left']*3,*['right']*level)
                a.wait_for(level_names[level])
            a.capture('format','work.rar')
            if mouse:a.click_button('确定')
            else:a.key_button('确定')
            a.wait_for('添加 · 完成');a.capture('result','完成')
            archive=cwd/'work.rar';dest=root/'readback';dest.mkdir()
            rar=shutil.which('rar');assert rar
            for verb in ['t','x']:
                sp.run([rar,verb,'-cfg-','-idq','--',archive],env=env,cwd=dest,check=True,stdin=sp.DEVNULL,capture_output=True,timeout=10)
            if scenario=='create':
                import hashlib
                actual={f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in dest.iterdir()}
                (ui.output/'readback.json').write_text(json.dumps(actual))
            if roots_rar:
                expected={d+'/same.txt':d.encode() for d in ('left','right')}
                if {f.relative_to(dest).as_posix():f.read_bytes() for f in dest.rglob('*') if f.is_file()}!=expected:
                    raise RuntimeError('两目录同名文件交付不符')
            else:
                assert {f.name:f.read_bytes() for f in dest.iterdir()}=={'a.txt':'中文 日本語'.encode(),'b.txt':b'taba'*(65536 if level is not None or advanced_rar else 1)}
            checks=['create','multi_root','test','readback']
            if roots_rar:checks.append('two_directories')
            if advanced_rar:
                detail=sp.run(['rar','lt','-cfg-','--',archive],cwd=dest,check=True,capture_output=True,stdin=sp.DEVNULL,timeout=10).stdout.lower()
                if b'solid' not in detail or b'recovery' not in detail:raise RuntimeError('成品缺少固实或恢复记录')
                checks.extend(['solid','recovery'])
            if level is not None:
                listing=sp.run(['rar','lt','-cfg-','--',archive],cwd=dest,check=True,capture_output=True,stdin=sp.DEVNULL,timeout=10).stdout
                if f'-m{level} '.encode() not in listing:raise RuntimeError('实际 RAR 压缩等级不符',level)
                checks.append(f'level_{level}')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        else:
            screen=settings('auto')
            assert 'RAR 引擎可用' in screen and '自定义' in screen
            path=next(s.strip() for s in next(l for l in screen.splitlines() if 'RAR 引擎可用' in l).split('·') if s.strip().startswith('/'))
            checks=[]
            for label,value,expect in [('explicit',path,'RAR 引擎可用'),('missing','/usr/bin/notrar','RAR 引擎不可用'),('reset','','RAR 引擎可用')]:
                if mouse:
                    row=a.find('RAR 绝对路径',last=True)[1]
                    a.click(50,row)
                    if label!='explicit':a.click_text('清空',min_y=row-1,max_y=row-1)
                else:
                    for _ in range(12):
                        if '› RAR 绝对路' in a.read():break
                        a.key('tab')
                    assert '› RAR 绝对路' in a.read()
                    if label!='explicit':a.key('ctrl-a','back')
                if value:a.paste(value)
                a.capture(label+'-edit')
                if mouse:a.click_button('确定')
                else:a.key('enter')
                a.wait_absent('预设与引擎')
                view=settings(label)
                assert expect in view,label
                if label=='explicit':assert '·  设置' in view
                if label=='reset':assert '·  PATH' in view or '·  系统目录' in view
                checks.append(label)
                if label=='missing':
                    if mouse:a.click_button('取消');a.open_row('source.rar')
                    else:a.key('esc','enter')
                    a.wait_for('record.txt');a.capture('read-disabled')
                    if mouse:a.click_button('解压到')
                    else:a.key('f6')
                    a.wait_for('目的地');a.capture('read-target')
                    if mouse:a.click_button('确定')
                    else:a.key('enter')
                    a.wait_for('完成');a.capture('read-result')
                    assert (cwd/'source/record.txt').read_bytes()==b'RAR read check'
                    if mouse:a.click_button('关闭');a.click(10,4)
                    else:a.key('esc','back')
                    a.wait_for('source.rar');a.settle()
                    if mouse:a.click_mark('source.rar');a.click_mark('verify');a.click_button('添加')
                    else:a.mark_by_name('verify');a.key('f2')
                    a.wait_for('添加到新压缩包')
                    if mouse:a.click_field('压缩格式',dx=45);a.click_text('RAR',last=True)
                    else:a.key('tab','tab','tab','right','right')
                    a.wait_for('RAR 引擎不可用');a.capture('retained','verify.rar')
                    if mouse:a.click_button('确定')
                    else:a.key_button('确定')
                    a.wait_for('详情 F1');a.capture('refused','verify.rar')
                    if mouse:a.click_text('详情 F1')
                    else:a.key('f1')
                    a.wait_for('错误详情');a.capture('error-details','指定路径不可用')
                    if mouse:a.click_button('关闭')
                    else:a.key('esc')
                    a.wait_for('添加到新压缩包');a.capture('after-error','verify.rar')
                    for page in ['retained','refused','after-error']:
                        summary=''.join((ui.output/f'engine-{ui.mode}-{page}.txt').read_text().split())
                        if any(t not in summary for t in ('1个来源verify','文件名verify.rar','压缩格式‹RAR›')):raise RuntimeError('创建表单发生改变')
                    if (cwd/'verify.rar').exists() or (cwd/'verify').read_bytes()!=b'create check':raise RuntimeError('拒绝后文件改变')
                    if mouse:a.click_button('取消')
                    else:a.key('esc')
                    assert 'RAR 引擎不可用' in settings('recheck')
                    checks+=['automatic','rechecked','read_disabled','form_retained']
            if mouse:a.click_button('取消')
            else:a.key('esc')
            a.menu(mouse,4,0,'按键与帮助')
            a.capture('help','帮助')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        if scenario!='102' or not mouse:
            a.menu(mouse,0,8,'退出')
            assert a.process.wait(timeout=5)==0
        if scenario=='161' and termios.tcgetattr(a.fd)!=a.initial_termios:raise RuntimeError('再次退出后终端属性未恢复')
        assert a.counts['keys' if mouse else 'mouse']==0
        print(json.dumps(dict(checks=checks,elf=ui.digest(ui.exe),elapsed=time.monotonic()-start,**a.counts)))
    finally:a.close()
