"""用实际 ELF 和独立临时 XDG 空间复验；证据不含口令和临时路径。"""
import hashlib
import json
import os
from pathlib import Path
import random
import secrets
import shutil
import subprocess as sp
import sys
import tempfile
import time
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)
fixture = Path(__file__).resolve().parents[1]/'crates/taba-core/tests/data/打印机驱动.zip'
secret = (' '+secrets.token_hex(15)+' ').encode()
checks = []
os.umask(0o077)

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def call(*args, codes=(0,), password=False, override=None):
    p = sp.run([exe,*args,'--json'],cwd=root,env=env | (override or {}),input=secret+b'\n' if password else b'',capture_output=True,timeout=90)
    assert secret not in p.stdout+p.stderr, '口令泄漏'
    response=json.loads(p.stdout)
    assert response['schema_version']==1
    error=response.get('error') or {}
    checks.append([args[0],p.returncode,response['status'],error.get('code')])
    if p.returncode not in codes:
        raise RuntimeError((len(checks), checks[-1],error.get('message')))
    return response['data']

def wait(job, status='completed', code=0):
    result=call('jobs','wait',job,'--timeout','60',codes=(code,))
    assert result['status']==status, (result['status'],[(r['status'],r['error']) for r in result['children']])
    return result['children']

with tempfile.TemporaryDirectory(prefix='taba-p2-') as tmp:
    root=Path(tmp)
    env={**os.environ,'HOME':tmp,'XDG_CONFIG_HOME':tmp+'/config','XDG_STATE_HOME':tmp+'/state','XDG_CACHE_HOME':tmp+'/cache','XDG_RUNTIME_DIR':tmp+'/run'}
    (root/'run').mkdir()
    engine=call('engines')
    assert engine['seven_zip']['installed']
    missing={'TABA_RAR':str(root/'absent')}
    assert not call('engines',override=missing)['rar']['available']
    shutil.copyfile(fixture,root/'a.zip')
    call('list','a.zip',override=missing)
    runtime = root / 'run'
    runtime.chmod(0o755)
    assert call('test','a.zip')['verified']
    assert call('edit','list')['copies'] == []
    assert not any(runtime.iterdir()) and not (root/'state').exists()
    bad_state = root / 'wrong-state'
    bad_state.symlink_to(runtime)
    invalid = {'XDG_STATE_HOME': str(bad_state)}
    call('list','a.zip',override=invalid)
    call('edit','list',codes=(1,),override=invalid)
    call('extract','a.zip','--dest','blocked',codes=(1,),override=invalid)
    assert not (root/'blocked').exists() and not any(runtime.iterdir())
    bad_state.unlink()
    runtime.chmod(0o700)
    call('extract','a.zip','--base','Drivers/x64','--entry','打印机.inf','--entry','打印机.cat','--dest','selected')
    with zipfile.ZipFile(fixture) as z:
        assert {p.name:p.read_bytes() for p in (root/'selected').iterdir()}=={n:z.read('Drivers/x64/'+n) for n in ['打印机.inf','打印机.cat']}
    sample=root/'素材'
    (sample/'空目录').mkdir(parents=True)
    (sample/'零').touch()
    (sample/'readme.txt').write_text('中文 日本語\n'*1024)
    (sample/'噪声').write_bytes(random.Random(42).randbytes(3*1024*1024))
    (root/'说明.txt').write_text('示例')
    sha={str(p.relative_to(root)):digest(p) for p in sample.rglob('*') if p.is_file()}
    call('create','b.7z','素材','--format','7z')
    call('test','b.7z')
    call('create','encrypted.7z','素材','--volume-size','1MiB','--password-stdin','--encrypt-names',password=True)
    job=call('test','encrypted.7z.002','--background')['job_id']
    req=wait(job,'password',4)[0]['request_id']
    call('jobs','password',job,'--request',req,'--password-stdin',password=True)
    call('jobs','password',job,'--request',req,'--password-stdin',password=True,codes=(3,))
    wait(job)
    call('create','plain.zip','说明.txt','--password-stdin',password=True)
    call('test','plain.zip','--password-stdin',password=True)
    (root/'bad.zip').write_bytes(b'not-a-zip')
    paths=['a.zip','b.7z','bad.zip']
    volumes=[]
    assert not call('engines',override={'TABA_RAR':'./rar'})['rar']['available']
    assert not call('engines',override={'TABA_RAR':'/usr/bin/false'})['rar']['available']
    if os.getenv('TABA_REQUIRE_RAR')=='1':assert engine['rar']['available'],engine['rar']
    if engine['rar']['available']:
        actual=engine['rar']
        assert actual['version'] and actual['source'] and not actual['official']
        assert call('engines',override={'TABA_RAR':actual['path']})['rar']['source']=='TABA_RAR'
        other=root/'其他父目录'
        other.mkdir()
        named=other/'@ -中文 日本語.txt'
        named.write_bytes(b'taba')
        for level in ['store','fastest','fast','normal','good','max']:
            archive=level+'.rar'
            call('create',archive,'素材/空目录',named,'--level',level)
            sp.run([actual['path'],'t','-cfg-','-idq','--',archive],cwd=root,env={'HOME':tmp,'LC_ALL':'C.UTF-8'},check=True,timeout=20,stdin=sp.DEVNULL,capture_output=True)
            call('extract',archive,'--dest',level)
            assert (root/level/'空目录').is_dir() and (root/level/named.name).read_bytes()==b'taba'
            assert len(list((root/level).iterdir()))==2
        call('create','single.rar','素材','--format','rar','--level','normal')
        call('test','single.rar',override=missing)
        call('create','content.rar','说明.txt','--password-stdin',password=True)
        call('test','content.rar','--password-stdin',password=True)
        job=call('create','set.rar','素材','说明.txt','--volume-size','1MiB','--solid','--recovery-percent','3','--password-stdin','--encrypt-names','--background',password=True)['job_id']
        wait(job)
        volumes=sorted(root.glob('set.part*.rar'))
        assert len(volumes)>=3 and all(p.stat().st_size==1048576 for p in volumes[:-1])
        call('list',volumes[1],codes=(1,))
        call('test',volumes[0],'--password-stdin',password=True)
        call('extract',volumes[1],'--base','素材','--entry','readme.txt','--dest','only','--password-stdin',password=True)
        assert digest(root/'only/readme.txt')==sha['素材/readme.txt']
        paths.extend(['single.rar',volumes[0],volumes[1]])
    args=['batch','extract',*paths,'--dest','unpacked','--layout','per-archive','--on-conflict','rename','--password-stdin']
    preview=call(*args,'--dry-run',password=True)
    assert preview['count']==len(paths)-bool(volumes) and not (root/'unpacked').exists()
    job=call(*args,'--background','--request-id','batch-example',password=True)['job_id']
    assert job==call(*args,'--background','--request-id','batch-example',password=True)['job_id']
    rows=wait(job,'partial',4)
    assert sum(i['status']=='failed' for i in rows)==1,[(i['status'],i['error']) for i in rows]
    for name in ['b']+(['single','set'] if volumes else []):
        for path,expected in sha.items():assert digest(root/'unpacked'/name/path)==expected
        assert (root/'unpacked'/name/'素材/空目录').is_dir()
    good=root/'unpacked/b/素材/readme.txt'
    def unchanged(p):return (p.stat().st_ino,p.stat().st_mtime_ns,digest(p))
    before=unchanged(good)
    shutil.copyfile(fixture,root/'bad.zip')
    call('jobs','retry',job,'--failed-only',codes=(3,))
    retry=call('jobs','retry',job,'--failed-only','--confirm-changed')
    assert retry['parent']==job and len(wait(retry['job_id']))==1
    assert (root/'unpacked/bad/Drivers/x64/打印机.cat').exists()
    assert unchanged(good)==before
    for n,name in enumerate(['old','independent','old']):
        with zipfile.ZipFile(root/f'm{n}.zip','w') as z:z.writestr(name,str(n))
    merge=root/'merge';merge.mkdir();(merge/'old').write_bytes(b'protected')
    mixed=call('batch','extract','m0.zip','m1.zip','m2.zip','--layout','merge','--dest','merge','--on-conflict','ask','--background')['job_id']
    deadline=time.monotonic()+12
    while not (merge/'independent').exists():
        assert time.monotonic()<deadline,'同一目标内无重叠输出被阻塞'
        time.sleep(.05)
    assert (merge/'independent').read_bytes()==b'1' and (merge/'old').read_bytes()==b'protected'
    rows=call('jobs','show',mixed)['children']
    assert rows[0]['status']=='conflict' and rows[2]['status']=='queued'
    call('jobs','cancel',mixed)
    assert call('jobs','wait',mixed,'--timeout','20',codes=(4,130))['status'] in ['partial','cancelled']
    args=['extract','a.zip','--base','Drivers/x64','--entry','打印机.inf','--dest','selected','--on-conflict','ask','--background']
    job=call(*args)['job_id']
    req=wait(job,'conflict',4)[0]['request_id']
    call('jobs','resolve',job,'--request',req,'--action','rename')
    wait(job)
    assert len(list((root/'selected').iterdir()))==3
    job=call(*args)['job_id']
    wait(job,'conflict',4)
    call('jobs','cancel',job)
    wait(job,'cancelled',130)
    for path,expected in sha.items():assert digest(root/path)==expected
    for path in (root/'state').rglob('*'):
        if path.is_file():assert secret not in path.read_bytes() and path.stat().st_mode&0o077==0
    print(json.dumps({'rar':engine['rar'],'elf':digest(exe),'seed':42,'input':sha,'rar_volumes':[p.stat().st_size for p in volumes],'checks':checks,'state_secret_scan':'clean'},ensure_ascii=False,indent=2))
