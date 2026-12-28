"""仅回环 OpenSSH：断开有 TTY 的提交端，再从新连接验证进度。"""
import hashlib
import json
import os
from pathlib import Path
import random
import shlex
import secrets
import socket
import subprocess as sp
import sys
from tempfile import TemporaryDirectory
import time
import zipfile

exe = Path(sys.argv[1]).resolve(strict=True)
os.umask(0o077)
with TemporaryDirectory(dir=Path('target').resolve(),prefix='ssh-') as tmp:
    root = Path(tmp)
    for key in ['client', 'host']:
        sp.run(['/usr/bin/ssh-keygen', '-q', '-N', '', '-t', 'ed25519', '-C', 'test', '-f', root/key], check=True)
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    (root/'hosts').write_text(f'[127.0.0.1]:{port} '+(root/'host.pub').read_text())
    (root/'config').write_text(f'''ListenAddress 127.0.0.1
Port {port}
HostKey {tmp}/host
PidFile {tmp}/pid
AuthorizedKeysFile {tmp}/client.pub
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
PermitRootLogin no
DisableForwarding yes
PermitUserEnvironment no
PermitUserRC no
''')
    daemon = sp.Popen(['/usr/sbin/sshd', '-D', '-e', '-f', root/'config'],stderr=sp.PIPE)
    try:
        ssh = ['/usr/bin/ssh', '-tt', '-F', '/dev/null', '-o', 'IdentitiesOnly=yes', '-o', 'IdentityAgent=none', '-o', 'BatchMode=yes', '-o', 'GlobalKnownHostsFile=/dev/null', '-o', 'StrictHostKeyChecking=yes', '-o', f'UserKnownHostsFile={tmp}/hosts', '-i', root/'client', '-p', str(port), '127.0.0.1']
        for _ in range(50):
            if daemon.poll() is not None:
                raise RuntimeError(daemon.stderr.read(512).decode().replace(tmp,'<测试目录>'))
            try:
                socket.create_connection(('127.0.0.1',port),.3).close()
                break
            except OSError:
                time.sleep(.05)
        prefix = f'cd {tmp} && export XDG_STATE_HOME={tmp}/state XDG_CONFIG_HOME={tmp}/config-home XDG_RUNTIME_DIR={tmp}/run HOME={tmp} && '
        (root/'run').mkdir()
        def command(*args):
            return shlex.join([str(exe),*args,'--json'])
        def remote(*args):
            out=sp.run([*ssh,prefix+command(*args)],capture_output=True,timeout=90)
            if not out.stdout:
                daemon.terminate(); daemon.wait(timeout=5)
                print(out.stderr.decode()[:400].replace(tmp,"<测试>"),daemon.stderr.read()[-800:].decode().replace(tmp,"<测试>"),file=sys.stderr)
                raise RuntimeError('SSH 登录失败，退出码 '+str(out.returncode))
            return json.loads(out.stdout)['data']
        remote('engines')
        # 申请和重接使用 TTY；口令只经不分配终端的独立 stdin 通道。
        password=secrets.token_hex(16).encode()
        def send_secret(*args):
            argv=[ssh[0],'-T',*ssh[2:],prefix+command(*args,'--password-stdin')]
            result=sp.run(argv,input=password+b'\n',capture_output=True,timeout=60)
            assert password not in result.stdout+result.stderr
            assert result.returncode==0,result.returncode
            return json.loads(result.stdout)['data']
        (root/'note').write_bytes(b'reconnect sample')
        send_secret('create','locked.7z','note','--encrypt-names')
        locked=remote('extract','locked.7z','--dest','unlocked','--background')['job_id']
        q=remote('jobs','wait',locked,'--timeout','30')
        assert q['status']=='password' and q['attempt']==1
        request=q['children'][0]['request_id']
        again=remote('jobs','show',locked)
        assert again['job_id']==locked and again['children'][0]['request_id']==request
        send_secret('jobs','password',locked,'--request',request)
        done=remote('jobs','wait',locked,'--timeout','30')
        assert done['status']=='completed' and done['attempt']==1
        assert (root/'unlocked/note').read_bytes()==(root/'note').read_bytes()
        for path in (root/'state').rglob('*'):
            if path.is_file():assert password not in path.read_bytes()
        data = random.Random(42).randbytes(64*1024*1024)
        (root/'input').write_bytes(data)
        proc=sp.Popen([*ssh,prefix+command('create','job.zip','input','--level','max','--background')+' && sleep 90'],stdout=sp.PIPE,stderr=sp.DEVNULL)
        try:
            job=json.loads(proc.stdout.readline())['data']['job_id']
            def sample():
                row=remote('jobs','show',job)
                assert row['job_id']==job and row['attempt']==1
                return row['status'],row['children'][0]['bytes']
            for _ in range(30):
                status,before=sample()
                if before or status!='running':break
            assert status=='running' and before>0,(status,before)
        finally:
            proc.kill()
            proc.wait()
        time.sleep(.65)
        status,after=sample()
        assert after>before or status=='completed',(status,before,after)
        result=remote('jobs','wait',job,'--timeout','60')
        assert result['status']=='completed',result['status']
        with zipfile.ZipFile(root/'job.zip') as z:
            assert z.read('input')==data
        (root/'dest').mkdir()
        (root/'dest/input').write_bytes(b'old')
        pending=remote('extract','job.zip','--dest','dest','--on-conflict','ask','--background')['job_id']
        question=remote('jobs','wait',pending,'--timeout','60')
        assert question['status']=='conflict'
        req=question['children'][0]['request_id']
        assert remote('jobs','show',pending)['children'][0]['request_id']==req
        remote('jobs','resolve',pending,'--request',req,'--action','rename')
        assert remote('jobs','wait',pending,'--timeout','60')['status']=='completed'
        assert (root/'dest/input').read_bytes()==b'old'
        assert any(p.read_bytes()==data for p in (root/'dest').iterdir())
        print(json.dumps({'elf':hashlib.sha256(exe.read_bytes()).hexdigest(),'password_reconnect':True,'ssh':'127.0.0.1','normal_exit_conflict_reconnect':True,'tty':True,'before':before,'after':after,'status':status,'sha256':hashlib.sha256(data).hexdigest()}))
    finally:
        daemon.terminate()
        daemon.wait(timeout=5)
