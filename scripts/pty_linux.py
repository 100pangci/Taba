"""真实 Linux PTY 驱动；需要 pyte。只记录屏幕输出和操作数量。"""
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import random
import re
import secrets
import select
import signal
import struct
import subprocess as sp
import sys
import tempfile
import termios
import time
import zipfile
import pyte

exe=Path(sys.argv[1]).resolve(strict=True)
output=Path(sys.argv[2]).resolve()
output.mkdir(exist_ok=True,parents=True)
mode=sys.argv[3]
fixture=Path(__file__).resolve().parents[1]/'crates/taba-core/tests/data/打印机驱动.zip'
os.umask(0o077)
secret=secrets.token_hex(12).encode()
counts={'mouse':0,'keys':0,'text':0}
class Terminal:
    def __init__(self,cwd,width=100,height=32):
        self.screen=pyte.Screen(width,height)
        self.stream=pyte.ByteStream(self.screen)
        self.fd,slave=pty.openpty()
        self.resize(width,height)
        def attach():
            os.setsid()
            fcntl.ioctl(0,termios.TIOCSCTTY,0)
        self.process=sp.Popen([exe],cwd=cwd,env=env,stdin=slave,stdout=slave,stderr=slave,preexec_fn=attach)
        os.close(slave)
        self.read(.4)
    def resize(self,w,h):
        fcntl.ioctl(self.fd,termios.TIOCSWINSZ,struct.pack('HHHH',h,w,0,0))
        self.screen.resize(h,w)
    def read(self,delay=.14):
        end=time.monotonic()+delay
        while time.monotonic()<end:
            if not select.select([self.fd],[],[],max(0,end-time.monotonic()))[0]:break
            try:buf=os.read(self.fd,65536)
            except OSError as e:
                if e.errno==errno.EIO:break
                raise
            if not buf:break
            if b"\x1b[6n" in buf:os.write(self.fd,b"\x1b[1;1R")
            if b"\x1b[c" in buf:os.write(self.fd,b"\x1b[?1;2c")
            self.stream.feed(buf)
        return '\n'.join(row.rstrip() for row in self.screen.display)
    def key(self,*actions):
        for k in actions:
            if isinstance(k,bytes):
                counts['text']+=1
                os.write(self.fd,b'\x1b[200~'+k+b'\x1b[201~')
            else:
                counts['keys']+=1
                os.write(self.fd,{'f2':b'\x1bOQ','f6':b'\x1b[17~','f8':b'\x1b[19~','tab':b'\t','down':b'\x1b[B','right':b'\x1b[C','left':b'\x1b[D','enter':b'\r','space':b' ','esc':b'\x1b','back':b'\x7f','all':b'\x01'}.get(k,k.encode()))
            self.read(.055 if k!='esc' else .15)
        self.read()
    def click(self,x,y,n=1):
        for _ in range(n):
            counts['mouse']+=1
            os.write(self.fd,f'\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m'.encode())
            self.read(.07)
        self.read(.25)
    def capture(self,name,expect):
        text=self.read(.25)
        assert secret.decode() not in text
        text=text.replace(str(root),'<样本>')
        (output/f'{mode}-{name}.txt').write_text(text+'\n')
        assert expect in text,(name,expect)
    def close(self):
        os.close(self.fd)
        try:self.process.wait(timeout=5)
        except sp.TimeoutExpired:
            self.process.kill();self.process.wait();raise
        assert self.process.returncode in [0,1,130,-signal.SIGHUP],self.process.returncode

def jobs():
    return json.loads(sp.check_output([exe,'jobs','list','--json'],env=env,cwd=root))['data']

with tempfile.TemporaryDirectory(prefix='taba-pty-') as tmp:
    root=Path(tmp)
    env={**os.environ,'HOME':tmp,'XDG_CONFIG_HOME':tmp+'/cfg','XDG_STATE_HOME':tmp+'/state','XDG_RUNTIME_DIR':tmp+'/run','TERM':'xterm-256color','LANG':'C.UTF-8'}
    for k in ['DISPLAY','WAYLAND_DISPLAY']:env.pop(k,None)
    (root/'run').mkdir()
    cwd=root/'work';cwd.mkdir()
    if mode=='rar':
        (cwd/'素材').mkdir()
        (cwd/'说明.txt').write_text('临时样本')
        (cwd/'素材/noise').write_bytes(random.Random(42).randbytes(64*1024*1024))
    elif mode=='scale':
        with zipfile.ZipFile(cwd/'large.zip','w') as z:
            for i in range(100000):z.writestr(f'item{i:06}.txt',b'x')
    else:(cwd/fixture.name).write_bytes(fixture.read_bytes())
    a=Terminal(cwd)
    try:
        a.capture('main','Taba')
        if mode=='rar':
            a.key('space','down','space','f2','tab','tab','tab','right','right')
            a.capture('add','work.rar')
            a.key('tab','tab','enter')
            a.capture('advanced','分卷大小')
            a.key('right','tab','tab','tab')
            assert '› 设置密码' in a.read()
            a.key(secret,'tab')
            assert '› 确认密码' in a.read()
            a.key(secret,'tab','tab','space','tab','space','tab',b'3')
            a.capture('options','10 MiB')
            a.key('enter','\x1b[Z','space')
            a.capture('confirm','后台提交')
            a.key('tab','enter')
            a.capture('submitted','任务')
            for _ in range(30):
                rows=jobs()
                if rows and rows[0]['children'][0]['bytes']>0:break
                a.read(.1)
            assert rows and rows[0]['status']=='running'
            job=rows[0]['job_id'];before=rows[0]['children'][0]['bytes'];assert before>0
        elif mode=='keyboard':
            a.key('enter','enter','down','enter')
            a.capture('folder','打印机.inf')
            a.key('space','down','space','f6')
            a.capture('extract','解压')
            a.key('enter')
            a.capture('result','完成')
            a.key('esc','back','back','back')
            a.capture('return','打印机驱动.zip')
        elif mode=='mouse':
            for row in [7,7,8]:a.click(10,row,2)
            a.capture('folder','打印机.inf')
            a.click(3,7);a.click(3,8);a.click(15,3)
            a.capture('extract','解压')
            a.click(77,22)
            a.capture('result','完成')
            a.click(89,11)
            for _ in range(3):a.click(10,4)
            a.capture('return','打印机驱动.zip')
        elif mode=='scale':
            start=time.monotonic();a.key('enter')
            while 'item000000.txt' not in a.read(.08):assert time.monotonic()-start<30
            counts['open_seconds']=time.monotonic()-start
            a.key('\x1b[6~','space');a.capture('page','item')
            a.key('\x1bOR',b'item099999','enter');a.capture('find','item099999')
            counts['peak_kib']=int(re.search(r'VmHWM:\s*(\d+)',Path(f'/proc/{a.process.pid}/status').read_text())[1])
            a.process.send_signal(signal.SIGTERM);a.process.wait(timeout=5)
        elif mode=='screen':
            a.resize(80,24);a.capture('80','Taba')
            a.resize(60,16);a.capture('narrow','80')
            a.resize(120,40)
            deadline=time.monotonic()+3
            while 'Taba' not in a.read(.1):assert time.monotonic()<deadline
            a.key('m');a.capture('menu','打开')
            a.key('esc','q')
    finally:a.close()
    if mode=='rar':
        time.sleep(.6)
        row=jobs()[0];after=row['children'][0]['bytes']
        assert row['job_id']==job and after>before,(before,after)
        b=Terminal(root)
        try:
            b.key('f8');b.capture('reconnect',job[:8])
        finally:b.close()
        result=json.loads(sp.check_output([exe,'jobs','wait',job,'--timeout','90','--json'],env=env,cwd=root))['data']
        assert result['status']=='completed' and result['attempt']==1
        parts=sorted(cwd.glob('*.part*.rar'));assert len(parts)>=3
        sp.run([exe,'extract',parts[1],'--password-stdin','--dest',root/'out','--json'],input=secret+b'\n',stdout=sp.PIPE,env=env,check=True)
        for f in ['素材/noise','说明.txt']:assert (cwd/f).read_bytes()==(root/'out'/f).read_bytes()
        def invoke(*args,code=0,protected=False):
            child=sp.run([exe,*args,'--json'],cwd=root,env=env,input=secret+b'\n' if protected else b'',capture_output=True,timeout=120)
            assert secret not in child.stdout+child.stderr
            assert child.returncode==code,(args[0],child.returncode)
            return json.loads(child.stdout)['data']
        (root/'driver.zip').write_bytes(fixture.read_bytes())
        (root/'broken.zip').write_bytes(b'broken')
        invoke('create','other.7z',cwd/'说明.txt')
        mixed=invoke('batch','extract','driver.zip','other.7z','broken.zip',parts[1],parts[0],'--dest','mixed','--password-stdin','--background',protected=True)
        first=invoke('jobs','wait',mixed['job_id'],'--timeout','90',code=4)
        assert len(first['children'])==4 and sorted(i['status'] for i in first['children'])==['completed']*3+['failed']
        def tree():
            return {p.relative_to(root/'mixed').as_posix():(p.stat().st_ino,p.stat().st_mtime_ns,hashlib.sha256(p.read_bytes()).hexdigest()) for p in (root/'mixed').rglob('*') if p.is_file()}
        original=tree()
        for f in ['素材/noise','说明.txt']:
            assert original['work/'+f][2]==hashlib.sha256((cwd/f).read_bytes()).hexdigest()
        (root/'broken.zip').write_bytes(fixture.read_bytes())
        invoke('jobs','retry',mixed['job_id'],'--failed-only',code=3)
        retry=invoke('jobs','retry',mixed['job_id'],'--failed-only','--confirm-changed')
        last=invoke('jobs','wait',retry['job_id'],'--timeout','90')
        assert last['parent']==mixed['job_id'] and len(last['children'])==1 and last['status']=='completed'
        final=tree()
        assert all(final.get(k)==v for k,v in original.items())
        assert {k[7:]:v[2] for k,v in final.items() if k.startswith('broken/')}=={k[7:]:v[2] for k,v in original.items() if k.startswith('driver/')}!={}
        counts.update(before=before,after=after,volumes=len(parts),mixed=4,retried=1,unchanged=len(original),files={k:v[2] for k,v in final.items()})
    if mode in ('keyboard','mouse'):
        with zipfile.ZipFile(fixture) as z:
            files=[p for p in cwd.rglob('*') if p.is_file() and p.suffix!='.zip']
            assert len(files)==2,[p.name for p in files]
            for p in files:assert z.read('Drivers/x64/'+p.name)==p.read_bytes()
    counts.update(mode=mode,elf=hashlib.sha256(exe.read_bytes()).hexdigest())
    print(json.dumps(counts))
