"""仅跟踪本次隔离任务的工作进程及其直接子进程。"""
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import sys
import tempfile
import time

exe=Path(sys.argv[1]).resolve(strict=True)
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix='taba-pause-') as tmp:
    root=Path(tmp)
    env=dict(os.environ,HOME=tmp,XDG_STATE_HOME=tmp+'/state',XDG_RUNTIME_DIR=tmp+'/run',XDG_CONFIG_HOME=tmp+'/config',XDG_CACHE_HOME=tmp+'/cache')
    (root/'run').mkdir()
    secret=secrets.token_hex(16).encode()
    def cli(*args):
        p=subprocess.run([exe,*args,'--json'],cwd=root,env=env,input=secret+b'\n' if '--password-stdin' in args else b'',timeout=30,capture_output=True)
        assert secret not in p.stdout+p.stderr
        assert p.returncode==0,(args[0],p.returncode)
        return json.loads(p.stdout)['data']
    def wait_for(fn):
        deadline=time.monotonic()+30
        while time.monotonic()<deadline:
            value=fn()
            if value:return value
            time.sleep(.025)
        raise TimeoutError(fn.__name__)
    rar=Path(cli('engines')['rar']['path'])
    (root/'data').write_bytes(os.urandom(96*1024*1024))
    job=cli('create','pause.rar','data','--level','max','--volume-size','2MiB','--background','--password-stdin','--encrypt-names')['job_id']
    with socket.socket(socket.AF_UNIX) as sock:
        sock.connect(str(next((root/'run/taba').glob('*.sock'))))
        pid,uid,_=struct.unpack('3i',sock.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,12))
        assert uid==os.getuid() and Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')[:2]==[bytes(exe),b'__worker']
    def child():
        for path in Path(f'/proc/{pid}/task').glob('*/children'):
            try:
                children=path.read_text().split()
            except FileNotFoundError:
                continue
            for n in children:
                proc=Path('/proc')/n
                try:
                    # poll() can catch a just-forked probe in execve, when
                    # /proc/PID/exe temporarily rejects readlink. The real
                    # compressor must still match *both* argv and the inode.
                    argv=(proc/'cmdline').read_bytes().split(b'\0')
                    if argv[1:2]!=[b'a'] or b'-v2097152b' not in argv:
                        continue
                    if (proc/'exe').samefile(rar):
                        return proc
                except (FileNotFoundError, PermissionError):
                    # Re-enumerate direct children under the original 30s
                    # deadline. A persistent denial remains a test failure.
                    continue
    def state():
        v=cli('jobs','show',job)
        assert v['job_id']==job and v['attempt']==1
        return v['status'],v['children'][0]['bytes']
    try:
        proc=wait_for(child)
        def counters():
            for name in ['cmdline','environ']:
                assert secret not in (proc/name).read_bytes()
            stat=(proc/'stat').read_text().rsplit(')',1)[1].split()
            return [int(stat[11])+int(stat[12]),sum(p.stat().st_size for p in root.glob('.taba-*/taba*.rar')),state()[1]]
        wait_for(lambda:counters()[2]>0)
        cli('jobs','pause',job)
        wait_for(lambda:state()[0]=='paused')
        samples=[]
        for _ in range(5):
            assert (proc/'stat').read_text().rsplit(')',1)[1].split()[0]=='T'
            samples.append(counters());time.sleep(.1)
        assert all(x==samples[0] for x in samples)
        cli('jobs','resume',job)
        wait_for(lambda:all(a>b for a,b in zip(counters(),samples[0])))
        after=counters()
        cli('jobs','pause',job)
        wait_for(lambda:state()[0]=='paused')
    finally:
        cli('jobs','cancel',job)
    wait_for(lambda:state()[0]=='cancelled')
    assert not proc.exists() and not list(root.glob('pause*.rar')) and not list(root.glob('.taba-*'))
    for p in root.rglob('*'):
        if p.is_file() and p.name!='data':assert secret not in p.read_bytes()
    print(json.dumps(dict(columns=['cpu_ticks','output_bytes','progress_bytes'],samples=samples,resumed=after,cancelled=True,secret_scan='clean',elf=__import__('hashlib').sha256(exe.read_bytes()).hexdigest())))
