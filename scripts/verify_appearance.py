"""Linux locale and color regression. Use a packaged binary, synthetic data and a private PTY."""
import argparse
import codecs
import hashlib
import importlib.util
import json
import os
import re
import shutil
from pathlib import Path
import subprocess
import tempfile
import termios
import time
import zipfile

HERE = Path(__file__).resolve().parent
FIXTURE = HERE.parent / 'crates/taba-core/tests/data/打印机驱动.zip'


def digest(payload):
    return hashlib.sha256(payload).hexdigest()


def fingerprints(folder):
    return {file.relative_to(folder).as_posix(): digest(file.read_bytes())
            for file in folder.rglob('*') if file.is_file()}


def expected():
    with zipfile.ZipFile(FIXTURE) as src:
        return {name: digest(src.read('Drivers/x64/' + name)) for name in ('打印机.inf', '打印机.cat')}


def portable(exe, cfg, env, root):
    home = root / 'portable'
    home.mkdir()
    shutil.copy2(exe, home / 'taba')
    cfg.write_text('{"language":"zh-CN"}')
    (home / 'taba.settings.json').write_text('{"language":"en"}')
    def help_text(path, **extra):
        return subprocess.check_output([path / 'taba', 'extract', '--help'], cwd=root,
                                       env=dict(env, **extra), timeout=15).decode()
    assert '提取' in help_text(home, TABA_PORTABLE='0')
    assert 'Extract' in help_text(home, TABA_PORTABLE='1')
    moved = home.rename(root / '移动后的程序')
    assert 'Extract' in help_text(moved, TABA_PORTABLE='1')
    assert '提取' in help_text(moved, TABA_PORTABLE='0')
    assert cfg.read_text() == '{"language":"zh-CN"}'


def cli(exe, cfg, env, work):
    def run(*args):
        return subprocess.run([exe, *args], capture_output=True, timeout=15, cwd=work, env=env)
    snapshots = []
    features = json.loads(run('--build-features').stdout)
    usage = [
        (['test'], '缺少必填参数', 'Missing required arguments', '缺少必填引數', '必須の引数がありません'),
        (['test', 'file.zip', '--typo'], '无法识别的参数', 'Unknown argument', '無法識別的引數', '認識できない引数'),
        (['test', 'file.zip', '--password-stdin', '--password-stdin'], '重复指定参数', 'specified more than once', '重複指定引數', '引数が重複'),
        (['create', 'a.zip', 'file', '--format', 'none'], '参数值无效', 'Invalid value', '引數值無效', '引数の値が無効'),
        (['test', 'file.zip', '--password=synthetic'], '禁止在参数中传入密码', 'Passwords cannot', '禁止在引數中傳入密碼', 'パスワードを引数で渡すことはできません'),
        (['extract', 'file.zip', '--entry', '--dest'], '--entry 缺少名称', 'Missing --entry', '--entry 缺少名稱', '--entry の名前がありません'),
        (['--gui', 'a', 'b'], '只接受一个路径', 'takes one path', '只接受一個路徑', '指定できるパスは 1 つ') if features['gui'] else
        (['--gui'], '不包含桌面界面', 'no desktop interface', '不包含桌面介面', 'デスクトップ画面が含まれていません'),
        (['--tui', '--'], '后缺少路径', 'Missing path', '後缺少路徑', 'の後にパスがありません') if features['tui'] else
        (['--tui'], '不包含全屏终端', 'no terminal interface', '不包含全屏終端', '全画面ターミナルが含まれていません'),
    ]
    payload = work / 'payload.txt'
    payload.write_bytes(b'taba-cli' * 200)
    opaque = work / 'literal.zip'
    names = ['刷新', '取消', '{name}.txt', '目标空间不足 (条目 #41)', 'cmd.Add']
    with zipfile.ZipFile(opaque, 'w') as archive:
        for name in names:
            archive.writestr(name, name.encode())
    for index, (lang, label, theme, missing, method, extension) in enumerate([
        ('zh-CN', '提取', 'light', '找不到压缩包', '实际方法', '扩展名应为 .zip'),
        ('en', 'Extract', 'dark', 'Archive not found', 'Actual method', 'end in .zip'),
        ('zh-TW', '提取', 'light', '找不到壓縮檔', '實際方法', '副檔名應為 .zip'),
        ('ja', '展開', 'dark', 'アーカイブが見つかりません', '実際の圧縮方式', '拡張子を .zip'),
    ]):
        cfg.write_text(json.dumps(dict(language=lang, theme=theme, terminal_theme=theme)))
        assert label in run('extract', '--help').stdout.decode()
        error = run('test', 'missing.zip')
        assert error.returncode and 'missing.zip' in error.stderr.decode()
        assert missing in error.stderr.decode()
        for command in ('list', 'test', 'create', 'extract', 'update', 'edit', 'repair', 'jobs', 'batch', 'engines'):
            help_text = run(command, '--help')
            assert not help_text.returncode and b'--help' in help_text.stdout, command
            if lang == 'en':
                assert not re.search('[一-龥]', help_text.stdout.decode()), command
        docs = []
        for command in ['list', 'test', 'extract', 'create', 'update']:
            help_json = run(command, '--json', '--help')
            assert not help_json.returncode and help_json.stdout
            docs.append((help_json.returncode, json.loads(help_json.stdout)))
        listed = run('list', opaque)
        assert not listed.returncode and all(name in listed.stdout.decode() for name in names)
        result = run('list', opaque, '--json')
        assert not result.returncode
        docs.append(json.loads(result.stdout))
        planned = run('update', opaque, payload, '--plan', '--json')
        assert not planned.returncode and json.loads(planned.stdout)['data']['targets'][0]['path'] == payload.name
        docs.append(json.loads(planned.stdout))
        copied = work / 'literal-output'
        extracted = run('extract', opaque, '--dest', copied, '--json')
        assert not extracted.returncode and fingerprints(copied) == {n: digest(n.encode()) for n in names}
        docs.append(json.loads(extracted.stdout))
        copied.rename(work / ('opaque-' + lang))
        for args, *messages in usage:
            failure = run(*args)
            assert failure.returncode == 2 and messages[index] in failure.stderr.decode()
            assert b'synthetic' not in failure.stdout + failure.stderr
            if args[0] in ('test', 'extract', 'create'):
                record = run(*args, '--json')
                assert record.returncode == 2 and b'synthetic' not in record.stdout + record.stderr
                docs.append((record.returncode, json.loads(record.stdout)))
        for command, path in [('list', FIXTURE), ('test', FIXTURE), ('test', 'missing.zip')]:
            result = run(command, path, '--json')
            assert bool(result.returncode) == (path == 'missing.zip')
            docs.append((result.returncode, json.loads(result.stdout)))
        for structured in (True, False):
            archive = work / 'portable.zip'
            opts = ['--format', 'zip'] + (['--json'] if structured else [])
            created = run('create', archive, payload, *opts)
            assert not created.returncode, created.stderr
            with zipfile.ZipFile(archive) as src:
                assert src.namelist() == ['payload.txt'] and src.read('payload.txt') == payload.read_bytes()
            archive.rename(work / f'{lang}-{structured}.zip')
            invalid = run('create', 'wrong.bad', payload, *opts)
            assert invalid.returncode and not (work / 'wrong.bad').exists()
            if structured:
                docs.extend((item.returncode, json.loads(item.stdout)) for item in (created, invalid))
            else:
                assert method in created.stdout.decode()
                assert extension in invalid.stderr.decode()
        target = work / 'output'
        result = run('extract', FIXTURE, '--base', 'Drivers/x64', '--entry', '打印机.inf',
                     '--entry', '打印机.cat', '--dest', target, '--json')
        assert not result.returncode and fingerprints(target) == expected()
        docs.append(json.loads(result.stdout))
        target.rename(work / lang)
        snapshots.append(docs)
    assert all(snapshot == snapshots[0] for snapshot in snapshots[1:]), 'JSON changed with language'
    return ['help', 'diagnostic', 'usage', 'list', 'test', 'missing', 'create', 'invalid_extension', 'extract', 'exit_codes', 'sha256']



def queue_contract(exe, cfg, env, root):
    """Compare the original wire data, excluding only per-submission identity."""
    def request(*args):
        p = subprocess.run([exe, *args, '--json'], env=env, cwd=root, input=b'',
                           capture_output=True, timeout=15)
        v = json.loads(p.stdout)
        assert p.returncode == 0 and not p.stderr and v['schema_version'] == 1
        assert v['command'] == args[0] and v['status'] == 'ok'
        return v

    def switch(language):
        cfg.write_text(json.dumps(dict(language=language)))

    def wait_status(job, expected):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            reply = request('jobs', 'show', job)
            if reply['data']['status'] == expected:
                return reply
            time.sleep(.04)
        raise AssertionError('worker did not reach ' + expected)

    def stable(reply):
        data = reply['data']
        assert data['query'] == f"taba jobs show {data['job_id']} --json"
        return dict(reply, data={k: v for k, v in data.items()
                                if k not in ('job_id', 'query', 'request_id', 'created')})

    archive = root / 'literal.zip'
    dest = root / 'delivered'
    answers = []
    runtime = Path(env['XDG_RUNTIME_DIR']) / 'taba'
    with subprocess.Popen([exe, '__worker'], env=env, cwd=root, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as worker:
        try:
            deadline = time.monotonic() + 12
            while not any(runtime.glob('v1-*.sock')):
                assert worker.poll() is None and time.monotonic() < deadline
                time.sleep(.02)
            for language in ('zh-CN', 'en'):
                switch(language)
                submit = request('extract', archive, '--dest', dest, '--background')
                job = submit['data']['job_id']
                done = wait_status(job, 'completed')
                child, = done['data']['children']
                assert child['status'] == 'completed' and child['error'] is None
                assert child['result']['completed'] == 5
                hashes = fingerprints(dest)
                assert hashes == fingerprints(root / ('opaque-' + language))
                answers.append((stable(done), hashes))
                dest.rename(root / ('worker-' + language))
                switch('en' if language == 'zh-CN' else 'zh-CN')
                # The very same job must match byte-for-field, including IDs.
                assert request('jobs', 'show', job) == done
            assert answers[0] == answers[1]
            # Conflict labels may switch in the UI. JSON v1 remains a string.
            dest.mkdir()
            (dest/'刷新').mkdir()
            job = request('extract', archive, '--dest', dest, '--background',
                          '--entry', '刷新', '--on-conflict', 'ask')['data']['job_id']
            record = wait_status(job, 'conflict')
            child, = record['data']['children']
            side = child['collision']
            assert side['path'].endswith('刷新') and side['type_mismatch']
            assert side['existing'].startswith('文件夹  ') and isinstance(side['incoming'], str)
            switch('en')
            check = wait_status(job, 'conflict')['data']['children'][0]
            assert check['collision'] == side and check['request_id'] == child['request_id']
            request('jobs', 'cancel', job)
            wait_status(job, 'cancelled')
            assert (dest/'刷新').is_dir() and not fingerprints(dest)
            assert worker.poll() is None
        finally:
            if worker.poll() is None:
                worker.terminate()
                worker.wait(timeout=10)


def terminal(exe, cfg, root, work, output):
    spec = importlib.util.spec_from_file_location('pty_linux', HERE / 'pty_linux.py')
    ui = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(ui)
    ui.exe, ui.output = exe, output
    env = ui.base_env(root)
    env.pop('NO_COLOR', None)
    env['COLORTERM'] = 'truecolor'
    cfg.write_text(json.dumps(dict(language='zh-CN', theme='light', terminal_theme='light')))
    archive = work / FIXTURE.name
    archive.write_bytes(FIXTURE.read_bytes())
    start = time.monotonic()
    frames = []
    decoder = codecs.getincrementaldecoder('utf-8')()

    class Recorder(ui.Terminal):
        def record_output(self, payload):
            frames.append([round(time.monotonic() - start, 4), 'o', decoder.decode(payload)])

    def quit_clean(t):
        t.key('q')
        assert t.process.wait(timeout=5) == 0
        assert termios.tcgetattr(t.fd) == t.initial_termios

    t = Recorder(work, 80, 24, env=env, root=root, prefix='switch')
    try:
        t.wait_for(FIXTURE.name)
        t.key('enter', 'enter', 'down', 'enter')
        t.wait_for('打印机.inf')
        t.key('space', 'down', 'space')
        t.capture('selected', '已选 2 项')
        t.key('f11', 'f12')
        view = t.capture('english', '2 selected')
        assert '58 B' in view and 'x64' in view and view.count('[x]') == 2
        t.key('f7')
        assert 'Verify without extracting' in t.capture('integrity', 'Test archive')
        t.key('esc')
        assert t.wait_for('2 selected').count('[x]') == 2
        x, y, _ = t.find('打印机.inf')
        t.counts['mouse'] += 1
        os.write(t.fd, f'\x1b[<2;{x};{y}M\x1b[<2;{x};{y}m'.encode())
        context = t.capture('context', 'Extract (2)')
        assert 'Test entire archive' in context and 'Delete (2)' in context
        t.click_text('Extract (2)')
        t.wait_for('Destination')
        t.key('ctrl-a')
        t.paste('delivery')
        t.key('f11', 'f12')
        assert 'delivery' in t.capture('form-tw', '已選 2 項')
        t.key('f11', 'f12')
        assert 'delivery' in t.capture('form-ja', '2 項目を選択中')
        t.key('f11', 'f12', 'f12', 'f12')
        t.capture('form', 'delivery')
        t.key('enter')
        t.wait_for('Completed')
        t.capture('result')
        assert fingerprints(work / 'delivery') == expected()
        assert archive.read_bytes() == FIXTURE.read_bytes()
        t.key('esc', 'f8')
        task = t.capture('tasks', 'Completed')
        job = re.search(r'#\d+', task)[0]
        t.key('f12', 'f12', 'f12', 'f12')
        assert job in t.capture('tasks-zh', '完成')
        t.key('esc')
        quit_clean(t)
    finally:
        t.close()
    with (output / 'tui.cast').open('w') as cast:
        for line in [dict(version=2, width=80, height=24, title='Taba'), *frames]:
            cast.write(json.dumps(line, ensure_ascii=False) + '\n')
    prefs = json.loads(cfg.read_bytes())
    assert (prefs['terminal_theme'], prefs['theme'], prefs['language']) == ('dark', 'light', 'zh-CN')
    colors = {}
    for name, term, opts, token in [
            ('truecolor', 'xterm-256color', dict(COLORTERM='truecolor'), '38;2;'),
            ('indexed', 'xterm-256color', dict(COLORTERM=''), '38;5;'),
            ('ansi', 'xterm', dict(COLORTERM=''), '38;5;'),
            ('plain', 'xterm', dict(NO_COLOR='1'), '\x1b[7m')]:
        data = []
        class ColorTest(ui.Terminal):
            def record_output(self, payload):
                data.append(payload)
        t = ColorTest(work, 80, 24, env=dict(env, TERM=term, **opts), root=root, prefix=name)
        try:
            t.wait_for(FIXTURE.name)
            t.capture('restart', '已选')
            raw = b''.join(data)
            assert token.encode() in raw, name
            if name in ('indexed', 'ansi'):
                levels = [int(v) for v in re.findall(rb'[34]8;5;(\d+)', raw)]
                assert levels and (max(levels) >= 16) == (name == 'indexed')
            if name == 'plain':
                assert b'38;' not in raw and b'48;' not in raw
            t.key('m')
            t.wait_for('关闭菜单')
            t.key('esc')
            t.resize(63, 19)
            t.capture('compact', FIXTURE.name)
            t.key('ctrl-l', 'ctrl-a')
            t.paste('目录-e\u0301')
            t.resize(57, 15)
            t.capture('narrow', '目录-é')
            t.resize(45, 12)
            t.wait_for('57 × 15')
            t.capture('small')
            t.resize(104, 31)
            t.wait_for('目录-é')
            t.key('esc')
            t.wait_for(FIXTURE.name)
            t.capture('restored')
            quit_clean(t)
            colors[name] = '80x24, 63x19, 57x15, 45x12, 104x31, termios'
        finally:
            t.close()
    original = cfg.read_bytes()
    cfg.chmod(0o444)
    cfg.parent.chmod(0o555)
    t = ui.Terminal(work, 100, 28, env=env, root=root, prefix='readonly')
    try:
        t.wait_for(FIXTURE.name)
        t.key('f12')
        assert 'File' in t.capture('language', 'Session only')
        t.key('f11')
        t.capture('theme', 'Session only')
        quit_clean(t)
    finally:
        cfg.parent.chmod(0o700)
        cfg.chmod(0o600)
        t.close()
    assert cfg.read_bytes() == original
    return dict(colors=colors, checks=['selection', 'integrity', 'context', 'form', 'F8', 'restart', 'sha256', 'read_only'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('exe', type=Path)
    parser.add_argument('out', type=Path)
    parser.add_argument('--cli-only', action='store_true')
    opts = parser.parse_args()
    if not __debug__:
        raise RuntimeError('verification requires assertions')
    os.umask(0o077)
    exe = opts.exe.resolve(strict=True)
    output = opts.out.resolve()
    output.mkdir(parents=True, exist_ok=True)
    result = dict(elf=digest(exe.read_bytes()), files=expected())
    with tempfile.TemporaryDirectory(prefix='taba-appearance-') as tmp:
        root = Path(tmp)
        cfg = root / 'cfg/taba/settings.json'
        cfg.parent.mkdir(parents=True)
        (root / 'run').mkdir()
        work = root / '中文路径'
        work.mkdir()
        env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=str(root / 'cfg'),
                   XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'))
        for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'LC_ALL'):
            env.pop(key, None)
        env.pop('TABA_PORTABLE', None)
        portable(exe, cfg, env, root)
        result['cli'] = cli(exe, cfg, env, root)
        # Keep worker sockets, state and process groups private to this test.
        qenv = dict(env, XDG_RUNTIME_DIR=str(root / 'worker-runtime'),
                    XDG_STATE_HOME=str(root / 'worker-state'))
        Path(qenv['XDG_RUNTIME_DIR']).mkdir()
        queue_contract(exe, cfg, qenv, root)
        result['cli'].extend(['update', 'jobs', 'conflict', 'worker_sha256'])
        if not opts.cli_only:
            result['terminal'] = terminal(exe, cfg, root, work, output)
    (output / 'appearance.json').write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(result, ensure_ascii=False))


if __name__ == '__main__':
    main()
