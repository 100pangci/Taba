"""隔离任务进程的黑盒验证，不访问其他用户任务。"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import struct
import subprocess as sp
import sys
import tempfile
import time
import zipfile

exe=Path(sys.argv[1]).resolve(strict=True)
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix='taba-worker-test-') as tmp:
    root=Path(tmp)
    env={**os.environ,'XDG_STATE_HOME':tmp+'/state','XDG_CONFIG_HOME':tmp+'/config','HOME':tmp,'XDG_RUNTIME_DIR':tmp+'/run'}
    (root/'run').mkdir()
    if os.environ.get('TABA_TEST_MANAGER')=='1':
        # 仅向隔离运行目录暴露当前用户管理器的套接字。
        endpoint=Path(os.environ['XDG_RUNTIME_DIR'])/'systemd/private'
        if not endpoint.is_socket() or endpoint.stat().st_uid!=os.getuid():raise RuntimeError('无同 UID 用户管理器')
        (root/'run/systemd').mkdir()
        (root/'run/systemd/private').symlink_to(endpoint)
    secret=secrets.token_hex(16).encode()
    def cli(*args,codes=(0,)):
        p=sp.run([exe,*args,'--json'],cwd=tmp,env=env,input=secret+b"\n" if "--password-stdin" in args else b"",capture_output=True,timeout=30)
        assert secret not in p.stdout+p.stderr
        v=json.loads(p.stdout)
        assert p.returncode in codes,(p.returncode,v['error'])
        return v['data']
    def worker_pid():
        endpoint=next((root/'run/taba').glob('*.sock'))
        assert endpoint.stat().st_mode&0o777==0o600
        with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as s:
            s.connect(str(endpoint))
            pid,uid,_=struct.unpack('3i',s.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,12))
            assert uid==os.getuid() and Path(f'/proc/{pid}/cmdline').read_bytes().split(b"\0")[:2]==[bytes(exe),b"__worker"]
            return pid
    def sample(job,status,progress=False):
        deadline=time.monotonic()+10
        while time.monotonic()<deadline:
            v=cli('jobs','show',job)
            row=v['children'][0]
            if v['status']==status and (not progress or row['bytes']>0):return row['bytes']
            time.sleep(.02)
        raise RuntimeError((v['status'],row.get('phase'),row.get('error')))
    with zipfile.ZipFile(root/'sample.zip','w',compression=zipfile.ZIP_DEFLATED,compresslevel=1) as z:
        for i in range(1536):z.writestr(str(i),bytes(1024*1024))
    args=('test','sample.zip','--background','--request-id','same')
    with ThreadPoolExecutor(2) as pool:
        ids=list(pool.map(lambda _:cli(*args)['job_id'],range(2)))
    assert ids[0]==ids[1]
    job=ids[0]
    pid=worker_pid()
    first=sample(job,'running',True)
    cli('jobs','pause',job)
    stopped=sample(job,'paused')
    time.sleep(.35)
    assert stopped==sample(job,'paused')
    cli('jobs','resume',job)
    time.sleep(.2)
    after=sample(job,'running',True)
    assert after>stopped
    cli('jobs','pause',job)
    sample(job,'paused')
    t=time.monotonic()
    cli('jobs','cancel',job)
    sample(job,'cancelled')
    delay=time.monotonic()-t
    job=cli('test','sample.zip','--background')['job_id']
    sample(job,'running',True)
    assert worker_pid()==pid
    fd=os.pidfd_open(pid)
    assert worker_pid()==pid
    signal.pidfd_send_signal(fd,signal.SIGKILL)
    os.close(fd)
    time.sleep(.1)
    sample(job,'interrupted')
    recovered=cli('jobs','show',job)
    assert recovered['recovery']=='worker_lost' and recovered['restored']
    assert worker_pid()!=pid
    retry=cli('jobs','retry',job,'--failed-only')
    assert retry['attempt']==2 and retry['parent']==job
    final=cli('jobs','wait',retry['job_id'],'--timeout','12')
    assert final['status']=='completed'
    assert len(cli('jobs','list'))==3
    cli('jobs','clear',retry['job_id'])
    assert len(cli('jobs','list'))==2
    def interrupt():
        current=worker_pid()
        fd=os.pidfd_open(current)
        try:
            assert worker_pid()==current
            signal.pidfd_send_signal(fd,signal.SIGKILL)
        finally:os.close(fd)
        time.sleep(.15)
    # user@UID.service 同时也是普通桌面进程的祖先，仅检查叶 unit。
    group=Path(f'/proc/{worker_pid()}/cgroup').read_text().strip().rsplit('/',1)[-1]
    pid=worker_pid()
    parent=int(next(line.split()[1] for line in Path(f'/proc/{pid}/status').read_text().splitlines() if line.startswith('PPid:')))
    unit_pid=None
    if group.endswith('.service'):
        result=sp.run(['systemctl','--user','show',group,'-p','MainPID','--value'],capture_output=True,text=True,timeout=5)
        if result.returncode==0 and result.stdout.strip().isdigit():unit_pid=int(result.stdout)
    manager='systemd' if unit_pid==pid else 'independent'
    if os.environ.get('TABA_TEST_MANAGER')=='1' and manager!='systemd':raise RuntimeError('未进入独立服务')
    hosting=dict(pid=pid,parent=parent,unit_pid=unit_pid,leaf=group if manager=='systemd' else '非独立用户服务')
    (root/'note').write_bytes(b'sample')
    cli('create','locked.7z','note','--password-stdin','--encrypt-names')
    locked=cli('test','locked.7z','--background')['job_id']
    sample(locked,'password')
    old=cli('jobs','show',locked)['children'][0]['request_id']
    interrupt()
    sample(locked,'password')
    fresh=cli('jobs','show',locked)['children'][0]['request_id']
    assert fresh!=old
    cli('jobs','password',locked,'--request',old,'--password-stdin',codes=(3,))
    cli('jobs','password',locked,'--request',fresh,'--password-stdin')
    sample(locked,'completed')
    with zipfile.ZipFile(root/'many.zip','w') as z:
        for n in range(2000):z.writestr(f'{n:04}.txt',b'checked')
    many=cli('extract','many.zip','--dest','many','--background')['job_id']
    end=time.monotonic()+12
    while not (root/'many/0000.txt').exists():
        assert time.monotonic()<end
        time.sleep(.002)
    interrupt()
    sample(many,'partial')
    kept=list((root/'many').glob('*.txt'))
    assert 0<len(kept)<2000 and all(p.read_bytes()==b'checked' for p in kept)
    (root/'noise').write_bytes(os.urandom(48*1024*1024))
    writing=cli('create','writing.rar','noise','--volume-size','1MiB','--background')['job_id']
    sample(writing,'running',True)
    interrupt()
    sample(writing,'interrupted')
    assert not list(root.glob('writing*.rar'))
    # 中断后按逐项交付清单和实际文件身份核对成品，不重放也不覆盖已完成项。
    row=cli('jobs','show',many)['children'][0]
    assert row['status']=='partial' and '已确认交付' in (row.get('error') or '')
    victim=sorted(kept)[0]
    victim.write_bytes(b'edited')
    interrupt()
    row=cli('jobs','show',many)['children'][0]
    assert row['status']=='partial'
    review=row.get('review') or []
    assert str(victim) in review,(review,victim)
    # 交付日志尾部被截断时仍按此前的完整记录核对。
    log=next((root/'state/taba/jobs-v1').glob(f'{many}-1.delivery'))
    with open(log,'ab') as f:f.write(b'{"event":"published","target_sha256":"trunc')
    interrupt()
    row=cli('jobs','show',many)['children'][0]
    assert row['status']=='partial' and str(victim) in (row.get('review') or [])
    assert row['verification']['incomplete'] is True
    assert not row['retryable'] and cli('jobs','status')['invalid_records']==1
    cli('jobs','retry',many,'--child','1',codes=(3,))
    assert victim.read_bytes()==b'edited'
    # 被移走的成品不再算作原地成品，列入待复核。
    if len(kept)>1:
        moved=sorted(kept)[1]
        target=moved.with_name('moved-'+moved.name)
        os.replace(moved,target)
        interrupt()
        row=cli('jobs','show',many)['children'][0]
        assert str(target) in (row.get('review') or []),(row.get('review'),target)
    # 输出目录里的链接目录不得被跟随。
    outside=root/'outside'
    outside.mkdir()
    (outside/'secret.txt').write_bytes(b'secret')
    os.symlink(outside,root/'many/link')
    interrupt()
    row=cli('jobs','show',many)['children'][0]
    assert not any('secret.txt' in p for p in (row.get('review') or []))
    # 清除任务记录不得删除已产出的成品。
    cli('jobs','clear',many)
    assert len(list((root/'many').glob('*.txt')))==len(kept)
    # 响应丢失后的重复提交按提交键去重，仍是同一个任务。
    assert cli('test','sample.zip','--background','--request-id','same')['job_id']==ids[0]
    # 版本不符或损坏的任务记录保留原文件并跳过，其余任务仍可使用。
    interrupt()
    unknown=root/'state/taba/jobs-v1'/('b'*32+'.json')
    unknown.write_text('{"version":9,"job_id":"'+'b'*32+'","key":"k","fingerprint":"f","attempt":1,"parent":null,"created":0,"paused":false,"children":[]}')
    broken=root/'state/taba/jobs-v1'/('c'*32+'.json')
    broken.write_text('{ broken')
    keep=unknown.read_bytes()
    rows=cli('jobs','list')
    assert any(r['job_id']==ids[0] for r in rows)
    assert cli('jobs','status')['invalid_records']==2
    assert unknown.read_bytes()==keep and broken.read_text()=='{ broken'
    unknown.unlink()
    broken.unlink()
    # 两个客户端同时答复同一个冲突请求时只接受一个。
    with zipfile.ZipFile(root/'one.zip','w') as z:z.writestr('x.txt',b'x')
    cli('extract','one.zip','--dest','out')
    conflict=cli('extract','one.zip','--dest','out','--on-conflict','ask','--background')['job_id']
    deadline=time.monotonic()+12
    while True:
        row=cli('jobs','show',conflict)['children'][0]
        if row['status']=='conflict' and row.get('request_id'):break
        assert time.monotonic()<deadline
        time.sleep(.02)
    request=row['request_id']
    def resolve():
        p=sp.run([exe,'jobs','resolve',conflict,'--request',request,'--action','skip','--json'],cwd=tmp,env=env,capture_output=True,timeout=30)
        return p.returncode
    with ThreadPoolExecutor(2) as pool:
        codes=list(pool.map(lambda _:resolve(),range(2)))
    assert sorted(codes)[0]==0 and sorted(codes)[1]!=0,codes
    deadline=time.monotonic()+12
    while cli('jobs','show',conflict)['status'] in ('running','queued','conflict','password'):
        assert time.monotonic()<deadline
        time.sleep(.02)
    # 状态库不可写时拒绝新的提交，交付不会在无法记录结果时继续。
    jobs=root/'state/taba/jobs-v1'
    alive=worker_pid()
    count=len(cli('jobs','list'))
    jobs.chmod(0o500)
    try:
        p=sp.run([exe,'test','sample.zip','--background','--json'],cwd=tmp,env=env,capture_output=True,timeout=30)
        assert p.returncode!=0,p.stdout
        refused=json.loads(p.stdout).get('error','')
        assert refused
        assert len(cli('jobs','list'))==count
    finally:
        jobs.chmod(0o700)
    assert worker_pid()==alive
    for p in (root/'state').rglob('*'):
        if p.is_file():assert secret not in p.read_bytes()
    print(json.dumps({'manager':manager,'hosting':hosting,'rar_write':'interrupted','password':'renewed','partial_files':len(kept),'operation':'test','entries':1536,'bytes':[first,stopped,stopped,after],'pause_seconds':.35,'cancel_seconds':delay,'concurrent_submit':'one job','worker_crash':'interrupted','retry':'completed','delivery_reconcile':f'{len(kept)} kept, {len(review)} to review','truncated_log':'tolerated','unknown_version':'skipped, original kept','double_answer':'one accepted','unwritable_state':'submit refused'}))
