"""只在新用户和挂载命名空间的私有 4 MiB tmpfs 内制造 ENOSPC。"""
import errno
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import time
import socket
import struct
import select
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)
if len(sys.argv) == 2:
    with tempfile.TemporaryDirectory(prefix='taba-space-') as tmp:
        sp.run(['unshare','-Urm',sys.executable,'-I',Path(__file__).resolve(),exe,tmp,
                os.readlink('/proc/self/ns/mnt')],check=True,timeout=60)
    sys.exit(0)
if os.geteuid()!=0 or os.readlink('/proc/self/ns/mnt')==sys.argv[3]:
    sys.exit('拒绝在宿主挂载空间运行')
os.umask(0o077)
root=Path(sys.argv[2]).resolve(strict=True)
limited=root/'limited'
limited.mkdir()
sp.run(['mount','-t','tmpfs','-o','size=4m,mode=0700','tmpfs',limited],check=True)
fs=os.statvfs(limited)
if limited.stat().st_dev==root.stat().st_dev or fs.f_blocks*fs.f_frsize!=4194304:
    sys.exit('容量隔离失败')
env=dict(HOME=str(root),XDG_RUNTIME_DIR=str(root/'run'),XDG_CONFIG_HOME=str(root/'cfg'),
         XDG_STATE_HOME=str(limited/'state'),DBUS_SESSION_BUS_ADDRESS='unix:path='+str(root/'none'),
         PATH='/usr/bin:/bin',LANG='C.UTF-8')
(root/'run').mkdir()
(limited/'state').mkdir()
(limited/'keep').write_bytes(b'old')
with zipfile.ZipFile(root/'archive.zip','w') as z:z.writestr('file',b'x'*(6*1024*1024))
def reject(*args):
    r=sp.run([exe,*args,'--json'],env=env,cwd=root,capture_output=True,timeout=15)
    result=json.loads(r.stdout)
    if r.returncode!=1 or result['status']!='error':raise RuntimeError('错误出口',r.returncode,result['error'])
    return result['error']['code']
space=reject('extract','archive.zip','--dest',limited)
if space!='space':raise RuntimeError('空间诊断不符',space)
# 在提交成功、建包进度非零时耗尽状态盘，观察原 worker 的真实退出。
def submit(*args):
    proc=sp.run([exe,*args,'--json'],env=env,cwd=root,capture_output=True,timeout=20,check=True)
    return json.loads(proc.stdout)['data']
source=root/'live.bin'
with source.open('xb') as stream:stream.truncate(128*1024*1024)
job=submit('create','live.zip','live.bin','--background')['job_id']
with socket.socket(socket.AF_UNIX) as client:
    client.connect(str(next((root/'run/taba').glob('*.sock'))))
    pid,uid,_=struct.unpack('3i',client.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,12))
    if uid!=os.getuid() or Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')[:2]!=[bytes(exe),b'__worker']:
        raise RuntimeError('并非本次任务的 worker')
    watcher=os.pidfd_open(pid)
deadline=time.monotonic()+15
while time.monotonic()<deadline:
    item=submit('jobs','show',job)['children'][0]
    if item['status']=='running' and item['bytes']>0:break
    time.sleep(.02)
else:raise RuntimeError('未观察到运行中的建包任务')
try:
    with (limited/'filler').open('xb',buffering=0) as f:
        for _ in range(1025):f.write(bytes(4096))
except OSError as e:
    if e.errno!=errno.ENOSPC:raise
else:raise RuntimeError('未观察到 ENOSPC')
if not select.select([watcher],[],[],25)[0]:raise RuntimeError('写满后 worker 未停止')
os.close(watcher)
if (root/'live.zip').exists() or source.stat().st_size!=128*1024*1024:raise RuntimeError('写满后错误交付')
(limited/'filler').unlink()
recovered=submit('jobs','show',job)['children'][0]['status']
if recovered!='interrupted' or (root/'live.zip').exists():raise RuntimeError('恢复后终态不符',recovered)
with (limited/'filler').open('xb',buffering=0) as filler:
    try:
        for _ in range(1025):filler.write(bytes(4096))
    except OSError as e:
        if e.errno!=errno.ENOSPC:raise
    else:raise RuntimeError('未观察到再次写满')
state=reject('create','never.zip','archive.zip','--background')
if state!='space':raise RuntimeError('状态库空间诊断不符',state)
if (root/'never.zip').exists() or (limited/'file').exists() or (limited/'keep').read_bytes()!=b'old':
    raise RuntimeError('错误交付或旧文件被修改')
print(json.dumps(dict(elf=hashlib.sha256(exe.read_bytes()).hexdigest(),tmpfs_bytes=4194304,
    target=space,errno=errno.ENOSPC,state=state,running_recovery=recovered,original_preserved=True)))
