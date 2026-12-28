"""发行包真实 PTY：只使用 Classic 控件更改引擎设置。"""
import importlib.util
import json
import shutil
import subprocess as sp
from pathlib import Path
import sys
import tempfile
import zipfile
import time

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
with tempfile.TemporaryDirectory(prefix='engine-ui-') as tmp:
    root=Path(tmp);cwd=root/'work';cwd.mkdir();(root/'run').mkdir()
    create=len(sys.argv)>4 and sys.argv[4]=='create'
    batch=len(sys.argv)>4 and sys.argv[4].startswith('batch')
    if batch:
        (cwd/'packs/sub').mkdir(parents=True)
        for loc in ['packs/a.zip','packs/sub/b.zip','c.zip']:
            with zipfile.ZipFile(cwd/loc,'w') as z:z.writestr(Path(loc).stem+'.txt',loc.encode())
    if create:
        (cwd/'a.txt').write_text('中文 日本語');(cwd/'b.txt').write_bytes(b'taba')
    env=ui.base_env(root);env.pop('TABA_RAR',None)
    a=ui.Terminal(cwd,120,38,env=env,prefix='engine-'+ui.mode,root=root)
    def settings(name):
        a.menu(mouse,3,0,'设置…')
        a.wait_for('预设与引擎')
        return a.capture(name)
    try:
        a.wait_for('Taba')
        if batch:
            if mouse:a.click_mark('packs');a.click_mark('c.zip');a.click_button('解压到')
            else:a.key('space','down','space','f6')
            a.wait_for('批量解压到');a.capture('initial')
            if mouse:a.fill_field(True,'目的地','out');a.click_text('递归扫描子目录')
            else:a.key('ctrl-a');a.paste('out');a.key('tab','tab','tab','tab','space','shift-tab','shift-tab')
            a.wait_for('3/3 个逻辑包');a.capture('recursive')
            choice=int(sys.argv[4][5:] or '4')
            for i,layout in enumerate(['保留相对目录','全部合并到目的地','与原包同目录','每个压缩包单独目录'][:choice]):
                if mouse:
                    a.click_field('目录布局',dx=44);a.click_text(layout,last=True)
                else:a.key('right')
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
            assert {str(p.relative_to(cwd)):p.read_bytes() for p in cwd.rglob('*') if p.is_file() and p.suffix!='.zip'}=={left:b'packs/a.zip',right:b'packs/sub/b.zip'}
            checks=['scan','recursive','exclude','two_outputs','layout_'+str(choice)]
            if choice==4:checks.append('four_layouts')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        elif create:
            if mouse:
                a.click_mark('a.txt');a.click_mark('b.txt');a.click_button('添加')
            else:a.key('space','down','space','f2')
            a.wait_for('添加到新压缩包')
            if mouse:
                a.click_field('压缩格式',dx=45);a.capture('choices');a.click_text('RAR',last=True)
            else:a.key('tab','tab','tab','right','right',*['tab']*5)
            a.capture('format','work.rar')
            if mouse:a.click_button('确定')
            else:a.key('enter')
            a.wait_for('添加 · 完成');a.capture('result','完成')
            archive=cwd/'work.rar';dest=root/'readback';dest.mkdir()
            rar=shutil.which('rar');assert rar
            for verb in ['t','x']:
                sp.run([rar,verb,'-cfg-','-idq','--',archive],env=env,cwd=dest,check=True,stdin=sp.DEVNULL,capture_output=True,timeout=10)
            assert {f.name:f.read_bytes() for f in dest.iterdir()}=={'a.txt':'中文 日本語'.encode(),'b.txt':b'taba'}
            checks=['create','multi_root','test','readback']
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        else:
            screen=settings('auto')
            assert 'RAR 引擎可用' in screen and '自定义' in screen
            path=next(s.strip() for s in next(l for l in screen.splitlines() if 'RAR 引擎可用' in l).split('·') if s.strip().startswith('/'))
            checks=[]
            for label,value,expect in [('explicit',path,'RAR 引擎可用'),('missing',str(root/'missing'),'RAR 引擎不可用'),('reset','','RAR 引擎可用')]:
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
            if mouse:a.click_button('取消')
            else:a.key('esc')
            a.menu(mouse,4,0,'按键与帮助')
            a.capture('help','帮助')
            if mouse:a.click_button('关闭')
            else:a.key('esc')
        a.menu(mouse,0,8,'退出')
        assert a.process.wait(timeout=5)==0
        assert a.counts['keys' if mouse else 'mouse']==0
        print(json.dumps(dict(checks=checks,elf=ui.digest(ui.exe),elapsed=time.monotonic()-start,**a.counts)))
    finally:a.close()
