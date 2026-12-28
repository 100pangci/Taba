"""只在两个私有临时目录内，等到目标盘实际写入后制造故障。"""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def exercise(exe, root, cache, source, fault):
    target = root / fault
    target.mkdir()
    output = target / 'result.rar'
    env = dict(os.environ, HOME=str(root), XDG_RUNTIME_DIR=str(root / 'run'),
               XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
               XDG_CACHE_HOME=str(root / 'cache'))
    with subprocess.Popen([exe, 'create', output, source, '--cache-dir', cache, '--level', 'store', '--json'],
                          cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            deadline = time.monotonic() + 45
            while child.poll() is None and time.monotonic() < deadline:
                staged = next(target.glob('.taba-*/taba.rar'), None)
                if staged is not None and staged.stat().st_size > 0:
                    child.send_signal(signal.SIGSTOP)
                    pid, status = os.waitpid(child.pid, os.WUNTRACED)
                    if pid != child.pid or not os.WIFSTOPPED(status):
                        raise RuntimeError('未捕获复制同步点')
                    size = staged.stat().st_size
                    if not 0 < size < source.stat().st_size or not list(cache.glob('.taba-*/taba.rar')):
                        raise RuntimeError('未捕获跨盘复制途中状态')
                    break
                time.sleep(.002)
            else:
                raise RuntimeError('未观察到目标盘暂存写入', fault)
            if fault == 'cancel':
                child.send_signal(signal.SIGINT)
            elif fault == 'detach':
                target.rename(root / 'detached')
                target.mkdir()
                (target / 'keep').write_bytes(b'protected')
            elif fault == 'collision':
                output.write_bytes(b'previous')
            elif fault == 'cleanup':
                unknown = staged.parent / 'unknown'
                unknown.write_bytes(b'not owned')
            child.send_signal(signal.SIGCONT)
            stdout, _ = child.communicate(timeout=60)
        finally:
            if child.poll() is None:
                child.send_signal(signal.SIGCONT)
                child.kill()
                child.wait()
    response = json.loads(stdout)
    expected = {'cancel': 'cancelled', 'cleanup': 'partial'}.get(fault, 'error')
    if child.returncode == 0 or response.get('status') != expected:
        raise RuntimeError('故障未正确报告', fault, child.returncode, response.get('status'),response.get('error',{}).get('code'))
    code = response['error']['code']
    if fault == 'cleanup':
        if child.returncode != 4 or response['data']['completed'] != [str(output)] or not output.is_file():
            raise RuntimeError('部分交付清单不符',response.get('data'))
        if unknown.read_bytes() != b'not owned' or '已保留目录' not in response['error']['message']:
            raise RuntimeError('未知文件保护或清理诊断缺失')
        if output.exists():
            subprocess.run(['rar', 't', '-cfg-', '-idq', '--', output], cwd=root, env=env,
                           check=True, stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
    elif fault == 'collision':
        if output.read_bytes() != b'previous' or code not in ('conflict', 'changed'):
            raise RuntimeError('已有文件保护失败')
    elif output.exists():
        raise RuntimeError('错误发布', fault)
    if fault == 'detach' and (list(target.iterdir()) != [target / 'keep'] or
                              (target / 'keep').read_bytes() != b'protected' or
                              (root / 'detached/result.rar').exists()):
        raise RuntimeError('写入了被调换的目录')
    if fault == 'cancel' and (child.returncode != 130 or code != 'cancelled' or list(target.iterdir())):
        raise RuntimeError('取消终态或暂存清理不符', code)
    if list(cache.iterdir()):
        raise RuntimeError('跨设备缓存残留')
    return dict(code=code, copied=size, output_exists=output.exists())


exe = Path(sys.argv[1]).resolve(strict=True)
os.umask(0o077)
with tempfile.TemporaryDirectory(dir=Path.cwd() / 'target', prefix='跨盘 复验') as tmp, \
        tempfile.TemporaryDirectory(dir='/dev/shm', prefix='taba-cross-') as scratch:
    root, cache = Path(tmp), Path(scratch)
    if root.stat().st_dev == cache.stat().st_dev:
        sys.exit('需要不同设备')
    (root / 'run').mkdir()
    source = root / 'source.bin'
    with source.open('xb') as stream:
        stream.truncate(128 * 1024 * 1024)
    before = digest(source)
    results = {'elf': digest(exe)}
    for fault in ('cancel', 'detach', 'collision', 'cleanup'):
        results[fault] = exercise(exe, root, cache, source, fault)
        if digest(source) != before:
            raise RuntimeError('来源被修改')
    print(json.dumps(results))
