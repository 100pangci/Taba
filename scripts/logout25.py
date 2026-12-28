"""仅供可销毁账号在最后一个 SSH 会话退出前和重新登录后分别调用。"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import time
import zipfile

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('phase',choices=['before','after'])
parser.add_argument('exe',type=Path)
parser.add_argument('directory',type=Path)
a=parser.parse_args()
if not os.getenv('SSH_CONNECTION') or os.getuid()==0:parser.error('请在隔离的非特权 SSH 会话内运行')
os.umask(0o077)
exe=a.exe.resolve(strict=True)
root=a.directory.absolute()
if a.phase=='before':
    root.mkdir(mode=0o700)
    for name in ('run','state','config','cache'):(root/name).mkdir()
assert root.resolve()==root and root.stat().st_uid==os.getuid() and not root.stat().st_mode&0o077
env=dict(HOME=str(root),XDG_RUNTIME_DIR=str(root/'run'),XDG_CONFIG_HOME=str(root/'config'),XDG_STATE_HOME=str(root/'state'),XDG_CACHE_HOME=str(root/'cache'),PATH='/usr/local/bin:/usr/bin:/bin',LANG='C.UTF-8')
if os.getenv('DBUS_SESSION_BUS_ADDRESS'):env['DBUS_SESSION_BUS_ADDRESS']=os.environ['DBUS_SESSION_BUS_ADDRESS']
def cli(*args):
    p=sp.run([exe,*args,'--json'],cwd=root,env=env,capture_output=True,timeout=60,check=True)
    return json.loads(p.stdout)['data']
def digest(f):return hashlib.file_digest(f,'sha256').hexdigest()
record=root/'before.json'
meta={'elf':digest(exe.open('rb')),'time':time.time()}
try:
    info=sp.check_output(['loginctl','show-user',str(os.getuid()),'-p','Sessions','-p','Linger'],text=True,timeout=5)
    meta.update(dict(line.split('=',1) for line in info.splitlines()))
    assert len(meta['Sessions'].split())==1,'存在其他会话或未登记 SSH 登录'
except (FileNotFoundError,sp.CalledProcessError):meta['logind']='unavailable'
if a.phase=='before':
    with (root/'input').open('xb') as f:
        for _ in range(256):f.write(os.urandom(1024**2))
    job=cli('create','job.zip','input','--level','max','--background')['job_id']
else:
    previous=json.loads(record.read_bytes());assert previous['elf']==meta['elf']
    job=previous['job_id']
    if 'Sessions' in previous:assert meta['Sessions']!=previous['Sessions']
row=cli('jobs','show',job)
meta.update(job_id=job,attempt=row['attempt'],status=row['status'],progress=row['children'][0]['bytes'])
assert job==row['job_id'] and row['attempt']==1
if a.phase=='before':assert row['status'] in ('running','queued')
elif row['status']=='completed':
    with zipfile.ZipFile(root/'job.zip') as z, z.open('input') as f:assert digest(f)==digest((root/'input').open('rb'))
    meta['verified']=True
with (root/(a.phase+'.json')).open('x') as f:json.dump(meta,f)
print(json.dumps(meta))
