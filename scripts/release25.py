"""校验发行包和实际程序；只能把本地生成的 Taba 发行包传给此脚本。"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile
import time

base=Path(__file__).resolve().parents[1]
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--out',type=Path)
parser.add_argument('--package',choices=['full','terminal'],default='full')
parser.add_argument('--suite',choices=['all','core','ui','mixed'],default='all')
parser.add_argument('--route',choices=['gui-mouse','gui-keys','tui-mouse','tui-keys'])
parser.add_argument('--scenario',choices=[str(i) for i in range(1,17)],type=lambda v:str(int(v)))
parser.add_argument('--phase26',action='store_true')
args=parser.parse_args()
if args.package=='terminal':
    if (args.route or '').startswith('gui'):parser.error('终端包没有桌面模式')
    dist=Path(os.environ.get('TABA_DIST_DIR',base/'dist'))
    if dist.name!='headless':os.environ['TABA_DIST_DIR']=str(dist/'headless')
interfaces=('tui','gui') if args.package=='full' else ('tui',)
if args.suite=='mixed' and (not args.phase26 or args.route or args.scenario):parser.error('混合输入使用单独的 Phase 2.6 专项入口')
if not __debug__:parser.error('验收禁止使用 Python 优化模式')
if args.phase26 and args.suite!='core':
    for module in ['pyte','Xlib']:
        if module=='Xlib' and ('gui' not in interfaces or (args.route or '').startswith('tui')):continue
        if sp.run([sys.executable,'-I','-c','import '+module],capture_output=True).returncode:print('缺少界面依赖：',module,file=sys.stderr)
    if 'gui' in interfaces and not (args.route or '').startswith('tui'):
        tools=['magick','Xwayland']
        if args.scenario in (None,'1','2','3','4','5','6','7','8','11','13','14','16'):
            tools.append('tesseract')
            if shutil.which('tesseract'):
                installed=sp.run(['tesseract','--list-langs'],capture_output=True,text=True).stdout.splitlines()
                for lang in (['eng','chi_sim'] if args.scenario in (None,'1','2','3','5','6','7','8','11','13','14','16') else ['eng']):
                    if lang not in installed:print('缺少 Tesseract 语言包',lang,file=sys.stderr)
        for tool in tools:
            if not shutil.which(tool):print('缺少界面工具',tool,file=sys.stderr)
    print('各路线执行器见预检清单，未完成的子断言不计通过。',file=sys.stderr)
os.umask(0o077)
work=Path(tempfile.mkdtemp(prefix='验收 部署.',dir=base/'target'))
out=(args.out or work/'evidence').resolve()
out.mkdir(exist_ok=True,parents=True)
if any(out.iterdir()):parser.error('证据目录必须为空，以免覆盖既有复验结果')
print('证据：',out,flush=True)
if os.environ.get('TABA_VIRTUAL_KWIN')=='1':(out/'virtual-kwin').write_text('虚拟 KWin + Xwayland/XTest，不是人工输入。\n')
env={k:v for k,v in os.environ.items() if k not in ('DISPLAY','WAYLAND_DISPLAY','TABA_RAR')}
results=[]
ui_processes=[]
def sha(path):return hashlib.file_digest(path.open('rb'),'sha256').hexdigest()
def verify_full(kind):
    def exercise(label,script,*params,timeout=300,ui=False):
        log=work/(label+'.log')
        path=out/(label+'.json')
        start=time.monotonic()
        with log.open('wb') as f:
            try:
                p=sp.run([sys.executable,'-I',base/'scripts'/script,*params],cwd=base,env=None if ui else env,timeout=timeout,stdout=f,stderr=sp.STDOUT)
                code=p.returncode
            except sp.TimeoutExpired:code=124
        if code==0 and not ui:
            try:data=json.loads(log.read_bytes())
            except ValueError:data={};code=1
            data['elf']=sha(exe);data['package_sha256']=digest
            path.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n')
        results.append(dict(label=label,exit=code,seconds=round(time.monotonic()-start,3),package_sha256=digest,elf=sha(exe)))
        print(label,code,'日志：',log,flush=True)
        (out/('runs.json' if args.suite!='ui' else 'ui-runs.json')).write_text(json.dumps(results,indent=2)+'\n')

    name=sp.check_output([sys.executable,'-I',base/'scripts/distribution.py','--stem',kind],text=True).strip()
    package=Path(os.environ.get('TABA_DIST_DIR',base/'dist'))/(name+'.tar.gz')
    digest=sha(package)
    assert Path(str(package)+'.sha256').read_text().split()==[digest,package.name]
    dest=work/kind;dest.mkdir()
    with tarfile.open(package) as tf:
        for m in tf:
            assert m.name.split('/')[0]==name and (m.isdir() or m.isfile())
            assert Path(m.name).name.lower() not in ('rar','rarreg.key','settings.json','jobs-v1','rar.key')
        tf.extractall(dest,filter='data')
    app=dest/name;exe=app/'taba'
    expected={'engine','taba','README.md','third-party'}
    if 'gui' in interfaces:
        expected.add('docs')
        guides={'integration','appearance','manual','container-formats','recovery','preview','linux','parity'}
        files={Path(f'{guide}.md') for guide in guides}
        files.update(p.relative_to(base/'docs') for p in (base/'docs/assets').rglob('*') if p.is_file())
        assert {p.relative_to(app/'docs') for p in (app/'docs').rglob('*') if p.is_file()}==files
        for relative in files:
            assert sha(app/'docs'/relative)==sha(base/'docs'/relative),relative
    assert set(p.name for p in app.iterdir())==expected
    gui_flag=['--has-gui'] if 'gui' in interfaces else []
    files={}
    for p in app.rglob('*'):
        if p.is_file():
            assert os.fsencode(Path.home())+b'/' not in p.read_bytes(),p.name
            files[str(p.relative_to(app))]=sha(p)
        p.chmod(p.stat().st_mode&0o555)
    app.chmod(0o555)
    (out/(kind+'-files.json')).write_text(json.dumps({'package':package.name,'sha256':digest,'files':files},ensure_ascii=False,indent=2)+'\n')
    if args.suite=='mixed':
        for ui in interfaces:
            binary=exe
            folder=out/kind/ui
            folder.mkdir(parents=True)
            script='gui_engine25.py' if ui=='gui' else 'mixed26.py'
            start=time.monotonic()
            try:
                proc=sp.run([sys.executable,'-I',base/'scripts'/script,binary,folder,'mixed','driver'],capture_output=True,timeout=120)
                (work/f'{kind}-{ui}-mixed.log').write_bytes(proc.stderr)
                data=json.loads(proc.stdout) if proc.returncode==0 else {}
                ok=(data.get('elf')==sha(binary) and data.get('keys',0)>0 and data.get('mouse',0)>0 and data.get('checks',{}).get('content_match') is True)
                code=proc.returncode or int(not ok)
            except (sp.TimeoutExpired,ValueError):code=1;data={}
            row=dict(label=kind+'-'+ui+'-mixed',exit=code,seconds=round(time.monotonic()-start,3),package_sha256=digest,elf=sha(binary),result=data)
            results.append(row)
            (folder/'run.json').write_text(json.dumps(row,indent=2))
            (out/'mixed.json').write_text(json.dumps(results,indent=2))
        return
    if args.suite!='ui':
        env['TABA_REQUIRE_RAR']='1'
        exercise(kind+'-cli','verify_linux.py',exe)
        exercise(kind+'-cases','verify_cases.py',exe)
        if args.phase26:
            exercise(kind+'-space','space26.py',exe)
            exercise(kind+'-cross','cross26.py',exe)
        for label,script in [('worker','verify_worker.py'),('rar-pause','rar_pause_linux.py'),('rar-faults','rar_faults_linux.py'),('ssh','ssh_linux.py')]:
            exercise(label,script,exe)
    if args.suite!='core':
        uiargs=['--package-sha',digest] if args.phase26 else []
        if args.route:uiargs+=['--route',args.route]
        if args.scenario:uiargs+=['--scenario',args.scenario]
        if args.phase26:
            for ui in interfaces:
                if args.route and not args.route.startswith(ui):continue
                label=kind+'-'+ui
                with (work/(label+'.log')).open('wb') as log:
                    proc=sp.Popen([sys.executable,'-I',base/'scripts/routes25.py',app,out/kind,'--only',ui,*gui_flag,*uiargs],stdout=log,stderr=sp.STDOUT)
                ui_processes.append((proc,dict(label=label,package_sha256=digest,elf=sha(exe)),time.monotonic()))
        else:exercise(kind+'-ui','routes25.py',app,out/kind,*uiargs,*gui_flag,timeout=3600,ui=True)
verify_full(args.package)
for proc,row,start in ui_processes:
    row['exit']=proc.wait();row['seconds']=round(time.monotonic()-start,3)
    results.append(row)
    (out/('runs.json' if args.suite!='ui' else 'ui-runs.json')).write_text(json.dumps(results,indent=2)+'\n')
if args.phase26 and args.suite in ('all','ui') and args.scenario in (None,'2'):
    mixed=sp.run([sys.executable,'-I',__file__,'--phase26','--suite','mixed',
                  '--package',args.package,'--out',out/'mixed'])
    results.append(dict(label='mixed',exit=mixed.returncode))
if args.suite not in ('core','mixed'):
    audit=sp.run([sys.executable,'-I',base/'scripts/matrix25.py',out,'--package',args.package]+(['--phase26'] if args.phase26 else []))
    if args.phase26 and args.scenario:
        if not (out/'matrix.json').exists():sys.exit(1)
        cells=json.loads((out/'matrix.json').read_text())['cells']
        columns={args.package+'/'+route for ui in interfaces for route in (ui+'-mouse',ui+'-keys')
                 if not args.route or args.route==route}
        chosen=[cell for cell in cells if cell['column'] in columns and cell['id']==int(args.scenario)]
        if len(chosen)!=len(columns) or {c['column'] for c in chosen}!=columns:sys.exit(1)
        print('仅所选场景：',[(c['column'],c['id'],c['status']) for c in chosen])
        sys.exit(0 if chosen and all(c['status']=='通过' for c in chosen) and not any(r['exit'] for r in results) else 1)
    if audit.returncode:sys.exit(audit.returncode)
if any(r['exit'] for r in results):sys.exit(1)
