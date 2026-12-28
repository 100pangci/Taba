"""针对本次独立临时树做大选区、跨设备缓存及并发换名复验。"""
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import sys
from tempfile import TemporaryDirectory
import time

exe=Path(sys.argv[1]).resolve(strict=True)
os.umask(0o077)
report={'elf':hashlib.sha256(exe.read_bytes()).hexdigest()}
with TemporaryDirectory(prefix='taba-fault-') as tmp:
    root=Path(tmp)
    env=dict(os.environ,HOME=tmp,XDG_STATE_HOME=tmp+'/state',XDG_RUNTIME_DIR=tmp+'/run',XDG_CONFIG_HOME=tmp+'/config',XDG_CACHE_HOME=tmp+'/cache')
    (root/'run').mkdir()
    def run(*args,fail=False):
        p=sp.run([exe,*args,'--json'],env=env,cwd=root,capture_output=True,timeout=180)
        obj=json.loads(p.stdout)
        assert (p.returncode!=0)==fail,obj.get('error')
        return obj['error']['code'] if fail else obj['data']
    names=root/'names';names.mkdir()
    count=os.sysconf('SC_ARG_MAX')//202+1
    assert count<50000
    for i in range(count):
        (names/(str(i).zfill(6)+'a'*196)).write_bytes(i.to_bytes(4))
    run('create','large.rar','names','--level','store')
    run('extract','large.rar','--dest','readback')
    tree=root/'readback/names'
    assert len(list(tree.iterdir()))==count
    assert all((tree/p.name).read_bytes()==p.read_bytes() for p in names.iterdir())
    report['over_argv_count']=count
    source=root/'sample';source.write_bytes(os.urandom(16*1024*1024))
    digest=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
    expected=digest(source)
    with TemporaryDirectory(dir='/dev/shm',prefix='taba-cache-') as cache:
        assert Path(cache).stat().st_dev!=root.stat().st_dev
        run('create','cross.rar','sample','--cache-dir',cache,'--volume-size','2MiB','--level','store','--recovery-percent','3')
        assert not list(Path(cache).iterdir())
        parts=sorted(root.glob('cross.part*.rar'))
        assert len(parts)>2 and all(p.stat().st_size==2**21 for p in parts[:-1])
        run('extract',parts[1],'--dest','cross')
        assert digest(root/'cross/sample')==expected
        report['cross_bytes']=[p.stat().st_size for p in parts]
        for i,p in enumerate(parts):p.rename(root/f'CrOSS.PaRt{i+1:03}.RaR')
        run('test','CrOSS.PaRt002.RaR')
        report['case_padding']=True
        for i in [1,2,len(parts)]:
            p=root/f'CrOSS.PaRt{i:03}.RaR';save=root/'saved';p.rename(save)
            if i in (1,2):
                preview=run('batch','test',*sorted(root.glob('CrOSS*.RaR')),'--dry-run')
                assert preview['count']==1
            code=run('test','CrOSS.PaRt003.RaR',fail=True)
            assert code=='missing_volume',code
            save.rename(p)
        run('test','CrOSS.PaRt001.RaR')
        report['missing_restored']=True
    for kind in ['parent','source','collision']:
        dest=root/kind;dest.mkdir();out=dest/'test.rar'
        child=sp.Popen([exe,'create',out,source,'--level','max','--json'],env=env,cwd=root,stdout=sp.PIPE,stderr=sp.PIPE)
        try:
            deadline=time.monotonic()+20
            while not any(dest.glob('.taba-*/taba.rar')):
                assert child.poll() is None and time.monotonic()<deadline,kind
                time.sleep(.002)
            if kind=='parent':
                dest.rename(root/'moved');dest.mkdir();(dest/'keep').write_bytes(b'protected')
            elif kind=='source':
                source.rename(root/'original');source.write_bytes(b'changed')
            else:out.write_bytes(b'old')
            stdout,_=child.communicate(timeout=40)
            code=json.loads(stdout)['error']['code'];assert child.returncode!=0 and code in ('changed','conflict','not_found','unsafe_path','io'),code
            if kind=='parent':assert [p.name for p in dest.iterdir()]==['keep'] and (dest/'keep').read_bytes()==b'protected' and not (root/'moved/test.rar').exists()
            if kind=='source':
                assert not out.exists() and source.read_bytes()==b'changed'
                source.rename(root/'substitute');(root/'original').rename(source)
            if kind=='collision':assert out.read_bytes()==b'old'
            report[kind]=code
        finally:
            if child.poll() is None:child.kill();child.wait()
    assert digest(source)==expected
    print(json.dumps(report))
