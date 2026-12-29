"""仅回环 OpenSSH：断开有 TTY 的提交端，再从新连接验证进度。"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import random
import shlex
import secrets
import select
import shutil
import socket
import struct
import subprocess as sp
import sys
from tempfile import TemporaryDirectory
import time
import zipfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('exe', type=Path)
parser.add_argument('--minimal-libs', action='store_true',
                    help='Run Taba with only the x86_64 loader, C, C++, GCC and math libraries.')
options = parser.parse_args()
if not __debug__:
    parser.error('SSH verification requires assertions')
exe = options.exe.resolve(strict=True)


def launch(root):
    if not options.minimal_libs:
        return [str(exe)]
    # Each SSH command has a fresh, unprivileged mount namespace. The only
    # shared writable directory is the synthetic work area, including the
    # worker socket. Leave the SSH server and its keys outside. No ambient
    # library search path, D-Bus, display, /usr or host linker cache.
    builder = shutil.which('bwrap')
    if not builder or os.geteuid() == 0 or Path(builder).stat().st_mode & 0o4000:
        raise RuntimeError('This test requires unprivileged, non-setuid bubblewrap')
    argv = [builder, '--unshare-user', '--unshare-net', '--clearenv',
            '--ro-bind', '/proc', '/proc', '--dev', '/dev', '--tmpfs', '/tmp',
            '--bind', str(root), '/work', '--chdir', '/work',
            '--setenv', 'HOME', '/work', '--setenv', 'XDG_RUNTIME_DIR', '/work/run',
            '--setenv', 'XDG_CONFIG_HOME', '/work/config-home',
            '--setenv', 'XDG_STATE_HOME', '/work/state', '--setenv', 'LANG', 'C.UTF-8']
    for name in ('ld-linux-x86-64.so.2', 'libstdc++.so.6', 'libgcc_s.so.1', 'libc.so.6', 'libm.so.6'):
        source = next(base / name for base in (Path('/lib64'), Path('/lib/x86_64-linux-gnu'))
                      if (base / name).is_file())
        argv.extend(['--ro-bind', str(source), str(source)])
    return [*argv, '--ro-bind', str(exe), '/app/taba',
            '--ro-bind', str(exe.parent / 'engine/7z.so'), '/app/engine/7z.so',
            '--', '/app/taba']


def peer(root):
    endpoint, = (root / 'run/taba').glob('*.sock')
    assert endpoint.is_socket() and endpoint.stat().st_mode & 0o777 == 0o600
    with socket.socket(socket.AF_UNIX) as stream:
        stream.connect(str(endpoint))
        pid, uid, _ = struct.unpack('3i', stream.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
        assert pid > 0 and uid == os.getuid()
    # The worker deliberately sets PR_SET_DUMPABLE=0. An ordinary process
    # can check its private socket peer and argv, but may not read its exe
    # symlink. Keep the protection in effect for the entire test.
    expected = b'/app/taba' if options.minimal_libs else bytes(exe)
    assert Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')[:2] == [expected, b'__worker']
    return endpoint, pid


def wait_for_worker_exit(root, original):
    endpoint, pid = peer(root)
    assert (endpoint, pid) == original
    fd = os.pidfd_open(pid)
    try:
        assert select.select([fd], [], [], 45)[0] == [fd]
        assert not endpoint.exists()
    finally:
        os.close(fd)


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
        root = root / 'data'
        root.mkdir()
        (root/'run').mkdir()
        command_line = launch(root)
        work = shlex.quote(str(root))
        prefix = (f'cd {work} && export XDG_STATE_HOME={work}/state XDG_CONFIG_HOME={work}/config-home '
                  f'XDG_RUNTIME_DIR={work}/run HOME={work} && ')
        def command(*args):
            return shlex.join([*command_line,*args,'--json'])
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
        original_peer = peer(root)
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
        wait_for_worker_exit(root, original_peer)
        print(json.dumps({'elf':hashlib.sha256(exe.read_bytes()).hexdigest(),
                          'minimal_libs':options.minimal_libs,'worker_exited':True,
                          'password_reconnect':True,'ssh':'127.0.0.1',
                          'normal_exit_conflict_reconnect':True,'tty':True,'before':before,
                          'after':after,'status':status,'sha256':hashlib.sha256(data).hexdigest()}))
    finally:
        daemon.terminate()
        daemon.wait(timeout=5)
