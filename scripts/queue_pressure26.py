"""在隔离 worker 上验证等待密码时的 16 项上限、重复提交与取消回收。"""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time

exe = Path(sys.argv[1]).resolve(strict=True)
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix='taba-pressure-') as temp:
    root = Path(temp)
    (root / 'run').mkdir()
    env = dict(os.environ, HOME=temp, XDG_RUNTIME_DIR=str(root / 'run'),
               XDG_CONFIG_HOME=str(root / 'config'), XDG_STATE_HOME=str(root / 'state'),
               XDG_CACHE_HOME=str(root / 'cache'), DBUS_SESSION_BUS_ADDRESS='unix:path=' + temp + '/none')
    secret = secrets.token_hex(16).encode()
    member = secrets.token_hex(12) + '.txt'
    (root / member).write_bytes(b'test')

    def cli(*args, reject=False):
        proc = subprocess.run([exe, *args, '--json'], cwd=root, env=env, capture_output=True,
                              input=secret + b'\n' if '--password-stdin' in args else b'', timeout=30)
        if secret in proc.stdout + proc.stderr:
            raise RuntimeError('口令进入标准流')
        doc = json.loads(proc.stdout)
        if reject:
            if not proc.returncode or '16 个活动任务' not in doc['error']['message']:
                raise RuntimeError('未正确拒绝第十七个任务')
        elif proc.returncode:
            raise RuntimeError('命令失败', args[0], proc.returncode, doc['error']['code'])
        return doc.get('data')

    def submit(index, reject=False):
        return cli('test', 'locked.7z', '--background', '--request-id', f'job-{index}', reject=reject)

    def wait(job, expected):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            if cli('jobs', 'show', job)['status'] == expected:
                return
            time.sleep(.05)
        raise RuntimeError('等待状态失败', expected)

    cli('create', 'locked.7z', member, '--encrypt-names', '--password-stdin')
    original = (root / 'locked.7z').read_bytes()
    jobs = []
    try:
        for index in range(16):
            job = submit(index)['job_id']
            jobs.append(job)
            wait(job, 'password')
        submit(16, reject=True)
        with ThreadPoolExecutor(4) as pool:
            copies = list(pool.map(submit, [0] * 8))
        if {item['job_id'] for item in copies} != {jobs[0]} or len(cli('jobs', 'list')) != 16:
            raise RuntimeError('满队列重复提交产生重复项')
        cli('jobs', 'cancel', jobs[0])
        wait(jobs[0], 'cancelled')
        jobs.pop(0)
        jobs.append(submit(16)['job_id'])
        wait(jobs[-1], 'password')
    finally:
        for job in jobs:
            cli('jobs', 'cancel', job)
        for job in jobs:
            wait(job, 'cancelled')
    # 重新提供口令后再按目录项对账。任务库内只允许出现目标路径摘要。
    job = cli('extract', 'locked.7z', '--dest', 'out', '--background')['job_id']
    wait(job, 'password')
    request = cli('jobs', 'show', job)['children'][0]['request_id']
    cli('jobs', 'password', job, '--request', request, '--password-stdin')
    wait(job, 'completed')
    denied = subprocess.run([exe, 'list', 'locked.7z', '--json'], cwd=root, env=env,
                            input=b'', capture_output=True, timeout=15)
    if not denied.returncode or member.encode() in denied.stdout + denied.stderr:
        raise RuntimeError('未授权仍可列出加密目录')
    archive = cli('list', 'locked.7z', '--password-stdin')
    if not archive['header_encrypted'] or [e['path'] for e in archive['entries']] != [member]:
        raise RuntimeError('重新授权读取加密目录失败')
    delivered = root / 'out' / member
    stat = delivered.stat()
    journal = root / 'state/taba/jobs-v1' / (job + '-1.delivery')
    rows = [json.loads(line) for line in journal.read_bytes().splitlines()]
    if [r['event'] for r in rows] != ['intent', 'published']:
        raise RuntimeError('交付日志顺序异常')
    row = rows[-1]
    if (row['target_sha256'] != hashlib.sha256(os.fsencode(delivered)).hexdigest() or
            row['content_sha256'] != hashlib.sha256(delivered.read_bytes()).hexdigest() or
            delivered.read_bytes() != b'test' or (row['device'], row['inode']) != (stat.st_dev, stat.st_ino)):
        raise RuntimeError('交付对账失败')
    if any(member.encode() in p.read_bytes() for p in (root / 'state').rglob('*') if p.is_file()):
        raise RuntimeError('敏感名称写入任务库')
    if (root / 'locked.7z').read_bytes() != original or any(secret in p.read_bytes() for p in (root / 'state').rglob('*') if p.is_file()):
        raise RuntimeError('原件改变或口令进入任务库')
    print(json.dumps(dict(elf=hashlib.sha256(exe.read_bytes()).hexdigest(), waiting=16,
                          denied=1, concurrent_replays=8, cancelled=17, secret_scan='clean', reauthorized=True)))
