"""校验发行包和实际程序；只能把本地生成的 Taba 发行包传给此脚本。"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess as sp
import sys
import tarfile
import tempfile
import time

base=Path(__file__).resolve().parents[1]
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--out',type=Path)
parser.add_argument('--package',choices=['full','terminal','both'],default='both')
parser.add_argument('--suite',choices=['all','core','ui'],default='all')
parser.add_argument('--route')
parser.add_argument('--scenario')
args=parser.parse_args()
os.umask(0o077)
work=Path(tempfile.mkdtemp(prefix='验收 部署.',dir=base/'target'))
out=(args.out or work/'evidence').resolve()
out.mkdir(exist_ok=True,parents=True)
if any(out.iterdir()):parser.error('证据目录必须为空，以免覆盖既有复验结果')
print('证据：',out,flush=True)
env={k:v for k,v in os.environ.items() if k not in ('DISPLAY','WAYLAND_DISPLAY','TABA_RAR')}
results=[]
def sha(path):return hashlib.file_digest(path.open('rb'),'sha256').hexdigest()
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
        data=json.loads(log.read_bytes());data['elf']=sha(exe);data['package_sha256']=digest
        path.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n')
    results.append(dict(label=label,exit=code,seconds=round(time.monotonic()-start,3),package_sha256=digest,elf=sha(exe)))
    print(label,code,'日志：',log,flush=True)
    (out/('runs.json' if args.suite!='ui' else 'ui-runs.json')).write_text(json.dumps(results,indent=2)+'\n')

for kind in ('full','terminal'):
    if args.package not in ('both',kind):continue
    name=f'Taba-Phase2.5-linux-{platform.machine()}'+('-terminal' if kind=='terminal' else '')
    package=base/'dist'/(name+'.tar.gz')
    digest=sha(package)
    assert Path(str(package)+'.sha256').read_text().split()==[digest,package.name]
    dest=work/kind;dest.mkdir()
    with tarfile.open(package) as tf:
        for m in tf:
            assert m.name.split('/')[0]==name and (m.isdir() or m.isfile())
            assert Path(m.name).name.lower() not in ('rar','rarreg.key','settings.json','jobs-v1','rar.key')
        tf.extractall(dest,filter='data')
    app=dest/name;exe=app/'taba'
    assert (app/'taba-desktop').exists()==(kind=='full')
    assert set(p.name for p in app.iterdir())=={'engine','taba','README.md','third-party'}|({'taba-desktop'} if kind=='full' else set())
    files={}
    for p in app.rglob('*'):
        if p.is_file():
            assert os.fsencode(Path.home())+b'/' not in p.read_bytes(),p.name
            files[str(p.relative_to(app))]=sha(p)
        p.chmod(p.stat().st_mode&0o555)
    app.chmod(0o555)
    (out/(kind+'-files.json')).write_text(json.dumps({'package':package.name,'sha256':digest,'files':files},ensure_ascii=False,indent=2)+'\n')
    if args.suite!='ui':
        env['TABA_REQUIRE_RAR']='1'
        exercise(kind+'-cli','verify_linux.py',exe)
        exercise(kind+'-cases','verify_cases.py',exe)
        if kind=='full':
            for label,script in [('worker','verify_worker.py'),('rar-pause','rar_pause_linux.py'),('rar-faults','rar_faults_linux.py'),('ssh','ssh_linux.py')]:
                exercise(label,script,exe)
    if args.suite!='core':
        uiargs=[]
        if args.route:uiargs+=['--route',args.route]
        if args.scenario:uiargs+=['--scenario',args.scenario]
        exercise(kind+'-ui','routes25.py',app,out/kind,*uiargs,timeout=3600,ui=True)
if args.suite!='core':
    audit=sp.run([sys.executable,'-I',base/'scripts/matrix25.py',out])
    if audit.returncode:sys.exit(audit.returncode)
if any(r['exit'] for r in results):sys.exit(1)
