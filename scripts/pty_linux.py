"""真实 Linux PTY 驱动；需要 pyte。只记录屏幕输出和操作数量。

旧模式（rar/scale/screen/keyboard/mouse）保持兼容；新增
`tui-mouse`/`tui-keys` 加场景号 1–4 对应 manual.md 的四路真实输入场景。
所有输入只进入本脚本创建的临时目录与私有 PTY，不读取或操作用户窗口。
"""
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import random
import runpy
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
import unicodedata
import zipfile
import pyte

if __name__ == '__main__':
    exe = Path(sys.argv[1]).resolve(strict=True)
    output = Path(sys.argv[2]).resolve()
    output.mkdir(exist_ok=True, parents=True)
    mode = sys.argv[3]
    scenario = int(sys.argv[4]) if len(sys.argv) > 4 else 1
else:  # 允许其他脚本 import 本模块复用 Terminal
    exe = output = mode = None
    scenario = 1
fixture = Path(__file__).resolve().parents[1] / 'crates/taba-core/tests/data/打印机驱动.zip'
os.umask(0o077)
LEGACY = {'keyboard', 'mouse', 'rar', 'scale', 'screen'}
ROUTES = {'tui-mouse', 'tui-keys'}


def disp_width(s):
    total = 0
    for ch in s:
        if unicodedata.combining(ch):
            continue
        total += 2 if unicodedata.east_asian_width(ch) in ('W', 'F') else 1
    return total


def tree(parent):
    result = {}
    if not parent.exists():
        return result
    for p in sorted(parent.rglob('*')):
        key = p.relative_to(parent).as_posix()
        if p.is_dir():
            result[key + '/'] = 'dir'
        else:
            result[key] = hashlib.sha256(p.read_bytes()).hexdigest()
    return result


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def make_source_tree(d):
    (d / '素材/空目录').mkdir(parents=True)
    (d / '素材/日本語').mkdir(parents=True)
    (d / '素材/更多/分支').mkdir(parents=True)
    for name, data in [
        ('素材/-中文.txt', b'-'),
        ('素材/@文書.txt', b'@'),
        ('素材/日本語/こんにちは.txt', 'こんにちは'.encode()),
        ('素材/更多/分支/1 & [2].txt', b'1 & [2]'),
        ('素材/空 文件.txt', b''),
        ('素材/e\u0301-ö.txt', 'e\u0301-ö'.encode()),
        ('说明.txt', '交付包附带说明\n'.encode()),
    ]:
        (d / name).write_bytes(data)


def make_large_zip(path, count=100000):
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        for i in range(count - 1):
            z.writestr(f'文書 {i:06d}.txt', str(i).encode())
        z.writestr('资料/日本語/目标说明.txt', ('安全なテキスト • Taba 说明\n' * 200).encode())


class Terminal:
    def __init__(self, cwd, width=100, height=32, env=None, prefix=None, root=None, secrets=(), counts=None, command_prefix=()):
        self.screen = pyte.Screen(width, height)
        self.stream = pyte.ByteStream(self.screen)
        self.fd, slave = pty.openpty()
        self.initial_termios = termios.tcgetattr(slave)
        self.resize(width, height)
        self.prefix = prefix or mode
        self.root = root
        self.secrets = [s.encode() if isinstance(s, str) else s for s in secrets]
        self.counts = counts if counts is not None else {'mouse': 0, 'keys': 0, 'text': 0}
        def attach():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)
        self.process = sp.Popen([*command_prefix, exe], cwd=cwd, env=env, stdin=slave, stdout=slave, stderr=slave, preexec_fn=attach)
        os.close(slave)
        self.read(.4)

    def resize(self, w, h):
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack('HHHH', h, w, 0, 0))
        self.screen.resize(h, w)

    def read(self, delay=.14):
        end = time.monotonic() + delay
        while time.monotonic() < end:
            if not select.select([self.fd], [], [], max(0, end - time.monotonic()))[0]:
                break
            try:
                buf = os.read(self.fd, 65536)
            except OSError as e:
                if e.errno == errno.EIO:
                    break
                raise
            if not buf:
                break
            if b"\x1b[6n" in buf:
                os.write(self.fd, b"\x1b[1;1R")
            if b"\x1b[c" in buf:
                os.write(self.fd, b"\x1b[?1;2c")
            if hasattr(self, "record_output"):
                self.record_output(buf)
            self.stream.feed(buf)
            if getattr(self,'measure_open',False):
                screen=self.text_screen()
                if '正在读取' in screen and not self.loading_at:
                    self.loading_at=time.monotonic()
                if '文書 ' in screen and not self.ready_at:
                    self.ready_at=time.monotonic()
        return '\n'.join(row.rstrip() for row in self.screen.display)

    def text_screen(self):
        return '\n'.join(row.rstrip() for row in self.screen.display)

    def wait_for(self, needle=None, timeout=10, predicate=None, absent=None):
        end = time.monotonic() + timeout
        text = ''
        while time.monotonic() < end:
            text = self.read(.08)
            if needle is not None and needle not in text:
                continue
            if absent is not None and absent in text:
                continue
            if predicate is None or predicate(text):
                return text
        raise AssertionError(f'等待超时 needle={needle!r} absent={absent!r}\n{self.text_screen()}')

    def has_entry(self, name):
        self.read(.12)
        for i, r in enumerate(self.screen.display):
            if i + 1 < 6:
                continue
            if name in r:
                return True
        return False

    def at_path(self, path):
        """核对完整路径标题和面包屑，不能用截短的尾部推断父目录。"""
        self.read(.12)
        title = self.screen.display[0].partition('│')[2].strip()
        crumbs = self.screen.display[3].partition('↑')[2].rsplit('历史', 1)[0]
        return title == path and '»' not in crumbs and crumbs.split('›')[-1].strip() == Path(path).name

    def entry_index(self, name):
        self.read(.12)
        for i, r in enumerate(self.screen.display):
            if i + 1 < 6:
                continue
            if name in r:
                return i + 1 - 6
        raise AssertionError(f'未找到列表项 {name!r}\n{self.text_screen()}')

    def move_to(self, name):
        n = self.entry_index(name)
        self.key('home')
        for _ in range(n):
            self.key('down')
        return n

    def mark_by_name(self, name):
        self.move_to(name)
        self.key('space')

    def goto_path(self, mouse, path):
        """通过地址栏回到指定目录（鼠标路线只点击，键盘路线用 Ctrl+L）。"""
        if mouse:
            self.click(30, 4)
            self.read(.15)
            row = self.screen.display[3]
            i = row.find('清空')
            if i >= 0:
                self.click(disp_width(row[:i]) + 2, 4)
        else:
            self.key('ctrl-l')
        self.paste(path)
        self.read(.2)
        if mouse:
            self.click(86, 4)
        else:
            self.key('enter')
        self.read(.4)

    def settle(self, delay=.5):
        return self.read(delay)

    def wait_absent(self, needle, timeout=5):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            text = self.read(.08)
            if needle not in text:
                return text
        raise AssertionError(f'未消失 {needle!r}\n{self.text_screen()}')

    def find(self, needle, last=False, min_y=0, max_y=None, max_x=None):
        self.read(.12)
        rows = self.screen.display
        order = range(len(rows) - 1, -1, -1) if last else range(len(rows))
        for y in order:
            if y < min_y or (max_y is not None and y > max_y):
                continue
            i = rows[y].find(needle)
            if i >= 0:
                col = disp_width(rows[y][:i])
                if max_x is not None and col + 1 > max_x:
                    continue
                return col + 1, y + 1, disp_width(needle)
        raise AssertionError(f'未找到 {needle!r}\n{self.text_screen()}')

    def click_text(self, needle, last=False, min_y=0, max_y=None, offset=None, max_x=None):
        x, y, w = self.find(needle, last=last, min_y=min_y, max_y=max_y, max_x=max_x)
        self.click(x + (w // 2 if offset is None else offset), y)

    def click_button(self, label, last=False):
        for token in (f'[{label}]', f'<{label}>', label):
            try:
                x, y, w = self.find(token, last=last)
            except AssertionError:
                continue
            self.click(x + w // 2, y)
            return
        raise AssertionError(f'未找到按钮 {label!r}\n{self.text_screen()}')

    def key_button(self, label):
        # Confirm the actual focus before pressing Enter. A newly inserted
        # checkbox must not silently change the request made by this route.
        for _ in range(40):
            if f'<{label}>' in self.text_screen():
                self.key('enter')
                return
            self.key('tab')
        raise AssertionError(f'键盘无法聚焦按钮 {label!r}')

    def click_field(self, label, dx=30):
        y = self.find(label, last=True)[1]
        self.click(dx, y)

    def fill_field(self, mouse, label, text):
        if mouse:
            self.click_field(label)
            self.read(.12)
            row = self.screen.display[self.find(label, last=True)[1] - 1]
            i = row.find('清空')
            if i >= 0:
                self.click(disp_width(row[:i]) + 2, self.find(label, last=True)[1])
        self.paste(text)

    def click_mark(self, name):
        y = self.find(name, min_y=6)[1]
        self.click(3, y)

    def open_row(self, name):
        y = self.find(name, min_y=6)[1]
        self.click(10, y, 2)

    def menu(self, mouse, menu_idx, item_idx, item_label):
        if mouse:
            labels = ['文件', '命令', '工具', '选项', '帮助']
            self.click_text(labels[menu_idx], max_y=2)
            self.click_text(item_label, max_x=32)
        else:
            self.key('m')
            for _ in range(menu_idx):
                self.key('right')
            # 工具菜单首项新增 RAR 修复，旧场景仍按原动作名称验收。
            for _ in range(item_idx + int(menu_idx == 2)):
                self.key('down')
            self.key('enter')

    def key(self, *actions):
        mapping = {
            'f1': b'\x1bOP', 'f2': b'\x1bOQ', 'f3': b'\x1bOR', 'f4': b'\x1bOS',
            'f5': b'\x1b[15~', 'f6': b'\x1b[17~', 'f7': b'\x1b[18~', 'f8': b'\x1b[19~',
            'f11': b'\x1b[23~', 'f12': b'\x1b[24~', 'shift-f10': b'\x1b[21;2~',
            'f9': b'\x1b[20~', 'f10': b'\x1b[21~', 'tab': b'\t', 'shift-tab': b'\x1b[Z',
            'down': b'\x1b[B', 'up': b'\x1b[A', 'right': b'\x1b[C', 'left': b'\x1b[D',
            'enter': b'\r', 'space': b' ', 'esc': b'\x1b', 'back': b'\x7f',
            'home': b'\x1b[H', 'end': b'\x1b[F', 'pageup': b'\x1b[5~', 'pagedown': b'\x1b[6~',
            'delete': b'\x1b[3~', 'insert': b'\x1b[2~', 'all': b'\x01',
            'ctrl-a': b'\x01', 'ctrl-c': b'\x03', 'ctrl-f': b'\x06', 'ctrl-g': b'\x07',
            'ctrl-l': b'\x0c', 'ctrl-v': b'\x16',
        }
        for k in actions:
            if isinstance(k, bytes):
                self.counts['text'] += 1
                os.write(self.fd, b'\x1b[200~' + k + b'\x1b[201~')
            else:
                self.counts['keys'] += 1
                os.write(self.fd, mapping.get(k, k.encode()))
            self.read(.055 if k != 'esc' else .15)
        self.read()

    def paste(self, text):
        if isinstance(text, str):
            text = text.encode()
        self.key(text)

    def click(self, x, y, n=1):
        for _ in range(n):
            self.counts['mouse'] += 1
            os.write(self.fd, f'\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m'.encode())
            self.read(.07)
        self.read(.25)

    def wheel(self, x, y, up=False, times=1):
        flag = 64 if up else 65
        for _ in range(times):
            self.counts['mouse'] += 1
            os.write(self.fd, f'\x1b[<{flag};{x};{y}M'.encode())
            self.read(.07)
        self.read(.2)

    def capture(self, name, expect=None):
        text = self.read(.25)
        for secret in self.secrets:
            assert secret not in text.encode(), '口令出现在终端屏幕'
        if self.root is not None:
            text = text.replace(str(self.root), '<样本>')
        (output / f'{self.prefix}-{name}.txt').write_text(text + '\n')
        if expect is not None:
            assert expect in text, (name, expect)
        return text

    def close(self):
        os.close(self.fd)
        try:
            self.process.wait(timeout=5)
        except sp.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise
        assert self.process.returncode in [0, 1, 130, -signal.SIGHUP], self.process.returncode


def base_env(root):
    env = {**os.environ, 'HOME': str(root), 'XDG_CONFIG_HOME': str(root / 'cfg'),
           'XDG_STATE_HOME': str(root / 'state'), 'XDG_RUNTIME_DIR': str(root / 'run'),
           'TERM': 'xterm-256color', 'LANG': 'C.UTF-8', 'LC_MESSAGES': 'zh_CN.UTF-8'}
    for k in ['DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'DBUS_SESSION_BUS_ADDRESS', 'LC_ALL']:
        env.pop(k, None)
    return env


def run_legacy():
    secret = secrets.token_hex(12).encode()
    counts = {'mouse': 0, 'keys': 0, 'text': 0}
    def jobs():
        return json.loads(sp.check_output([exe, 'jobs', 'list', '--json'], env=env, cwd=root))['data']

    workspace = runpy.run_path(str(Path(__file__).with_name('verify_smart_worker.py')))['isolated_ui_workspace']
    with workspace(exe, 'taba-pty-', 'run') as tmp:
        root = Path(tmp)
        env = base_env(root)
        (root / 'run').mkdir()
        cwd = root / 'work'
        cwd.mkdir()
        if mode == 'rar':
            (cwd / '素材').mkdir()
            (cwd / '说明.txt').write_text('临时样本')
            (cwd / '素材/noise').write_bytes(random.Random(42).randbytes(64 * 1024 * 1024))
        elif mode == 'scale':
            with zipfile.ZipFile(cwd / 'large.zip', 'w') as z:
                for i in range(100000):
                    z.writestr(f'item{i:06d}.txt', b'x')
        else:
            (cwd / fixture.name).write_bytes(fixture.read_bytes())
        a = Terminal(cwd, env=env, prefix=mode, root=root, secrets=[secret], counts=counts)
        try:
            a.capture('main', 'Taba')
            if mode == 'rar':
                a.key('space', 'down', 'space', 'f2', 'tab', 'tab', 'tab', 'right', 'right')
                a.capture('add', 'work.rar')
                a.key('tab', 'tab', 'enter')
                a.capture('advanced', '分卷大小')
                a.key('tab')
                assert '› 分卷大小' in a.read()
                a.key('right', 'tab', 'tab', 'tab')
                assert '› 设置密码' in a.read()
                a.key(secret, 'tab')
                assert '› 确认密码' in a.read()
                a.key(secret, 'tab', 'tab', 'space', 'tab', 'space', 'tab', b'3')
                a.capture('options', '10 MiB')
                a.key('enter')
                a.wait_for('后台提交')
                for _ in range(20):
                    if '› 压缩预设' in a.text_screen():
                        break
                    a.key('tab')
                else:
                    raise AssertionError('Keyboard cannot focus background submission')
                a.key('tab','tab')
                def check_style(label):
                    x, y, _ = a.find(label)
                    cell = a.screen.buffer[y - 1][x - 1]
                    return cell.fg, cell.bg, cell.reverse, cell.bold
                assert check_style('后台提交') != check_style('设置密码')
                a.key('space')
                a.capture('confirm', '后台提交')
                assert any('[x]' in line and '后台提交' in line for line in a.text_screen().splitlines())
                a.key('\x1b[5;5~')
                a.wait_for('删除源文件')
                assert any('[ ]' in line and '删除源文件' in line for line in a.text_screen().splitlines())
                a.key('\x1b[6;5~')
                a.wait_for('后台提交')
                for _ in range(15):
                    if '<确定>' in a.text_screen():
                        break
                    a.key('tab')
                else:
                    raise AssertionError('Keyboard cannot reach create confirmation')
                a.key('enter')
                a.capture('submitted', '任务')
                for _ in range(30):
                    rows = jobs()
                    if rows and rows[0]['children'][0]['bytes'] > 0:
                        break
                    a.read(.1)
                assert rows and rows[0]['status'] == 'running'
                job = rows[0]['job_id']
                before = rows[0]['children'][0]['bytes']
                assert before > 0
            elif mode == 'keyboard':
                a.key('enter', 'enter', 'down', 'enter')
                a.capture('folder', '打印机.inf')
                a.key('space', 'down', 'space', 'f6')
                a.capture('extract', '解压')
                a.key('enter')
                a.capture('result', '完成')
                a.key('esc', 'back', 'back', 'back')
                a.capture('return', '打印机驱动.zip')
            elif mode == 'mouse':
                for row in [7, 7, 8]:
                    a.click(10, row, 2)
                a.capture('folder', '打印机.inf')
                a.click(3, 7)
                a.click(3, 8)
                a.click(15, 3)
                a.capture('extract', '解压')
                a.click_button('确定')
                a.capture('result', '完成')
                a.click_button('关闭')
                for _ in range(3):
                    a.click(10, 4)
                a.capture('return', '打印机驱动.zip')
            elif mode == 'scale':
                start = time.monotonic()
                a.key('enter')
                while 'item000000.txt' not in a.read(.08):
                    assert time.monotonic() - start < 30
                counts['open_seconds'] = time.monotonic() - start
                a.key('\x1b[6~', 'space')
                a.capture('page', 'item')
                a.key('\x1bOR', b'item099999', 'enter')
                a.capture('find', 'item099999')
                counts['peak_kib'] = int(re.search(r'VmHWM:\s*(\d+)', Path(f'/proc/{a.process.pid}/status').read_text())[1])
                a.process.send_signal(signal.SIGTERM)
                a.process.wait(timeout=5)
            elif mode == 'screen':
                a.resize(80, 24)
                a.capture('80', 'Taba')
                a.resize(60, 16)
                a.capture('narrow', '80')
                a.resize(120, 40)
                deadline = time.monotonic() + 3
                while 'Taba' not in a.read(.1):
                    assert time.monotonic() < deadline
                a.key('m')
                a.capture('menu', '打开')
                a.key('esc', 'q')
        finally:
            a.close()
        if mode == 'rar':
            time.sleep(.6)
            row = jobs()[0]
            after = row['children'][0]['bytes']
            assert row['job_id'] == job and after > before, (before, after)
            b = Terminal(root, env=env, prefix=mode, root=root, secrets=[secret], counts=counts)
            try:
                b.key('f8')
                b.capture('reconnect', job[:8])
            finally:
                b.close()
            result = json.loads(sp.check_output([exe, 'jobs', 'wait', job, '--timeout', '90', '--json'], env=env, cwd=root))['data']
            assert result['status'] == 'completed' and result['attempt'] == 1
            observed = row['children'][0]
            assert observed['stage_id'] == 'stage.rar' and observed['item'] == 'work.rar', (
                observed['stage_id'], observed['item'])
            counts['rar_progress'] = observed['item']
            assert observed['output_bytes'] == after and observed['total'] is None
            assert observed['remaining'] is None and observed['ratio'] is None
            parts = sorted(cwd.glob('*.part*.rar'))
            assert len(parts) >= 3
            sp.run([exe, 'extract', parts[1], '--password-stdin', '--dest', root / 'out', '--json'],
                   input=secret + b'\n', stdout=sp.PIPE, env=env, check=True)
            for f in ['素材/noise', '说明.txt']:
                assert (cwd / f).read_bytes() == (root / 'out' / f).read_bytes()
            def invoke(*args, code=0, protected=False):
                child = sp.run([exe, *args, '--json'], cwd=root, env=env,
                               input=secret + b'\n' if protected else b'',
                               capture_output=True, timeout=120)
                assert secret not in child.stdout + child.stderr
                assert child.returncode == code, (args[0], child.returncode)
                return json.loads(child.stdout)['data']
            (root / 'driver.zip').write_bytes(fixture.read_bytes())
            (root / 'broken.zip').write_bytes(b'broken')
            invoke('create', 'other.7z', cwd / '说明.txt')
            mixed = invoke('batch', 'extract', 'driver.zip', 'other.7z', 'broken.zip', parts[1], parts[0],
                           '--dest', 'mixed', '--password-stdin', '--background', protected=True)
            first = invoke('jobs', 'wait', mixed['job_id'], '--timeout', '90', code=4)
            assert len(first['children']) == 4 and sorted(i['status'] for i in first['children']) == ['completed'] * 3 + ['failed']
            def snapshot():
                return {p.relative_to(root / 'mixed').as_posix(): (p.stat().st_ino, p.stat().st_mtime_ns, digest(p))
                        for p in (root / 'mixed').rglob('*') if p.is_file()}
            original = snapshot()
            for f in ['素材/noise', '说明.txt']:
                assert original['work/' + f][2] == digest(cwd / f)
            (root / 'broken.zip').write_bytes(fixture.read_bytes())
            invoke('jobs', 'retry', mixed['job_id'], '--failed-only', code=3)
            retry = invoke('jobs', 'retry', mixed['job_id'], '--failed-only', '--confirm-changed')
            last = invoke('jobs', 'wait', retry['job_id'], '--timeout', '90')
            assert last['parent'] == mixed['job_id'] and len(last['children']) == 1 and last['status'] == 'completed'
            final = snapshot()
            assert all(final.get(k) == v for k, v in original.items())
            assert {k[7:]: v[2] for k, v in final.items() if k.startswith('broken/')} == \
                   {k[7:]: v[2] for k, v in original.items() if k.startswith('driver/')} != {}
            counts.update(before=before, after=after, volumes=len(parts), mixed=4, retried=1,
                          unchanged=len(original), files={k: v[2] for k, v in final.items()})
        if mode in ('keyboard', 'mouse'):
            with zipfile.ZipFile(fixture) as z:
                files = [p for p in cwd.rglob('*') if p.is_file() and p.suffix != '.zip']
                assert len(files) == 2, [p.name for p in files]
                for p in files:
                    assert z.read('Drivers/x64/' + p.name) == p.read_bytes()
        counts.update(mode=mode, elf=digest(exe))
        print(json.dumps(counts))


# ------------------------- 四路场景（终端） -------------------------

def check_extract_output(folder, expected_names):
    files = sorted(p.name for p in folder.iterdir()) if folder.exists() else []
    assert files == sorted(expected_names), (files, expected_names)


def tui_scenario(route, n):
    mouse = route == 'tui-mouse'
    prefix = f'{route}-s{n}'
    counts = {'mouse': 0, 'keys': 0, 'text': 0}
    checks = {}
    missing = []
    secret = secrets.token_hex(12)
    def failure_counts(exc_type, value, traceback):
        # 只保存输入计数和已执行的布尔断言，避免异常正文包含口令。
        details = dict(elf=digest(exe), checks=checks, **counts)
        (output / 'incomplete.json').write_text(json.dumps(details) + '\n')
        sys.__excepthook__(exc_type, value, traceback)
    sys.excepthook = failure_counts
    with tempfile.TemporaryDirectory(prefix=f'taba-pty-s{n}-') as tmp:
        root = Path(tmp)
        env = base_env(root)
        (root / 'run').mkdir()
        cwd = root / '样本'
        cwd.mkdir()
        if n == 1:
            (cwd / '输出').mkdir()
            (cwd / fixture.name).write_bytes(fixture.read_bytes())
            with zipfile.ZipFile(fixture) as z:
                expected = {n: hashlib.sha256(z.read('Drivers/x64/' + n)).hexdigest() for n in ['打印机.cat', '打印机.inf']}
            a = Terminal(cwd, env=env, prefix=prefix, root=root, counts=counts)
            try:
                a.capture('main', 'Taba')
                if mouse:
                    a.open_row('打印机驱动.zip')
                    a.wait_for('Drivers')
                    a.open_row('Drivers')
                    a.wait_for('x64')
                    a.open_row('x64')
                    a.wait_for('打印机.cat')
                    a.click_mark('打印机.cat')
                    a.click_mark('打印机.inf')
                    a.capture('marked', '打印机.inf')
                    a.click_button('解压到')
                    a.wait_for('解压到')
                    a.fill_field(mouse, '目的地', '输出')
                    a.capture('extract', '输出')
                    a.click_button('确定')
                    a.wait_for('解压到 · 完成')
                    a.capture('result', '完成')
                    a.click_button('关闭')
                    for _ in range(3):
                        a.click(10, 4)
                        a.read(.25)
                    a.wait_for('打印机驱动.zip')
                    a.capture('return', '打印机驱动.zip')
                else:
                    a.key('down')
                    a.key('enter', 'enter', 'down', 'enter')
                    a.wait_for('打印机.inf')
                    a.capture('folder', '打印机.inf')
                    a.key('space', 'down', 'space', 'f6')
                    a.wait_for('解压到')
                    a.paste('输出')
                    a.capture('extract', '输出')
                    a.key('enter')
                    a.wait_for('解压到 · 完成')
                    a.capture('result', '完成')
                    a.key('esc', 'back', 'back', 'back')
                    a.wait_for('打印机驱动.zip')
                    a.capture('return', '打印机驱动.zip')
                out = cwd / '输出'
                check_extract_output(out, ['打印机.cat', '打印机.inf'])
                for name, sha in expected.items():
                    assert hashlib.sha256((out / name).read_bytes()).hexdigest() == sha
                checks['extract_selected'] = True
                checks['content_match'] = True
                checks['return_to_archive'] = True

                # 地址历史与草稿取消（额外核对，不替代主流程）
                try:
                    if mouse:
                        a.click(80, 4)
                        a.wait_for('地址历史')
                        a.click_text('x64')
                        a.wait_absent('地址历史')
                        a.click(85, 4)
                        a.wait_for('打印机.cat')
                        a.capture('history', '打印机.cat')
                        for _ in range(3):
                            a.click(10, 4)
                            a.read(.25)
                        a.wait_for('打印机驱动.zip')
                        a.click_text('样本',min_y=3,max_y=3,last=True)
                        a.click_text('清空',max_y=3)
                        a.paste('草稿')
                        a.wait_for('草稿')
                        a.click_text('取消', max_y=4)
                        a.wait_absent('草稿')
                        a.capture('address_cancel', '打印机驱动.zip')
                    else:
                        a.key('ctrl-l')
                        a.paste('草稿')
                        a.wait_for('草稿')
                        a.key('esc')
                        a.wait_absent('草稿')
                        a.key('ctrl-l', 'down')
                        a.wait_for('地址历史')
                        a.key('end', 'enter')
                        a.wait_absent('地址历史')
                        a.key('enter')
                        a.wait_for('打印机.cat')
                        a.capture('history', '打印机.cat')
                        a.key('back', 'back', 'back')
                        a.wait_for('打印机驱动.zip')
                        a.capture('address_cancel', '打印机驱动.zip')
                    checks['address_history'] = True
                    checks['address_draft_cancel'] = True
                except AssertionError as exc:
                    missing.append('address_history_or_draft: ' + str(exc)[:160].replace('\n', ' | '))
                    checks['address_history'] = False
            finally:
                a.close()

        elif n == 2:
            make_source_tree(cwd)
            source_tree = tree(cwd / '素材')
            a = Terminal(cwd, env=env, prefix=prefix, root=root, counts=counts)
            def mark_both():
                if mouse:
                    a.click_mark('素材')
                    a.click_mark('说明.txt')
                else:
                    a.mark_by_name('素材')
                    a.mark_by_name('说明.txt')
            def clear_marks():
                a.menu(mouse, 2, 3, '取消全选')
                a.read(.2)
            def add_archive(fmt, output_name):
                if mouse:
                    a.click_button('添加')
                else:
                    a.key('f2')
                a.wait_for('添加到压缩包')
                if fmt == '7z':
                    if mouse:
                        a.click_field('压缩格式')
                        a.click_text('7z', last=True)
                        a.wait_for(output_name)
                    else:
                        a.key('tab', 'tab', 'tab', 'right')
                        a.wait_for(output_name)
                if mouse:
                    a.click_button('确定')
                else:
                    a.key_button('确定')
                a.wait_for('添加 · 完成', timeout=30)
                a.capture(f'add-{fmt}', '添加 · 完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
            def test_info_open(name, outname, archive_checks):
                if mouse:
                    # 定位当前包行后使用工具栏
                    a.click_text(name, min_y=6)
                    a.click_button('测试')
                else:
                    a.key('f7')
                a.wait_for('完整性测试')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('测试 · 完成', timeout=30)
                a.capture(f'test-{archive_checks}', '测试 · 完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                a.menu(mouse, 1, 6, '信息')
                a.wait_for('压缩包信息')
                a.capture(f'info-{archive_checks}', '压缩包信息')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                if mouse:
                    a.open_row(name)
                else:
                    a.key('enter')
                a.wait_for('素材')
                a.wait_for('说明.txt')
                a.capture(f'open-{archive_checks}', '素材')
                # 全选并解出到新目录
                if mouse:
                    a.click(2, 5)
                else:
                    a.key('ctrl-a')
                a.wait_for('已选 2 项')
                if mouse:
                    a.click_button('解压到')
                else:
                    a.key('f6')
                a.wait_for('解压到')
                a.fill_field(mouse, '目的地', outname)
                a.capture(f'extract-{archive_checks}', outname)
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('解压到 · 完成', timeout=30)
                a.capture(f'extracted-{archive_checks}', '完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                if mouse:
                    a.click(10, 4)
                else:
                    a.key('back')
                a.wait_for(name)
            try:
                a.capture('main', 'Taba')
                mark_both()
                add_archive('zip', '样本.zip')
                zpath = cwd / '样本.zip'
                assert zpath.is_file()
                with zipfile.ZipFile(zpath) as z:
                    names = set(z.namelist())
                    assert '说明.txt' in names and any(n.startswith('素材/') for n in names)
                    assert any(n.startswith('素材/空目录') for n in names)
                    for rel in ['素材/@文書.txt', '素材/日本語/こんにちは.txt', '素材/更多/分支/1 & [2].txt',
                                '素材/e\u0301-ö.txt', '说明.txt']:
                        assert z.read(rel) == (cwd / rel).read_bytes(), rel
                checks['zip_create'] = True
                checks['zip_entries_match'] = True
                test_info_open('样本.zip', '解出z', 'zip')
                assert (cwd / '解出z/说明.txt').read_bytes() == (cwd / '说明.txt').read_bytes()
                assert tree(cwd / '解出z/素材') == source_tree
                checks['zip_ui_test_info_open'] = True
                checks['zip_ui_extract_tree'] = True

                clear_marks()
                mark_both()
                add_archive('7z', '样本.7z')
                seven = cwd / '样本.7z'
                assert seven.read_bytes()[:6] == b'7z\xbc\xaf\x27\x1c'
                checks['7z_create'] = True
                test_info_open('样本.7z', '解出7', '7z')
                assert (cwd / '解出7/说明.txt').read_bytes() == (cwd / '说明.txt').read_bytes()
                assert tree(cwd / '解出7/素材') == source_tree
                checks['7z_ui_test_info_open'] = True
                checks['7z_ui_extract_tree'] = True

                # 重用包名应被拒绝，随后允许改名
                clear_marks()
                mark_both()
                zip_before = digest(zpath)
                if mouse:
                    a.click_button('添加')
                else:
                    a.key('f2')
                a.wait_for('添加到压缩包')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('目标包或分卷已存在')
                a.capture('duplicate-rejected', '目标包或分卷已存在')
                assert digest(zpath) == zip_before
                checks['duplicate_rejected'] = True
                a.fill_field(mouse, '文件名', '副本.zip')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('添加 · 完成', timeout=30)
                a.capture('renamed', '添加 · 完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                assert (cwd / '副本.zip').is_file()
                checks['rename_after_conflict'] = True
            finally:
                a.close()

        elif n == 3:
            make_large_zip(cwd / 'large.zip', 100000)
            target_text = ('安全なテキスト • Taba 说明\n' * 200).encode()
            a = Terminal(cwd, env=env, prefix=prefix, root=root, counts=counts)
            def goto_cwd():
                """回到样本目录（可能被上箭头带到了上级目录）。"""
                for _ in range(6):
                    if a.at_path(str(cwd)):
                        return
                    if a.has_entry('样本'):
                        if mouse:
                            a.open_row('样本')
                        else:
                            a.move_to('样本')
                            a.key('enter')
                        a.wait_for('样本')
                        a.read(.4)
                        continue
                    if mouse:
                        a.click(10, 4)
                    else:
                        a.key('back')
                    a.read(.45)
                raise AssertionError('无法回到样本目录\n' + a.text_screen())

            def open_large():
                goto_cwd()
                start=time.monotonic()
                a.loading_at=a.ready_at=None
                a.measure_open=True
                if mouse:
                    a.open_row('large.zip')
                else:
                    a.move_to('large.zip')
                    a.key('enter')
                a.wait_for('文書 ', timeout=90)
                a.measure_open=False
                if a.ready_at is None:raise RuntimeError('未观察到大包条目')
                peak=int(re.search(r'VmHWM:\s*(\d+)',Path(f'/proc/{a.process.pid}/status').read_text())[1])
                metric=dict(entries=100000,seconds=a.ready_at-start,peak_kib=peak,
                            loading=None if a.loading_at is None else a.loading_at-start)
                (output/'scale.json').write_text(json.dumps(metric))
                checks.update(timing=metric['seconds']>0,memory=peak>0)
                if a.loading_at and a.loading_at<a.ready_at:checks['saw_loading_indicator']=True
            def up_to_root():
                goto_cwd()
                a.wait_for('large.zip')
            try:
                a.capture('main', 'Taba')
                open_large()
                if mouse:
                    a.click_text('名称', max_y=5)
                else:
                    a.key('tab', 'tab', 'tab', 'tab', 'enter')
                a.read(.4)
                a.capture('sorted', '名称')
                if mouse:
                    a.wheel(20, 15, times=4)
                else:
                    a.key('pagedown')
                a.read(.3)
                a.capture('scrolled', 'Taba')
                checks['sort_and_scroll'] = True
                if mouse:
                    a.click_button('查找')
                else:
                    a.key('f3')
                a.wait_for('查找名称')
                a.paste('目标说明')
                a.capture('find-dialog', '目标说明')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('目标说明.txt', timeout=15)
                a.capture('found', '目标说明.txt')
                checks['recursive_find'] = True
                if mouse:
                    a.click_button('查看')
                else:
                    a.key('f4')
                a.wait_for('纯文本')
                if mouse:
                    a.click(89, 27)
                    a.click_button('复制')
                else:
                    a.key('pagedown', 'tab', 'enter', 'shift-tab')
                preview = a.capture('preview', '纯文本')
                assert '资料/日本語/目标说明.txt' in preview
                assert '安全なテキスト • Taba 说明' in preview
                assert '查找' in preview and '十六进制' in preview and '校验' in preview
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.wait_absent('纯文本')
                a.menu(mouse, 1, 7, '定位所在目录')
                a.wait_for('目标说明.txt')
                a.capture('located', '目标说明.txt')
                checks['preview_and_locate'] = True
                if mouse:
                    a.click_mark('目标说明.txt')
                else:
                    a.key('space')
                if mouse:
                    a.click_button('解压到')
                else:
                    a.key('f6')
                a.wait_for('解压到')
                a.fill_field(mouse, '目的地', '定位提取')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('解压到 · 完成', timeout=20)
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                out = cwd / '定位提取'
                check_extract_output(out, ['目标说明.txt'])
                assert (out / '目标说明.txt').read_bytes() == target_text
                checks['locate_single_extract'] = True
                up_to_root()

                # 打开大包后立即切回，核对迟到结果不改变位置
                try:
                    saw = checks.get('saw_loading_indicator',False)
                    if mouse:
                        y = a.find('large.zip', min_y=6)[1]
                        seq = (f'\x1b[<0;10;{y}M\x1b[<0;10;{y}m' * 2 +
                               '\x1b[<0;10;4M\x1b[<0;10;4m')
                        a.counts['mouse'] += 3
                        os.write(a.fd, seq.encode())
                    else:
                        a.move_to('large.zip')
                        a.key('enter', 'back')
                    end = time.monotonic() + 5
                    while time.monotonic() < end:
                        t = a.read(.08)
                        if '正在读取' in t:
                            saw = True
                    a.settle(.8)
                    title = a.screen.display[0]
                    assert '»' not in title, ('迟到结果把位置改回压缩包', title)
                    assert '文書 000000.txt' not in a.text_screen()
                    a.capture('cancel-index', 'Taba')
                    checks['late_result_does_not_move'] = True
                    if saw:
                        checks['saw_loading_indicator'] = True
                    else:
                        missing.append('loading_indicator_observed')
                except AssertionError as exc:
                    checks['late_result_does_not_move'] = False
                    missing.append('late_result_does_not_move: ' + str(exc)[:120].replace('\n', ' | '))
                    a.read(.5)
                goto_cwd()

                # 过滤、全选、提取不可见项不写入；反选/范围
                open_large()
                a.menu(mouse, 2, 7, '当前目录过滤')
                a.wait_for('查找名称')
                a.paste('000000')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('文書 000000.txt')
                a.capture('filtered', '文書 000000.txt')
                if mouse:
                    a.click(2, 5)
                else:
                    a.key('ctrl-a')
                a.wait_for('已选 1 项')
                if mouse:
                    a.click_button('解压到')
                else:
                    a.key('f6')
                a.wait_for('解压到')
                a.fill_field(mouse, '目的地', '筛选输出')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('解压到 · 完成', timeout=20)
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                check_extract_output(cwd / '筛选输出', ['文書 000000.txt'])
                assert (cwd / '筛选输出/文書 000000.txt').read_bytes() == b'0'
                checks['filter_all_hidden_not_written'] = True
                a.menu(mouse, 2, 8, '返回查找前')
                a.read(.4)
                a.menu(mouse, 2, 4, '反选')
                a.read(.5)
                a.capture('inverted', '已选')
                a.menu(mouse, 2, 3, '取消全选')
                a.read(.3)
                checks['invert_and_clear'] = True
                # 范围起止：从第 1 个文件到第 3 个文件（目录仍排最前）
                if mouse:
                    a.click(15, 8)  # pos2 = 文書 000000.txt
                    a.menu(mouse, 2, 5, '设置范围起点')
                    a.click(15, 10)  # pos4 = 文書 000002.txt
                    a.menu(mouse, 2, 6, '选择至当前行')
                else:
                    a.key('home', 'down', 'down')
                    a.menu(mouse, 2, 5, '设置范围起点')
                    a.key('down', 'down')
                    a.menu(mouse, 2, 6, '选择至当前行')
                a.wait_for('已选 3 项')
                if mouse:
                    a.click_button('解压到')
                else:
                    a.key('f6')
                a.wait_for('解压到')
                a.fill_field(mouse, '目的地', '范围输出')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('解压到 · 完成', timeout=20)
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                names = sorted(p.name for p in (cwd / '范围输出').iterdir()) if (cwd / '范围输出').exists() else []
                assert len(names) == 3, names
                for name in names:
                    num = name.split()[1].split('.')[0]
                    assert (cwd / '范围输出' / name).read_bytes() == str(int(num)).encode(), name
                checks['anchor_range_extract'] = True
            finally:
                a.close()

        elif n == 4:
            (cwd / '删除副本.zip').write_bytes(fixture.read_bytes())
            (cwd / fixture.name).write_bytes(fixture.read_bytes())
            data = random.Random(42).randbytes(32 * 1024 * 1024)
            (cwd / '随机数据.bin').write_bytes(data)
            data_sha = hashlib.sha256(data).hexdigest()
            driver_before = digest(cwd / fixture.name)
            delete_before = digest(cwd / '删除副本.zip')
            a = Terminal(cwd, env=env, prefix=prefix, root=root, secrets=[secret], counts=counts)
            def go_root():
                for _ in range(6):
                    if a.at_path(str(cwd)):
                        break
                    if a.has_entry('样本'):
                        if mouse:
                            a.open_row('样本')
                        else:
                            a.move_to('样本')
                            a.key('enter')
                        a.wait_for('样本')
                        a.read(.4)
                        continue
                    if mouse:
                        a.click(10, 4)
                    else:
                        a.key('back')
                    a.read(.45)
                a.wait_for('随机数据.bin')
            try:
                a.capture('main', 'Taba')
                # 4.1 两次确认取消，再确认删除
                if mouse:
                    a.open_row('删除副本.zip')
                else:
                    a.key('enter')
                a.wait_for('Drivers')
                if mouse:
                    a.open_row('Drivers')
                else:
                    a.key('enter')
                a.wait_for('x64')
                if mouse:
                    a.open_row('x64')
                else:
                    a.key('down', 'enter')
                a.wait_for('打印机.inf')
                if mouse:
                    a.click_mark('打印机.inf')
                    a.click_button('删除')
                else:
                    a.mark_by_name('打印机.inf')
                    a.key('delete')
                a.wait_for('从压缩包移除')
                if mouse:
                    a.click_button('确认删除')
                else:
                    a.key('tab', 'enter')
                a.wait_for('再次确认删除')
                if mouse:
                    a.click_button('取消')
                else:
                    a.key('enter')
                a.wait_for('从压缩包移除')
                if mouse:
                    a.click_button('取消')
                else:
                    a.key('esc')
                a.wait_absent('从压缩包移除')
                assert digest(cwd / '删除副本.zip') == delete_before
                checks['delete_cancel_preserves'] = True
                if mouse:
                    a.click_button('删除')
                else:
                    a.key('delete')
                a.wait_for('从压缩包移除')
                if mouse:
                    a.click_button('确认删除')
                    a.click_button('确认删除')
                else:
                    a.key('tab', 'enter', 'tab', 'enter')
                a.wait_for('删除 · 完成', timeout=20)
                a.capture('deleted', '删除 · 完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                with zipfile.ZipFile(cwd / '删除副本.zip') as z:
                    names = set(z.namelist())
                    assert 'Drivers/x64/打印机.inf' not in names
                    assert 'Drivers/arm64/打印机.inf' in names
                assert digest(cwd / fixture.name) == driver_before
                checks['delete_confirm_scope'] = True
                go_root()

                a.menu(mouse, 2, 3, '取消全选')
                # 4.2 加密分卷 7z，暂停/继续
                if mouse:
                    a.click_mark('随机数据.bin')
                    a.click_button('添加')
                else:
                    a.mark_by_name('随机数据.bin')
                    a.key('f2')
                a.wait_for('添加到压缩包')
                if mouse:
                    a.click_field('压缩格式')
                    a.click_text('7z', last=True)
                    a.capture('selected-format')
                    a.wait_for('随机数据.7z')
                    a.click_text('更多选项')
                else:
                    a.key('tab', 'tab', 'tab', 'right')
                    a.wait_for('随机数据.7z')
                    a.key('tab', 'tab', 'enter')
                a.wait_for('字典、分卷与密码')
                if mouse:
                    a.click_field('字典上限')
                    a.click_text('1 MiB', last=True)
                    a.click_field('分卷大小')
                    a.click_text('自定义', last=True)
                    a.click_field('自定义容量')
                    a.paste('8')
                    a.click_field('设置密码')
                    a.paste(secret)
                    a.click_field('确认密码')
                    a.paste(secret)
                    a.click_field('加密文件名')
                    a.capture('advanced', '1 MiB')
                    a.click_button('确定')
                    a.click_button('确定')
                else:
                    a.key('right', 'right')
                    a.key('tab', 'right', 'right', 'right', 'right')
                    a.key('tab')
                    a.paste('8')
                    a.key('tab', 'tab')
                    a.paste(secret)
                    a.key('tab')
                    a.paste(secret)
                    a.key('tab', 'tab', 'space')
                    a.capture('advanced', '1 MiB')
                    a.key_button('确定')
                    a.wait_for('压缩预设')
                    a.key('\x1b[5;5~')
                    a.wait_for('删除源文件')
                    assert any('[ ]' in line and '删除源文件' in line for line in a.text_screen().splitlines())
                    a.key('\x1b[6;5~')
                    a.wait_for('后台提交')
                    a.key_button('确定')
                a.wait_for('任务进度', timeout=15)
                if mouse:
                    a.click_button('暂停')
                else:
                    a.key('left', 'left', 'space')
                a.wait_for('已暂停', timeout=15)
                a.capture('paused', '已暂停')
                before = a.text_screen()
                m = re.search(r'读写 ([^\s]+)', before)
                after = a.read(1.1)
                m2 = re.search(r'读写 ([^\s]+)', after)
                if m and m2:
                    assert m.group(1) == m2.group(1), (m.group(1), m2.group(1))
                    checks['pause_bytes_stable'] = True
                else:
                    missing.append('pause_bytes_not_parsed')
                if mouse:
                    a.click_button('继续')
                else:
                    a.key('space')
                a.wait_for('添加 · 完成', timeout=60)
                a.capture('added', '添加 · 完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                parts = sorted(cwd.glob('随机数据.7z.*'))
                assert len(parts) >= 3, [p.name for p in parts]
                assert all(p.stat().st_size == 8 * 1024 * 1024 for p in parts[:-1])
                assert 0 < parts[-1].stat().st_size <= 8 * 1024 * 1024
                checks['encrypted_split_volumes'] = True
                # CLI 复核头加密与内容
                def cli(*args, input_bytes=b'', code=0):
                    p = sp.run([exe, *args, '--json'], cwd=cwd, env=env, input=input_bytes,
                               capture_output=True, timeout=90)
                    assert p.returncode == code, (args, p.returncode, p.stderr)
                    assert secret.encode() not in p.stdout + p.stderr
                    return json.loads(p.stdout)
                no_pass = cli('list', parts[0].name, code=1)
                assert no_pass['error']['code'] == 'password_required', no_pass
                out_check = cwd / '校验'
                cli('extract', parts[0].name, '--dest', str(out_check), '--password-stdin',
                    input_bytes=(secret + '\n').encode())
                assert digest(out_check / '随机数据.bin') == data_sha
                checks['header_encrypted_and_content'] = True

                # 4.3 错密重试、冲突改名、缺卷提示
                a.wait_for('随机数据.7z.001')
                if mouse:
                    a.open_row('随机数据.7z.001')
                else:
                    a.move_to('随机数据.7z.001')
                    a.key('enter')
                a.wait_for('请输入密码')
                a.paste('wrong-secret')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('请重试密码')
                a.capture('wrong-password', '请重试密码')
                a.paste(secret)
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('随机数据.bin')
                a.capture('opened', '随机数据.bin')
                checks['wrong_password_retry'] = True
                # 测试整包
                if mouse:
                    a.click_button('测试')
                else:
                    a.key('f7')
                a.wait_for('完整性测试')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('请输入密码')
                a.paste(secret)
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('测试 · 完成', timeout=30)
                a.capture('test', '测试 · 完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                # 解压冲突：改名
                if mouse:
                    a.click_mark('随机数据.bin')
                    a.click_button('解压到')
                else:
                    a.key('space', 'f6')
                a.wait_for('解压到')
                a.fill_field(mouse, '目的地', '.')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('请输入密码')
                a.paste(secret)
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('文件冲突')
                a.capture('conflict', '文件冲突')
                if mouse:
                    a.click_button('自动改名')
                else:
                    a.key('tab', 'tab', 'enter')
                a.wait_for('解压到 · 完成', timeout=30)
                a.capture('conflict-renamed', '完成')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.settle()
                renamed = cwd / '随机数据 (1).bin'
                assert renamed.is_file() and digest(renamed) == data_sha
                assert digest(cwd / '随机数据.bin') == data_sha
                checks['conflict_rename'] = True
                # 跳过与冲突取消
                for branch in ['skip', 'cancel']:
                    if mouse:
                        a.click_button('解压到')
                    else:
                        a.key('f6')
                    a.wait_for('解压到')
                    a.fill_field(mouse, '目的地', '.')
                    if mouse:
                        a.click_button('确定')
                    else:
                        a.key('enter')
                    a.wait_for('请输入密码')
                    a.paste(secret)
                    if mouse:
                        a.click_button('确定')
                    else:
                        a.key('enter')
                    a.wait_for('文件冲突')
                    if branch == 'skip':
                        if mouse:
                            a.click_button('跳过')
                        else:
                            a.key('tab', 'enter')
                        a.wait_for('解压到 · 部分完成', timeout=30)
                        a.capture('skip', '完成 0   跳过 1   改名 0   失败 0')
                    else:
                        if mouse:
                            a.click_button('取消')
                        else:
                            a.key('enter')
                        a.wait_for('解压到 · 已取消', timeout=30)
                    if mouse:
                        a.click_button('关闭')
                    else:
                        a.key('enter')
                    a.read(.3)
                    assert digest(cwd / '随机数据.bin') == data_sha
                checks['conflict_skip_and_cancel'] = True
                # 缺卷提示
                miss = cwd / '缺卷'
                miss.mkdir()
                for p in [parts[0], parts[2]]:
                    (miss / p.name).write_bytes(p.read_bytes())
                # 返回根目录并进入缺卷
                go_root()
                a.wait_for('缺卷')
                if mouse:
                    a.open_row('缺卷')
                else:
                    a.move_to('缺卷')
                    a.key('enter')
                a.wait_for(parts[0].name)
                if mouse:
                    a.open_row(parts[0].name)
                else:
                    a.move_to(parts[0].name)
                    a.key('enter')
                # 数字卷缺口可在密码提示前发现。
                view=a.wait_for(predicate=lambda t: '缺少数字分卷' in t or '请输入密码' in t)
                if '请输入密码' in view:
                    a.paste(secret)
                    if mouse:a.click_button('确定')
                    else:a.key('enter')
                a.wait_for('缺少数字分卷', timeout=20)
                view = a.capture('missing-volume', '缺少数字分卷')
                assert '.002' in view
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                a.read(.3)
                checks['missing_volume_message'] = True
                a.wait_absent('操作未完成')
                if mouse:
                    a.click(10, 4)
                else:
                    a.key('back')
                a.capture('after-missing')
                a.wait_for('随机数据.bin')

                # 给快速 ZIP 建包留出真实暂停窗口；不改变此前加密分卷样本。
                cancel_source = cwd / '取消样本.bin'
                with cancel_source.open('xb') as stream:
                    for _ in range(4):
                        stream.write((cwd / '随机数据.bin').read_bytes())
                cancel_digest = digest(cancel_source)
                if mouse:
                    a.click_text('刷新',max_y=4)
                else:
                    a.key('f5')
                a.wait_for(cancel_source.name)
                # 4.4 取消新建
                a.menu(mouse, 2, 3, '取消全选')
                if mouse:
                    a.click_mark(cancel_source.name)
                    a.click_button('添加')
                else:
                    a.mark_by_name(cancel_source.name)
                    a.key('f2')
                a.wait_for('添加到压缩包')
                if mouse:
                    a.click_button('确定')
                else:
                    a.key('enter')
                a.wait_for('任务进度', timeout=15)
                if mouse:
                    a.click_button('暂停')
                else:
                    a.key('left', 'left', 'space')
                a.wait_for('已暂停', timeout=15)
                a.capture('cancel-paused', '已暂停')
                if mouse:
                    a.click_button('取消任务')
                else:
                    a.key('right', 'right', 'right', 'space')
                a.wait_for('添加 · 已取消', timeout=30)
                a.capture('cancelled', '已取消')
                if mouse:
                    a.click_button('关闭')
                else:
                    a.key('enter')
                assert not (cwd / '取消样本.zip').exists()
                assert digest(cancel_source) == cancel_digest
                assert not (cwd / '随机数据.zip').exists()
                assert digest(cwd / '随机数据.bin') == data_sha
                assert not list(cwd.glob('.taba-*'))
                checks['cancel_create_clean'] = True
            finally:
                a.close()
        else:
            raise SystemExit(f'未知场景 {n}')

    for k in ['extract_selected', 'content_match', 'return_to_archive']:
        if n == 1 and k not in checks:
            checks[k] = False
    status = 'passed' if checks and all(checks.values()) and not missing else ('partial' if any(checks.values()) else 'failed')
    result = {'route': route, 'scenario': n, 'status': status, 'host': 'isolated PTY',
              'elf': digest(exe), 'checks': checks, 'missing': missing, **counts}
    (output / f'{route}-s{n}.json').write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(result, ensure_ascii=False))


if __name__ != "__main__":
    pass
elif mode in LEGACY:
    run_legacy()
elif mode in ROUTES:
    if scenario not in (1, 2, 3, 4):
        raise SystemExit('场景号应为 1–4')
    tui_scenario(mode, scenario)
else:
    raise SystemExit(f'未知模式 {mode}')
