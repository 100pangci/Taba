"""Real Linux TUI/GPUI tab acceptance for Taba.

Usage:
  .venv/bin/python -I scripts/verify_tab_ui.py <taba> <out> tui
  .venv/bin/python -I scripts/verify_tab_ui.py <taba> <out> gui [x11|xwayland|wayland]

The GUI routes always run under scripts/isolated-kde.sh. When invoked outside
that script they re-enter themselves through it, so the host desktop is never
used. Every run creates only synthetic temporary data and writes anonymized
JSON evidence without paths, user names or host names. Existing evidence is
never overwritten.
"""
import getpass
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import socket
import subprocess as sp
import sys
import tempfile
import time
import zipfile


ZIP_FILES = {
    'ColorPatch.cat': b'lower-cat-payload',
    'ColorPatch.inf': b'lower-inf-payload',
    'PrintCore.CAT': b'upper-cat-payload',
    'PrintCore.INF': b'upper-inf-payload',
    'ReadMe.TXT': b'excluded-readme-payload',
}
MATCHED = ['ColorPatch.cat', 'ColorPatch.inf', 'PrintCore.CAT', 'PrintCore.INF']
MANAGE_FILES = {
    'cut-src/a.txt': b'cut-a',
    'cut-src/b.txt': b'cut-b',
    'cut-dst/stay.txt': b'stay-sentinel',
    'drag-src/payload.txt': b'drag-payload',
    'drag-dst/keep-drag.txt': b'drag-keep-sentinel',
}
TUI_MENUS = ['文件', '命令', '工具', '选项', '帮助', '标签']
GUI_TAB_COMMANDS = [
    'NewTab', 'DuplicateTab', 'CloseTab', 'ReopenTab', 'PrevTab', 'NextTab',
    'TabLeft', 'TabRight', 'DetachTab', 'Tree', 'Favorite', 'Favorites',
    'SaveSession', 'RestoreSession',
]
TUI_TAB_LABELS = [
    '新建标签页', '复制标签页', '关闭标签页', '恢复关闭的标签页',
    '上一标签页', '下一标签页', '向左移动标签', '向右移动标签',
    '目录树', '添加或移除收藏', '收藏夹', '保存标签会话', '恢复标签会话',
]
GLOB_QUERY = 'glob:*.cat;*.inf'


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def tree_snapshot(root):
    result = {}
    for path in sorted(Path(root).rglob('*')):
        rel = path.relative_to(root).as_posix()
        if path.is_dir():
            result[rel + '/'] = 'dir'
        else:
            result[rel] = sha256(path.read_bytes())
    return result


def build_fixture(work, manage):
    work.mkdir(parents=True, exist_ok=True)
    files = {}
    files['target/keep.txt'] = b'keep-sentinel'
    files['third/anchor.txt'] = b'anchor-sentinel'
    if manage:
        files.update(MANAGE_FILES)
    for rel, data in files.items():
        path = work / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    with zipfile.ZipFile(work / 'printer-driver.zip', 'w', zipfile.ZIP_DEFLATED) as archive:
        for name, data in ZIP_FILES.items():
            archive.writestr('Drivers/Win64/' + name, data)
    snapshot = tree_snapshot(work)
    # Only stable synthetic relative names and digests are recorded.
    return {k: v for k, v in snapshot.items() if not k.endswith('/')}


def fixture_order(work):
    """Return the deterministic browser row order (the '..' row is position 0)."""
    items = []
    for path in Path(work).iterdir():
        if path.name == 'printer-driver.zip':
            continue
        items.append((not path.is_dir(), path.name, path))
    items.append((True, 'printer-driver.zip', work / 'printer-driver.zip'))
    return [name for _, name, _ in sorted(items, key=lambda item: (item[0], item[1]))]


class Evidence:
    def __init__(self, exe, out, mode, backend, manage):
        self.exe = Path(exe).resolve(strict=True)
        self.out = Path(out).resolve()
        self.mode = mode
        self.backend = backend
        self.steps = []
        self.failed = False
        self.errors = []
        self.work = None
        self.manage = manage

    def step(self, name, fn):
        try:
            detail = fn()
        except Exception as exc:
            self.failed = True
            message = self.clean(f'{type(exc).__name__}: {exc}')
            self.steps.append({'name': name, 'ok': False, 'detail': message})
            self.errors.append(message)
            print(f'  ✗ {name}: {message}', flush=True)
            raise
        if detail is None:
            detail = {}
        self.steps.append({'name': name, 'ok': True, 'detail': detail})
        summary = detail.get('summary', '通过') if isinstance(detail, dict) else '通过'
        print(f'  ✓ {name}: {summary}', flush=True)
        return detail

    def clean(self, text):
        text = str(text)
        replacements = []
        if self.work is not None:
            replacements.extend([
                (str(self.work.parent), '<sample>'),
                (str(self.work), '<sample>'),
            ])
            parent = self.work.parent
            while parent not in (Path('/tmp'), Path('/var/tmp'), Path('/')):
                if parent.name not in {'tmp', 'work', 'clients', 'run'}:
                    replacements.append((parent.name, '<sample>'))
                parent = parent.parent
        replacements.extend([
            (str(self.exe), '<executable>'),
            (str(self.out), '<evidence>'),
            (str(Path.home()), '<home>'),
        ])
        for old, new in sorted(replacements, key=lambda pair: -len(pair[0])):
            if old:
                text = text.replace(old, new)
        for value, replacement in [
            (getpass.getuser(), '<user>'),
            (socket.gethostname(), '<host>'),
        ]:
            if value:
                text = re.sub(
                    rf'(?<![A-Za-z0-9_.-]){re.escape(value)}(?![A-Za-z0-9_.-])',
                    replacement, text)
        return text

    def write(self):
        self.out.mkdir(mode=0o700, parents=True, exist_ok=True)
        stem = f'tab-ui-{self.mode}'
        if self.mode == 'gui':
            stem += f'-{self.backend}'
        path = self.out / (stem + '.json')
        index = 2
        while path.exists():
            path = self.out / f'{stem}-{index}.json'
            index += 1
        summary = [
            ('通过' if step['ok'] else '失败') + ' ' + step['name'] + ': '
            + (step['detail'].get('summary', '') if isinstance(step['detail'], dict) else '')
            for step in self.steps
        ]
        payload = {
            'status': 'passed' if self.steps and not self.failed else 'failed',
            'mode': self.mode,
            'backend': self.backend,
            'executable_sha256': sha256(self.exe.read_bytes()),
            'fixture': {
                'entry_count': len(ZIP_FILES),
                'matched': MATCHED,
                'excluded': ['ReadMe.TXT'],
                'query': GLOB_QUERY,
                'manage': self.manage,
            },
            'steps': self.steps,
            'errors': self.errors,
            'summary': summary,
        }

        def clean_obj(obj):
            if isinstance(obj, dict):
                return {clean_key(k): clean_obj(v) for k, v in obj.items()}
            if isinstance(obj, list):
                return [clean_obj(v) for v in obj]
            if isinstance(obj, str):
                return self.clean(obj)
            return obj

        def clean_key(key):
            return self.clean(key) if isinstance(key, str) else key

        payload = clean_obj(payload)
        with path.open('x', encoding='utf-8') as output:
            json.dump(payload, output, ensure_ascii=False, indent=2)
            output.write('\n')
        return path, summary


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# ---------------------------------------------------------------------------
# TUI route
# ---------------------------------------------------------------------------

def run_tui(exe, out, evidence):
    pty = load_module('pty_linux', Path(__file__).with_name('pty_linux.py'))
    pty.exe = Path(exe).resolve(strict=True)
    pty.output = Path(out).resolve()
    pty.mode = 'tui'

    with tempfile.TemporaryDirectory(prefix='taba-tab-ui-') as tmp:
        root = Path(tmp)
        work = root / 'work'
        evidence.work = work
        work.mkdir()
        (root / 'run').mkdir()
        evidence.step('fixture', lambda: {
            'summary': f'合成打印机驱动 ZIP ({len(ZIP_FILES)} 项), 目标与哨兵目录',
            'files': build_fixture(work, manage=False),
        })
        env = pty.base_env(root)
        for key in ['DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS',
                    'XAUTHORITY', 'XDG_ACTIVATION_TOKEN']:
            env.pop(key, None)
        pty.env = env
        term = pty.Terminal(work, env=env, root=root)

        def lines(delay=.12):
            return term.read(delay).splitlines()

        def screen():
            return term.text_screen()

        def wait_screen(predicate, label, timeout=12):
            end = time.monotonic() + timeout
            while time.monotonic() < end:
                if predicate(screen()):
                    return screen()
                term.read(.08)
            visible = evidence.clean(screen())
            raise AssertionError(f'timeout waiting for {label}\n{visible}')

        def header():
            for i, line in enumerate(lines()):
                if '名称' in line and '大小' in line:
                    return i
            raise AssertionError('list header not visible')

        def row_pos(name):
            term.read(.15)
            rows = screen().splitlines()
            h = None
            for i, line in enumerate(rows):
                if '名称' in line and '大小' in line:
                    h = i
                    break
            if h is None:
                raise AssertionError('list header not visible')
            for i in range(h + 2, len(rows)):
                if name in rows[i]:
                    return i - h - 1
            raise AssertionError(f'entry not visible: {name}')

        def enter_name(name):
            wait_screen(lambda text: name in text, f'entry {name}')
            pos = row_pos(name)
            term.key('home', *(['down'] * pos), 'enter')
            term.read(.45)
            wait_screen(lambda text: '名称' in text, 'listing header')

        def tab_strip_line():
            rows = screen().splitlines()
            h = None
            for i, line in enumerate(rows):
                if '名称' in line and '大小' in line:
                    h = i
                    break
            if h is None:
                return None, None
            for i in range(0, h):
                line = rows[i]
                if '×' in line and '+' in line and '历史' not in line:
                    return i, line
            return None, None

        def raw(data, delay=.45):
            os.write(term.fd, data)
            return term.read(delay)

        try:
            def check_launch():
                wait_screen(lambda text: 'printer-driver.zip' in text, 'initial listing')
                rows = lines(.2)
                menu_line = next(line for line in rows if '文件' in line and '操作' in line)
                labels = [name for _, name in sorted(
                    (menu_line.find(name), name) for name in TUI_MENUS
                    if name in menu_line)]
                if labels != TUI_MENUS:
                    raise AssertionError(
                        f'expected six main menus including 标签, observed {labels}')
                h = header()
                strip_present = tab_strip_line()[0] is not None
                if strip_present:
                    raise AssertionError('tab strip visible with one tab')
                return {
                    'summary': '六个主菜单含“标签”，单标签无标签栏',
                    'menu_labels': labels,
                    'header_row': h,
                    'tab_strip_present': strip_present,
                }

            evidence.step('launch_menu', check_launch)
            h_single = evidence.steps[-1]['detail']['header_row']

            def check_menu():
                term.key('f9')
                wait_screen(lambda text: '打开…' in text, 'file menu')
                for _ in range(5):
                    term.key('right')
                    term.read(.15)
                text = wait_screen(
                    lambda value: '新建标签页' in value, 'tabs menu')
                missing = [label for label in TUI_TAB_LABELS if label not in text]
                if missing:
                    raise AssertionError(f'missing tab menu items: {missing}')
                if '拆到新窗口' in text:
                    raise AssertionError('TUI should not offer desktop detach')
                term.key('right')
                text = wait_screen(lambda value: '打开…' in value, 'wrap to file menu')
                term.key('esc')
                term.read(.2)
                return {
                    'summary': 'F9 右移 5 次进入第 6 个“标签”菜单，再右移回绕到“文件”',
                    'items': len(TUI_TAB_LABELS),
                    'wrap_to_file': '打开…' in text,
                }

            evidence.step('tabs_menu', check_menu)

            def check_filter():
                enter_name('printer-driver.zip')
                enter_name('Drivers')
                enter_name('Win64')
                wait_screen(
                    lambda text: all(name in text for name in ZIP_FILES),
                    'all source files')
                term.key('f3')
                wait_screen(lambda text: '查找名称' in text, 'filter field')
                term.key(*GLOB_QUERY)
                term.key('enter')
                text = wait_screen(
                    lambda value: '递归查找' in value and all(n in value for n in MATCHED),
                    'glob filtered view')
                if 'ReadMe.TXT' in text:
                    raise AssertionError('TXT file leaked through glob filter')
                if not re.search(r'4 文件', text):
                    raise AssertionError('filtered count is not 4 files')
                h = header()
                matches = []
                for line in text.splitlines()[h + 2:h + 6]:
                    for name in MATCHED:
                        if name in line:
                            matches.append(name)
                if sorted(matches) != sorted(MATCHED):
                    raise AssertionError(f'unexpected filtered rows: {matches}')
                return {
                    'summary': 'glob:*.cat;*.inf 匹配 4 项 (CAT/INF 大小写均匹配，TXT 排除)',
                    'query': GLOB_QUERY,
                    'matched': sorted(matches),
                    'excluded': ['ReadMe.TXT'],
                }

            evidence.step('glob_filter', check_filter)

            def check_select():
                term.key('home', 'down', 'space', 'down', 'space')
                wait_screen(lambda text: '已选 2 项' in text, 'keyboard marks')
                h = header()
                # Two rows via real SGR mouse clicks on the mark column.
                term.click(3, h + 5)
                term.click(3, h + 6)
                text = wait_screen(lambda value: '已选 4 项' in value, 'four marks')
                rows = text.splitlines()
                marked_rows = [name for name in MATCHED
                               if any(name in rows[i] and '[x]' in rows[i]
                                      for i in range(h + 2, h + 6))]
                if len(marked_rows) != 4:
                    raise AssertionError('not all four filtered rows show [x]')
                return {
                    'summary': '键盘 Space + 鼠标勾选 4 项，状态 已选 4 项',
                    'keyboard_rows': 2,
                    'mouse_rows': 2,
                    'marked': 4,
                }

            evidence.step('multi_select', check_select)

            def check_copy():
                before = tree_snapshot(work / 'target')
                term.key('ctrl-c')
                wait_screen(lambda text: '本次会话复制' in text, 'session copy status')
                if not tree_snapshot(work / 'target') == before:
                    raise AssertionError('target changed before confirmation')
                return {
                    'summary': 'Ctrl+C 生成会话复制选区，尚未写入目标目录',
                    'session_copy': True,
                    'target_unchanged': True,
                }

            evidence.step('copy_session', check_copy)

            def check_new_tab():
                raw(b'\x14', .8)
                text = wait_screen(lambda value: 'printer-driver.zip' in value
                                   and tab_strip_line()[0] is not None, 'new disk tab')
                row, strip = tab_strip_line()
                if 'Win64' not in strip or work.name not in strip:
                    raise AssertionError(f'unexpected tab strip labels: {strip}')
                h = header()
                if h != h_single + 1:
                    raise AssertionError(
                        f'address row did not shift by one: {h_single} -> {h}')
                if str(work) not in text.splitlines()[0]:
                    raise AssertionError('new tab is not at archive disk directory')
                return {
                    'summary': 'Ctrl+T 新建磁盘目录标签，出现标签栏并使地址栏下移一行',
                    'header_before': h_single,
                    'header_after': h,
                    'tabs_visible': 2,
                    'at_archive_directory': True,
                }

            evidence.step('ctrl_t_new_tab', check_new_tab)

            def check_extract():
                enter_name('target')
                wait_screen(lambda text: str(work / 'target') in text and 'keep.txt' in text,
                            'target directory')
                before_files = tree_snapshot(work / 'target')
                term.key('ctrl-v')
                text = wait_screen(
                    lambda value: '解压到' in value and '已选条目' in value
                    and '4 项' in value
                    and 'printer-driver.zip' in re.sub(r'[\s│]+', '', value),
                    'extract confirmation dialog')
                dialog_line = next(line.strip() for line in text.splitlines()
                                   if '已选条目' in line)
                term.key('enter')
                text = wait_screen(
                    lambda value: '解压到 · 完成' in value and '完成 4' in value,
                    'extract completion', timeout=18)
                completed = [name for name in MATCHED if name in text]
                if len(completed) != 4:
                    raise AssertionError('completion dialog does not list all 4 files')
                after = tree_snapshot(work / 'target')
                expected = {k: v for k, v in after.items()
                            if k == 'keep.txt' or k in MATCHED}
                if set(after) - {'keep.txt/'} != {'keep.txt'} | set(MATCHED):
                    raise AssertionError(f'unexpected target contents: {list(after)}')
                if after.get('keep.txt') != before_files.get('keep.txt'):
                    raise AssertionError('keep.txt sentinel changed')
                for name in MATCHED:
                    if after.get(name) != sha256(ZIP_FILES[name]):
                        raise AssertionError(f'extracted bytes differ for {name}')
                if 'ReadMe.TXT' in after:
                    raise AssertionError('excluded file was extracted')
                term.key('esc')
                wait_screen(lambda value: '完成 4' not in value, 'close result dialog')
                return {
                    'summary': 'Ctrl+V 经解压确认后落盘 4 个驱动文件，哨兵与 ZIP 未变',
                    'dialog_selection': evidence.clean(dialog_line),
                    'completed': 4,
                    'files': expected,
                    'sentinels_unchanged': True,
                }

            evidence.step('ctrl_v_extract', check_extract)

            def check_return():
                raw(b'\x1bp', .6)
                text = wait_screen(
                    lambda value: '递归查找' in value and GLOB_QUERY in value
                    and all(name in value for name in MATCHED) and 'ReadMe.TXT' not in value
                    and '已选 4 项' in value, 'archive filter and marks preserved')
                if 'printer-driver.zip' not in text.splitlines()[0] or 'Win64' not in text.splitlines()[0]:
                    raise AssertionError('archive position not preserved after Alt+P')
                raw(b'\x1bn', .6)
                text = wait_screen(
                    lambda value: str(work / 'target') in value and 'keep.txt' in value
                    and '已选 0 项' in value, 'alt-n target tab')
                term.key('f5')
                text = wait_screen(
                    lambda value: all(name in value for name in MATCHED) and 'keep.txt' in value
                    and '5 文件' in value, 'refreshed target listing')
                return {
                    'summary': 'Alt+P 返回归档保留过滤位置与 4 项多选；Alt+N 切到目标并刷新出 5 文件',
                    'archive_rows': 4,
                    'archive_marked': 4,
                    'filter_preserved': True,
                    'target_files_visible': 5,
                    'target_marked': 0,
                }

            evidence.step('alt_p_n_preserve', check_return)

            def check_mouse_tabs():
                row, strip = tab_strip_line()
                if row is None:
                    raise AssertionError('tab strip missing before mouse switch')
                col2 = strip.find('2 target')
                if col2 < 0:
                    col2 = strip.find('target')
                term.click(col2 + 2, row + 1)
                wait_screen(lambda value: str(work / 'target') in value.splitlines()[0],
                            'mouse click second tab')
                row, strip = tab_strip_line()
                col1 = strip.find('1 Win64')
                if col1 < 0:
                    col1 = strip.find('Win64')
                term.click(col1 + 2, row + 1)
                text = wait_screen(
                    lambda value: 'printer-driver.zip' in value.splitlines()[0]
                    and '已选 4 项' in value and '递归查找' in value,
                    'mouse click first tab')
                return {
                    'summary': '真实 SGR 鼠标点击标签栏可双向切页并保留归档选区',
                    'mouse_switches': 2,
                    'archive_marked': 4,
                }

            evidence.step('mouse_tab_switch', check_mouse_tabs)

            def check_close_reopen():
                raw(b'\x17', .6)
                text = wait_screen(
                    lambda value: str(work / 'target') in value
                    and tab_strip_line()[0] is None, 'ctrl-w close archive tab')
                if header() != h_single:
                    raise AssertionError('header did not move back after closing a tab')
                if '已选 4 项' in text:
                    raise AssertionError('closed selection still visible')
                raw(b'\x1br', .7)
                text = wait_screen(
                    lambda value: tab_strip_line()[0] is not None
                    and 'printer-driver.zip' in value.splitlines()[0]
                    and '已选 4 项' in value and '递归查找' in value
                    and all(name in value for name in MATCHED),
                    'alt-r reopen archive tab')
                if header() != h_single + 1:
                    raise AssertionError('tab row did not return after reopening')
                row, strip = tab_strip_line()
                if 'Win64' not in strip or 'target' not in strip:
                    raise AssertionError(f'reopened tab strip incomplete: {strip}')
                return {
                    'summary': 'Ctrl+W 关闭当前页并移除标签栏；Alt+R 恢复原位置、过滤和 4 项多选',
                    'after_close_tabs': 1,
                    'after_close_header': h_single,
                    'after_reopen_tabs': 2,
                    'after_reopen_header': h_single + 1,
                    'reopened_marked': 4,
                    'filter_preserved': True,
                }

            evidence.step('ctrl_w_alt_r', check_close_reopen)

            def check_finish():
                term.key('f9')
                wait_screen(lambda value: '打开…' in value, 'file menu')
                for _ in range(5):
                    term.key('right')
                    term.read(.15)
                text = wait_screen(lambda value: '新建标签页' in value, 'tabs menu again')
                if '关闭标签页' not in text or '恢复关闭的标签页' not in text:
                    raise AssertionError('tab menu missing close or reopen entries')
                term.key('esc')
                term.read(.2)
                term.key('f10')
                code = term.process.wait(timeout=6)
                if code != 0:
                    raise AssertionError(f'TUI exited with {code}')
                term.close()
                return {
                    'summary': '标签菜单可再次打开，F10 正常退出 (code 0)',
                    'exit_code': code,
                }

            evidence.step('exit', check_finish)
        finally:
            if term.process.poll() is None:
                term.process.kill()
                term.process.wait()
            try:
                os.close(term.fd)
            except OSError:
                pass


# ---------------------------------------------------------------------------
# GPUI route
# ---------------------------------------------------------------------------

def run_gui(exe, out, backend, evidence):
    if os.environ.get('TABA_VIRTUAL_KWIN') != '1':
        command = [
            'bash', str(Path(__file__).with_name('isolated-kde.sh')),
            sys.executable, '-I', str(Path(__file__).resolve()),
            str(exe), str(out), 'gui', backend,
        ]
        return sp.call(command)

    lab = load_module('desktop_linux', Path(__file__).with_name('desktop_linux.py'))

    def parse_layout(text):
        fields = {'raw': text}
        for key in ['viewport', 'scale', 'rows', 'cursor', 'top', 'cached',
                    'pending', 'loaded', 'system', 'tabs', 'active_tab', 'tree']:
            match = re.search(rf'\b{key}=([^ ]+)', text)
            fields[key] = match.group(1) if match else None
        for key in ['buttons', 'entries', 'targets']:
            match = re.search(rf'\b{key}=(\S*)', text)
            fields[key] = match.group(1) if match else ''
        order = []
        for item in fields['targets'].split('|'):
            if '@' not in item:
                continue
            name, rect = item.split('@')
            order.append((name, tuple(map(int, rect.split(',')))))
        fields['target_order'] = order
        targets = {}
        for name, rect in order:
            targets.setdefault(name, rect)
        fields['targets_map'] = targets
        fields['buttons_map'] = {
            name: tuple(map(int, rect.split(',')))
            for item in fields['buttons'].split('|') if '@' in item
            for name, rect in [item.split('@')]
        }
        fields['entries_map'] = {
            name: tuple(map(int, rect.split(',')))
            for item in fields['entries'].split('|') if '@' in item
            for name, rect in [item.split('@')]
        }
        return fields

    def parse_frame(text):
        fields = {}
        for key in ['active', 'loading', 'busy', 'focus', 'depth', 'field',
                    'type', 'language', 'marked', 'menu', 'item', 'layout',
                    'dark', 'repair_ready', 'revealed']:
            match = re.search(rf'\b{key}=([^ ]+)', text)
            fields[key] = match.group(1) if match else None
        return fields

    def layout_at(offset=0):
        text = app.latest('layout', offset)
        return parse_layout(text) if text else None

    def frame_at(offset=0):
        text = app.latest('frame', offset)
        return parse_frame(text) if text else None

    def wait_layout(predicate, label, offset=0, timeout=12):
        end = time.monotonic() + timeout
        last = None
        while time.monotonic() < end:
            text = app.latest('layout', offset)
            if text:
                parsed = parse_layout(text)
                last = {key: value for key, value in parsed.items() if key != 'raw'}
                if predicate(parsed):
                    return parsed
            time.sleep(.08)
        raise AssertionError(f'timeout waiting for {label}; last_layout={last}')

    def wait_frame(predicate, label, offset=0, timeout=12):
        end = time.monotonic() + timeout
        last = None
        while time.monotonic() < end:
            text = app.latest('frame', offset)
            if text:
                parsed = parse_frame(text)
                last = parsed
                if predicate(parsed):
                    return parsed
            time.sleep(.08)
        raise AssertionError(f'timeout waiting for {label}; last_frame={last}')

    def settle(boundary, label='idle', timeout=12):
        wait_frame(
            lambda frame: frame['loading'] == 'false' and frame['busy'] == 'false'
            and frame['depth'] == '0', label, boundary, timeout)
        wait_layout(lambda layout: True, label, boundary, timeout)

    def tabs_in_order(layout):
        return [name for name, _ in layout['target_order'] if name.startswith('Tab(')]

    def button_center(layout, name, offset):
        rect = layout['buttons_map'].get(name)
        if rect is None:
            raise AssertionError(f'button {name} not present')
        return rect[0] + rect[2] // 2, rect[1] + rect[3] // 2 + offset

    def click_rect(rect, offset):
        app.click(rect[0] + rect[2] // 2, rect[1] + rect[3] // 2 + offset)

    def click_row_box(rect, offset):
        app.click(rect[0] + 20, rect[1] + rect[3] // 2 + offset)

    with lab.Desktop(str(exe), str(out), backend) as app:
        app.env['GDK_SCALE'] = '1'
        work = app.work
        evidence.work = work
        offset = None
        y_single = None

        def step_fixture():
            files = build_fixture(work, manage=True)
            return {
                'summary': f'合成打印机驱动 ZIP 与 {len(MANAGE_FILES)} 个管理测试文件',
                'files': files,
            }

        evidence.step('fixture', step_fixture)
        order = fixture_order(work)
        positions = {name: i + 1 for i, name in enumerate(order)}

        def step_launch():
            app.launch()
            if not app.wayland:
                app.win.configure(x=0, y=0, width=1000, height=760)
                app.d.sync()
                wait_layout(lambda l: l['viewport'] == '1000x760', 'configured window')
            layout = wait_layout(lambda l: l['rows'] == str(len(order)), 'work listing')
            frame = wait_frame(lambda f: f['loading'] == 'false' and f['depth'] == '0',
                               'startup idle')
            if layout['tabs'] != '1' or layout['active_tab'] != '1':
                raise AssertionError('launch did not start with one tab')
            if any(name.startswith('Tab(') for name in layout['targets_map']):
                raise AssertionError('tab strip visible with one tab')
            nonlocal y_single
            y_single = layout['targets_map']['Row(0)'][1]
            return {
                'summary': '单标签启动，无标签栏与 Tab 探针目标',
                'viewport': layout['viewport'],
                'tabs': 1,
                'active_tab': 1,
                'rows': int(layout['rows']),
                'row0_y': y_single,
                'marked': int(frame['marked']),
                'wayland_client': app.wayland,
            }

        evidence.step('launch', step_launch)

        def step_menu():
            boundary = app.trace.stat().st_size
            app.key('F9')
            wait_frame(lambda f: f['menu'] == 'Some(Main(0))', 'main menu 0', boundary)
            seen = []
            for index in range(1, 6):
                app.key('Right')
                end = time.monotonic() + 3
                observed = None
                while time.monotonic() < end:
                    frame = frame_at(boundary)
                    if frame and frame['menu'] and frame['menu'].startswith('Some(Main('):
                        observed = int(re.search(r'Main\((\d+)\)', frame['menu']).group(1))
                        if observed == index:
                            break
                    time.sleep(.08)
                if observed != index:
                    raise AssertionError(
                        f'expected sixth main menu index {index}, observed {observed}')
                seen.append(observed)
            layout = wait_layout(
                lambda l: l['entries_map'] and 'NewTab' in l['entries_map'],
                'tabs menu entries', boundary)
            commands = [name for name, _ in
                        [tuple(part.split('@', 1)) for part in layout['entries'].split('|')
                         if '@' in part]]
            missing = [name for name in GUI_TAB_COMMANDS if name not in commands]
            if missing:
                raise AssertionError(f'tab menu missing commands: {missing}')
            app.key('Right')
            wait_frame(lambda f: f['menu'] == 'Some(Main(0))', 'wrap to menu 0', boundary)
            app.key('Escape')
            wait_frame(lambda f: f['menu'] == 'None', 'menu closed', boundary)
            tree_rect = layout['entries_map']['Tree']
            return {
                'summary': 'F9 右移 5 次进入第六个“标签”菜单 (14 项)，再右移回绕',
                'menu_sequence': [0] + seen + [0],
                'commands': commands,
                'tree_entry': list(tree_rect),
            }

        menu_detail = evidence.step('tabs_menu', step_menu)

        def step_filter():
            boundary = app.trace.stat().st_size
            pos = positions['printer-driver.zip']
            app.key('Home', *(['Down'] * pos), 'Return')
            wait_layout(lambda l: l['rows'] == '1', 'zip root', boundary)
            settle(boundary)
            for expected in ['1', '5']:
                boundary = app.trace.stat().st_size
                app.key('Home', 'Down', 'Return')
                wait_layout(lambda l, want=expected: l['rows'] == want,
                            f'rows={expected}', boundary)
                settle(boundary)
            boundary = app.trace.stat().st_size
            app.key('F3')
            wait_frame(lambda f: f['field'] == 'query', 'filter field', boundary)
            boundary = app.trace.stat().st_size
            app.key(*'glob', 'Shift_L+semicolon', 'Shift_L+8', 'period', *'cat',
                    'semicolon', 'Shift_L+8', 'period', *'inf', 'Return')
            layout = wait_layout(lambda l: l['rows'] == '4', 'glob four rows', boundary)
            frame = wait_frame(
                lambda f: f['field'] == '-' and f['loading'] == 'false'
                and f['depth'] == '0', 'filter applied', boundary)
            return {
                'summary': '真实键入 glob:*.cat;*.inf 后行数 5 -> 4',
                'rows_before': 5,
                'rows_after': int(layout['rows']),
                'marked': int(frame['marked']),
            }

        evidence.step('glob_filter', step_filter)

        def step_select():
            nonlocal offset
            layout = layout_at()
            if layout['rows'] != '4':
                raise AssertionError('filtered layout missing before selection')
            row1 = layout['targets_map']['Row(1)']
            if frame_at()['marked'] != '0':
                raise AssertionError('selection did not start empty')
            offset = None
            for candidate in (0, 46):
                click_row_box(row1, candidate)
                time.sleep(.35)
                marked = int(frame_at()['marked'])
                if marked == 1:
                    offset = candidate
                    break
                if marked != 0:
                    time.sleep(.65)
                    click_row_box(row1, candidate)
                    time.sleep(.35)
                    if frame_at()['marked'] != '0':
                        raise AssertionError('could not undo calibration click')
            if offset is None:
                raise AssertionError('checkbox click missed for offsets 0 and 46')
            boundary = app.trace.stat().st_size
            for index in (2, 3, 4):
                rect = layout['targets_map'][f'Row({index})']
                click_row_box(rect, offset)
                wait_frame(lambda f, n=index: f['marked'] == str(n),
                           f'marked {index}', boundary)
            frame = wait_frame(lambda f: f['marked'] == '4', 'four marks', boundary)
            return {
                'summary': f'真实鼠标逐项勾选 4 项 (鼠标 y 偏移 {offset})',
                'mouse_y_offset': offset,
                'marked': int(frame['marked']),
                'rows': int(layout['rows']),
            }

        select_detail = evidence.step('multi_select', step_select)
        offset = select_detail['mouse_y_offset']

        def step_publish():
            boundary = app.trace.stat().st_size
            before = tree_snapshot(work)
            app.key('Control_L+c')
            app.offers('published', offset=boundary)
            wait_frame(lambda f: f['marked'] == '4', 'marks kept after copy', boundary)
            if tree_snapshot(work) != before:
                raise AssertionError('Ctrl+C changed files on disk')
            return {
                'summary': 'Ctrl+C 发布原生文件选区 (TABA_UI files published)',
                'published': True,
                'disk_unchanged': True,
                'marked': 4,
            }

        evidence.step('copy_offer', step_publish)

        def step_new_tab():
            boundary = app.trace.stat().st_size
            app.key('Control_L+t')
            layout = wait_layout(
                lambda l: l['tabs'] == '2' and l['active_tab'] != '1'
                and l['rows'] == str(len(order)), 'new disk tab', boundary)
            settle(boundary)
            tabs = tabs_in_order(layout)
            if tabs != ['Tab(1)', 'Tab(2)']:
                raise AssertionError(f'unexpected tab order: {tabs}')
            row_y = layout['targets_map']['Row(0)'][1]
            if row_y <= y_single:
                raise AssertionError('address/list area did not shift down for tab strip')
            return {
                'summary': 'Ctrl+T 打开归档所在磁盘目录；多标签时列表下移一行 (28px)',
                'tabs': 2,
                'active_tab': int(layout['active_tab']),
                'tab_targets': tabs,
                'row0_y_single': y_single,
                'row0_y_multi': row_y,
                'row_shift': row_y - y_single,
            }

        new_tab_detail = evidence.step('ctrl_t_new_tab', step_new_tab)
        y_multi = new_tab_detail['row0_y_multi']

        def step_enter_target():
            boundary = app.trace.stat().st_size
            pos = positions['target']
            app.key('Home', *(['Down'] * pos), 'Return')
            layout = wait_layout(lambda l: l['rows'] == '1', 'target listing', boundary)
            frame = wait_frame(
                lambda f: f['loading'] == 'false' and f['depth'] == '0', 'target idle',
                boundary)
            if int(frame['marked']) != 0:
                raise AssertionError('new tab inherited archive marks')
            return {
                'summary': '新标签进入 target 目录 (仅哨兵文件)',
                'rows': int(layout['rows']),
                'active_tab': int(layout['active_tab']),
                'marked': 0,
            }

        evidence.step('enter_target', step_enter_target)

        def step_switch_altp():
            boundary = app.trace.stat().st_size
            app.key('Alt_L+p')
            layout = wait_layout(
                lambda l: l['active_tab'] == '1' and l['rows'] == '4', 'alt-p archive',
                boundary)
            frame = wait_frame(lambda f: f['marked'] == '4', 'archive marks kept', boundary)
            row_y = layout['targets_map']['Row(0)'][1]
            if row_y != y_multi:
                raise AssertionError('multi-tab geometry changed unexpectedly')
            return {
                'summary': 'Alt+P 返回归档标签，过滤位置与 4 项多选保持',
                'active_tab': 1,
                'rows': int(layout['rows']),
                'marked': int(frame['marked']),
                'row0_y': row_y,
            }

        evidence.step('alt_p_archive', step_switch_altp)

        def step_copytab():
            boundary = app.trace.stat().st_size
            app.key('Alt_L+k')
            frame = wait_frame(lambda f: f['depth'] == '1', 'copy to tab dialog',
                               boundary)
            layout = wait_layout(
                lambda l: set(l['buttons_map']) == {'Ok', 'Close'},
                'copy destination Ok/Close buttons', boundary)
            dialogs = ['destination']
            app.click(*button_center(layout, 'Ok', offset))
            layout = wait_layout(
                lambda l: set(l['buttons_map']) == {'Confirm', 'Close', 'Details'},
                'copy preview', boundary)
            dialogs.append('preview')
            app.click(*button_center(layout, 'Confirm', offset))
            layout = wait_layout(
                lambda l: set(l['buttons_map']) == {'Confirm', 'Close'},
                'copy confirm', boundary)
            dialogs.append('confirm')
            app.click(*button_center(layout, 'Confirm', offset))
            layout = wait_layout(
                lambda l: set(l['buttons_map']) == {'Ok'}, 'copy result',
                boundary, timeout=15)
            dialogs.append('result')
            end = time.monotonic() + 12
            while time.monotonic() < end:
                if all((work / 'target' / name).is_file() for name in MATCHED):
                    break
                time.sleep(.1)
            target = tree_snapshot(work / 'target')
            expected = {'keep.txt', *MATCHED}
            if set(target) - {'keep.txt/'} != expected:
                raise AssertionError(f'unexpected target files: {sorted(target)}')
            for name in MATCHED:
                if target[name] != sha256(ZIP_FILES[name]):
                    raise AssertionError(f'content mismatch for {name}')
            if 'ReadMe.TXT' in target:
                raise AssertionError('excluded file copied')
            app.click(*button_center(layout, 'Ok', offset))
            wait_frame(lambda f: f['depth'] == '0', 'result closed', boundary)
            return {
                'summary': 'Alt+K 复制到新标签目标的预览/确认/结果三段对话框并落盘 4 项',
                'dialogs': dialogs,
                'files': {k: v for k, v in target.items() if not k.endswith('/')},
                'sentinels_unchanged': True,
            }

        evidence.step('alt_k_copy_to_tab', step_copytab)

        def step_verify_target():
            boundary = app.trace.stat().st_size
            app.key('Alt_L+n')
            layout = wait_layout(
                lambda l: l['active_tab'] == '2' and l['rows'] == '5', 'alt-n target',
                boundary)
            frame = wait_frame(lambda f: f['loading'] == 'false' and f['depth'] == '0',
                               'target idle', boundary)
            target_rows = int(layout['rows'])
            if int(frame['marked']) != 0:
                raise AssertionError('target tab should have no marks')
            boundary = app.trace.stat().st_size
            app.key('Control_L+Shift_L+Tab')
            wait_layout(lambda l: l['active_tab'] == '1' and l['rows'] == '4',
                        'ctrl-shift-tab archive', boundary)
            wait_frame(lambda f: f['marked'] == '4', 'marks kept', boundary)
            boundary = app.trace.stat().st_size
            app.key('Control_L+Tab')
            wait_layout(lambda l: l['active_tab'] == '2' and l['rows'] == '5',
                        'ctrl-tab target', boundary)
            boundary = app.trace.stat().st_size
            app.key('Alt_L+p')
            wait_layout(lambda l: l['active_tab'] == '1' and l['rows'] == '4',
                        'alt-p archive again', boundary)
            wait_frame(lambda f: f['marked'] == '4', 'marks after switches', boundary)
            return {
                'summary': 'Alt+N、Ctrl+Shift+Tab、Ctrl+Tab、Alt+P 双向切换正确',
                'target_rows': target_rows,
                'archive_rows': 4,
                'archive_marked': 4,
            }

        evidence.step('tab_switches', step_verify_target)

        def step_tree_mouse():
            tree_rect = tuple(menu_detail['tree_entry'])
            for expected in (True, False):
                boundary = app.trace.stat().st_size
                app.key('F9')
                wait_frame(lambda f: f['menu'] == 'Some(Main(0))', 'main menu', boundary)
                for _ in range(5):
                    app.key('Right')
                layout = wait_layout(
                    lambda l: l['entries_map'] and 'Tree' in l['entries_map'],
                    'tabs menu tree item', boundary)
                wait_frame(lambda f: f['menu'] == 'Some(Main(5))', 'tabs menu', boundary)
                rect = layout['entries_map']['Tree']
                click_rect(rect, offset)
                layout = wait_layout(
                    lambda l, want=expected: l['tree'] == ('true' if want else 'false'),
                    f'tree={expected}', boundary)
                if expected:
                    if not any(n.startswith('TreeNode(') for n in layout['targets_map']):
                        raise AssertionError('tree nodes missing from probe targets')
                wait_frame(lambda f: f['menu'] == 'None', 'menu closed after click', boundary)
                tree_rect = rect
            return {
                'summary': '鼠标点击第 6 菜单“目录树”项可切换 tree=true/false',
                'tree_entry': list(tree_rect),
                'tree_toggled': True,
            }

        evidence.step('tree_menu_mouse', step_tree_mouse)

        def step_close_reopen():
            boundary = app.trace.stat().st_size
            app.key('Control_L+w')
            layout = wait_layout(
                lambda l: l['tabs'] == '1' and l['active_tab'] == '2'
                and l['rows'] == '5', 'ctrl-w closed archive', boundary)
            if any(name.startswith('Tab(') for name in layout['targets_map']):
                raise AssertionError('tab strip still present with one tab')
            if layout['targets_map']['Row(0)'][1] != y_single:
                raise AssertionError('single-tab row position not restored')
            boundary = app.trace.stat().st_size
            app.key('Alt_L+r')
            layout = wait_layout(
                lambda l: l['tabs'] == '2' and l['rows'] == '4'
                and l['active_tab'] not in ('1', '2'), 'alt-r reopened archive',
                boundary)
            frame = wait_frame(lambda f: f['marked'] == '4', 'reopened marks', boundary)
            tabs = tabs_in_order(layout)
            if len(tabs) != 2 or layout['targets_map']['Row(0)'][1] != y_multi:
                raise AssertionError(f'reopened layout mismatch: {tabs}')
            return {
                'summary': 'Ctrl+W 关闭后恢复单标签几何；Alt+R 恢复归档过滤与 4 项多选',
                'after_close_tabs': 1,
                'after_close_row0_y': y_single,
                'active_after_reopen': int(layout['active_tab']),
                'after_reopen_tabs': 2,
                'after_reopen_marked': int(frame['marked']),
                'tab_targets': tabs,
            }

        reopen_detail = evidence.step('ctrl_w_alt_r', step_close_reopen)

        def step_tab_drag():
            boundary = app.trace.stat().st_size
            app.key('Control_L+t')
            layout = wait_layout(
                lambda l: l['tabs'] == '3' and l['rows'] == str(len(order)),
                'third tab', boundary)
            settle(boundary)
            pos = positions['third']
            boundary = app.trace.stat().st_size
            app.key('Home', *(['Down'] * pos), 'Return')
            layout = wait_layout(lambda l: l['rows'] == '1', 'third directory', boundary)
            settle(boundary)
            before = tabs_in_order(layout)
            if len(before) != 3 or layout['active_tab'] != before[1][4:-1]:
                raise AssertionError(f'unexpected pre-drag tabs: {before}')
            src = layout['targets_map'][before[1]]
            dst = layout['targets_map'][before[2]]
            x1, y1 = src[0] + src[2] // 2, src[1] + src[3] // 2 + offset
            x2, y2 = dst[0] + dst[2] // 2, dst[1] + dst[3] // 2 + offset
            app.move(x1, y1)
            time.sleep(.12)
            app.button(True)
            for index in range(1, 11):
                app.move(x1 + (x2 - x1) * index / 10, y1 + (y2 - y1) * index / 10)
                time.sleep(.05)
            time.sleep(.12)
            app.button(False)
            after = [before[0], before[2], before[1]]
            layout = wait_layout(lambda l: tabs_in_order(l) == after, 'tab reorder',
                                 boundary)
            active = layout['active_tab']
            boundary = app.trace.stat().st_size
            app.key('Alt_L+p')
            layout = wait_layout(lambda l: l['rows'] == '5', 'prev tab after drag',
                                 boundary)
            if int(layout['active_tab']) != int(after[1][4:-1]):
                raise AssertionError('prev tab did not reach dragged-over tab')
            boundary = app.trace.stat().st_size
            app.key('Alt_L+n')
            wait_layout(lambda l: l['active_tab'] == active and l['rows'] == '1',
                        'next returns to dragged tab', boundary)
            boundary = app.trace.stat().st_size
            app.key('Alt_L+p')
            wait_layout(lambda l: l['rows'] == '5', 'second prev', boundary)
            boundary = app.trace.stat().st_size
            app.key('Alt_L+p')
            wait_layout(lambda l: l['rows'] == '4' and l['active_tab'] == '3',
                        'archive via prev wrap', boundary)
            wait_frame(lambda f: f['marked'] == '4', 'archive marks intact', boundary)
            return {
                'summary': '真实鼠标拖动中间标签到右侧：顺序重排且 Alt+P 行为随之改变',
                'order_before': before,
                'order_after': after,
                'active_tab': int(active),
                'prev_rows': 5,
            }

        evidence.step('tab_drag_reorder', step_tab_drag)

        def step_row_drag():
            boundary = app.trace.stat().st_size
            app.key('Control_L+t')
            layout = wait_layout(
                lambda l: l['tabs'] == '4' and l['rows'] == str(len(order)),
                'drag source tab', boundary)
            settle(boundary)
            boundary = app.trace.stat().st_size
            pos = positions['drag-src']
            app.key('Home', *(['Down'] * pos), 'Return')
            layout = wait_layout(lambda l: l['rows'] == '1', 'drag-src', boundary)
            settle(boundary)
            boundary = app.trace.stat().st_size
            app.key('Control_L+t')
            wait_layout(lambda l: l['tabs'] == '5' and l['rows'] == '1',
                        'destination tab', boundary)
            boundary = app.trace.stat().st_size
            app.key('BackSpace')
            layout = wait_layout(lambda l: l['rows'] == str(len(order)), 'work again',
                                 boundary)
            settle(boundary)
            boundary = app.trace.stat().st_size
            pos = positions['drag-dst']
            app.key('Home', *(['Down'] * pos), 'Return')
            layout = wait_layout(lambda l: l['rows'] == '1', 'drag-dst', boundary)
            settle(boundary)
            dest_id = layout['active_tab']
            boundary = app.trace.stat().st_size
            app.key('Alt_L+p')
            layout = wait_layout(lambda l: l['rows'] == '1' and l['active_tab'] != dest_id,
                                 'drag source tab', boundary)
            settle(boundary)
            row = layout['targets_map']['Row(1)']
            tab = layout['targets_map'][f'Tab({dest_id})']
            x1 = row[0] + min(200, row[2] // 2)
            y1 = row[1] + row[3] // 2 + offset
            x2 = tab[0] + tab[2] // 2
            y2 = tab[1] + tab[3] // 2 + offset
            app.move(x1, y1)
            time.sleep(.12)
            app.button(True)
            for index in range(1, 11):
                app.move(x1 + (x2 - x1) * index / 10, y1 + (y2 - y1) * index / 10)
                time.sleep(.05)
            time.sleep(.12)
            app.button(False)
            layout = wait_layout(
                lambda l: {'Confirm', 'Close', 'Details'} <= set(l['buttons_map']),
                'row drop preview', boundary, timeout=12)
            dialogs = ['preview']
            app.click(*button_center(layout, 'Confirm', offset))
            layout = wait_layout(
                lambda l: {'Confirm', 'Close'} <= set(l['buttons_map'])
                and 'Details' not in l['buttons_map'], 'row drop confirm', boundary)
            dialogs.append('confirm')
            app.click(*button_center(layout, 'Confirm', offset))
            layout = wait_layout(lambda l: 'Ok' in l['buttons_map'], 'row drop result',
                                 boundary, timeout=15)
            dialogs.append('result')
            end = time.monotonic() + 12
            while time.monotonic() < end:
                if (work / 'drag-dst' / 'payload.txt').is_file():
                    break
                time.sleep(.1)
            if (work / 'drag-dst' / 'payload.txt').read_bytes() != MANAGE_FILES['drag-src/payload.txt']:
                raise AssertionError('dropped file content mismatch')
            if not (work / 'drag-src' / 'payload.txt').is_file():
                raise AssertionError('drag copy removed source file')
            app.click(*button_center(layout, 'Ok', offset))
            wait_frame(lambda f: f['depth'] == '0', 'row drop closed', boundary)
            return {
                'summary': '真实鼠标把文件行拖到另一标签，经预览/确认后复制落盘',
                'dialogs': dialogs,
                'source_kept': True,
                'destination_written': True,
            }

        evidence.step('row_to_tab_drag', step_row_drag)

        def step_cut():
            boundary = app.trace.stat().st_size
            app.key('BackSpace')
            layout = wait_layout(lambda l: l['rows'] == str(len(order)), 'work for cut',
                                 boundary)
            settle(boundary)
            boundary = app.trace.stat().st_size
            pos = positions['cut-src']
            app.key('Home', *(['Down'] * pos), 'Return')
            layout = wait_layout(lambda l: l['rows'] == '2', 'cut-src', boundary)
            settle(boundary)
            for index in (1, 2):
                rect = layout['targets_map'][f'Row({index})']
                click_row_box(rect, offset)
            wait_frame(lambda f: f['marked'] == '2', 'cut marks', boundary)
            boundary = app.trace.stat().st_size
            app.key('Control_L+x')
            time.sleep(.9)
            wait_frame(lambda f: f['busy'] == 'false' and f['marked'] == '2',
                       'cut captured', boundary)
            boundary = app.trace.stat().st_size
            app.key('BackSpace')
            wait_layout(lambda l: l['rows'] == str(len(order)), 'work after cut',
                        boundary)
            settle(boundary)
            boundary = app.trace.stat().st_size
            pos = positions['cut-dst']
            app.key('Home', *(['Down'] * pos), 'Return')
            layout = wait_layout(lambda l: l['rows'] == '1', 'cut-dst', boundary)
            settle(boundary)
            boundary = app.trace.stat().st_size
            app.key('Control_L+v')
            layout = wait_layout(
                lambda l: {'Confirm', 'Close', 'Details'} <= set(l['buttons_map']),
                'cut preview', boundary, timeout=10)
            dialogs = ['preview']
            app.click(*button_center(layout, 'Confirm', offset))
            layout = wait_layout(
                lambda l: {'Confirm', 'Close'} <= set(l['buttons_map'])
                and 'Details' not in l['buttons_map'], 'cut confirm', boundary)
            dialogs.append('confirm')
            app.click(*button_center(layout, 'Confirm', offset))
            layout = wait_layout(lambda l: 'Ok' in l['buttons_map'], 'cut result',
                                 boundary, timeout=15)
            dialogs.append('result')
            end = time.monotonic() + 12
            while time.monotonic() < end:
                if not (work / 'cut-src' / 'a.txt').exists() and (work / 'cut-dst' / 'a.txt').is_file():
                    break
                time.sleep(.1)
            src = {p.name for p in (work / 'cut-src').iterdir()}
            dst = {p.name for p in (work / 'cut-dst').iterdir()}
            if src:
                raise AssertionError(f'cut source still has files: {sorted(src)}')
            if dst != {'a.txt', 'b.txt', 'stay.txt'}:
                raise AssertionError(f'unexpected cut destination: {sorted(dst)}')
            for name in ('a.txt', 'b.txt'):
                if (work / 'cut-dst' / name).read_bytes() != MANAGE_FILES['cut-src/' + name]:
                    raise AssertionError(f'cut content mismatch for {name}')
            if (work / 'cut-dst' / 'stay.txt').read_bytes() != MANAGE_FILES['cut-dst/stay.txt']:
                raise AssertionError('cut destination sentinel changed')
            app.click(*button_center(layout, 'Ok', offset))
            layout = wait_frame(lambda f: f['depth'] == '0', 'cut closed', boundary)
            layout = wait_layout(lambda l: l['rows'] == '3', 'cut refreshed', boundary)
            return {
                'summary': 'GPUI 剪切：Ctrl+X 标记两文件，目标 Ctrl+V 经确认移动且来源清空',
                'dialogs': dialogs,
                'source_empty': True,
                'destination': sorted(dst),
                'sentinel_unchanged': True,
            }

        evidence.step('cut_paste', step_cut)

        def step_detach():
            layout = layout_at()
            archive_id = str(reopen_detail['active_after_reopen'])
            boundary = app.trace.stat().st_size
            tab = layout['targets_map'][f'Tab({archive_id})']
            click_rect(tab, offset)
            layout = wait_layout(
                lambda l: l['active_tab'] == archive_id and l['rows'] == '4',
                'archive tab active for detach', boundary)
            wait_frame(lambda f: f['marked'] == '4', 'archive marks for detach', boundary)
            before_tabs = tabs_in_order(layout)
            old_active_index = before_tabs.index(f'Tab({archive_id})')
            win_before = len(app.windows())
            boundary = app.trace.stat().st_size
            app.key('Control_L+Shift_L+n')
            expected_source = [
                tab for tab in before_tabs if tab != f'Tab({archive_id})']
            expected_source_active = expected_source[
                old_active_index % len(expected_source)][4:-1]
            detached_ok = False
            source_ok = False
            detached_marked = False
            end = time.monotonic() + 12
            source_state = None
            detached_state = None
            while time.monotonic() < end:
                raw = app.trace.read_bytes()[boundary:].decode(errors='replace')
                for line in raw.splitlines():
                    if line.startswith('TABA_UI layout '):
                        parsed = parse_layout(line)
                        tabs = tabs_in_order(parsed)
                        if (parsed['tabs'] == '1' and parsed['active_tab'] == '1'
                                and parsed['rows'] == '4'
                                and not tabs and 'Tab(' not in parsed['targets']):
                            detached_state = {
                                'tabs': 1,
                                'active_tab': 1,
                                'rows': 4,
                                'row0_y': parsed['targets_map']['Row(0)'][1],
                            }
                            detached_ok = True
                        if (parsed['tabs'] == '4' and parsed['rows'] == '3'
                                and tabs == expected_source
                                and parsed['active_tab'] == expected_source_active):
                            source_state = {
                                'tabs': 4,
                                'active_tab': int(parsed['active_tab']),
                                'rows': 3,
                                'tab_targets': tabs,
                                'row0_y': parsed['targets_map']['Row(0)'][1],
                            }
                            source_ok = True
                    if (line.startswith('TABA_UI frame ')
                            and 'active=true' in line and 'marked=4' in line):
                        detached_marked = True
                if detached_ok and source_ok and detached_marked:
                    break
                time.sleep(.1)
            if not (detached_ok and source_ok and detached_marked):
                raise AssertionError('did not observe detached and source window states')
            if detached_state['row0_y'] != y_single:
                raise AssertionError('detached single-tab window has shifted rows')
            if source_state['row0_y'] != y_multi:
                raise AssertionError('source window did not keep multi-tab geometry')
            win_after = len(app.windows())
            windows = None
            if not app.wayland:
                windows = {
                    'before': win_before,
                    'after': win_after,
                }
                if win_after != win_before + 1:
                    raise AssertionError(
                        f'X11 top-level windows did not grow: {win_before} -> {win_after}')
            return {
                'summary': 'Ctrl+Shift+N 拆出新窗口：源窗口保留其余标签，新窗口单标签保留归档选区',
                'before_tabs': before_tabs,
                'source': source_state,
                'detached': detached_state,
                'detached_marked': detached_marked,
                'expected_source_active': int(expected_source_active),
                'x11_windows': windows,
                'window_enumeration': 'x11' if windows else 'nested_compositor_only',
            }

        evidence.step('detach_window', step_detach)

        def step_quit():
            attempts = 0
            safe_confirmations = 0
            while app.app.poll() is None and attempts < 6:
                attempts += 1
                boundary = app.trace.stat().st_size
                if not app.wayland:
                    wins = [w for w in app.windows()
                            if w.get_wm_class() and 'taba' in str(w.get_wm_class()).lower()]
                    if wins:
                        app.activate(wins[0])
                app.key('F9', *(['Down'] * 8), 'Return')
                end = time.monotonic() + 3
                exit_prompt = None
                while time.monotonic() < end and app.app.poll() is None:
                    frame = frame_at(boundary)
                    layout = layout_at(boundary)
                    if (frame and frame['active'] == 'true' and frame['depth'] == '1'
                            and layout
                            and set(layout['buttons_map']) == {'Close', 'SaveCopy', 'Quit'}):
                        exit_prompt = layout
                        break
                    time.sleep(.08)
                if exit_prompt:
                    app.click(*button_center(exit_prompt, 'Quit', offset))
                    safe_confirmations += 1
                    continue
                if app.app.poll() is not None:
                    break
            if app.app.poll() != 0:
                frame_lines = [
                    line for line in app.trace.read_bytes().decode(errors='replace').splitlines()
                    if line.startswith('TABA_UI frame ')
                ]
                private_dir = Path(os.environ.get('TABA_PRIVATE_EVIDENCE_DIR', out))
                private_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
                private_path = private_dir / f'tab-ui-last-frame-{backend}.txt'
                suffix = 2
                while private_path.exists():
                    private_path = private_dir / f'tab-ui-last-frame-{backend}-{suffix}.txt'
                    suffix += 1
                private_path.write_text(
                    (frame_lines[-1] if frame_lines else 'TABA_UI frame unavailable') + '\n')
                raise AssertionError(
                    'Taba process did not exit after closing windows; '
                    f'last frame saved privately as {private_path.name}')
            code = app.app.wait(timeout=2)
            if code != 0:
                raise AssertionError(f'Taba exited with {code}')
            windows_after = None
            if not app.wayland:
                windows_after = len([
                    win for win in app.windows()
                    if win.get_wm_class() and 'taba' in str(win.get_wm_class()).lower()
                ])
                if windows_after != 0:
                    raise AssertionError(
                        f'process exited but {windows_after} Taba windows remain')
            return {
                'summary': (
                    f'逐个关闭双窗口，安全确认 {safe_confirmations} 次后正常退出 '
                    f'(code 0, {attempts} 次菜单退出)'
                ),
                'exit_code': 0,
                'closed_windows': 2,
                'attempts': attempts,
                'safe_confirmations': safe_confirmations,
                'windows_after': windows_after,
            }

        evidence.step('quit', step_quit)
        # Desktop.__exit__ reaps the private compositor and other children.
    return 0


def main(argv):
    if len(argv) < 4:
        print('usage: verify_tab_ui.py <taba> <out> tui|gui [x11|xwayland|wayland]',
              file=sys.stderr)
        return 2
    exe = Path(argv[1]).resolve(strict=True)
    out = Path(argv[2]).resolve()
    mode = argv[3]
    backend = argv[4] if len(argv) > 4 else 'wayland'
    if mode == 'tui':
        backend = 'pty'
        manage = False
    elif mode == 'gui':
        if backend not in ('x11', 'xwayland', 'wayland'):
            print(f'unsupported GUI backend: {backend}', file=sys.stderr)
            return 2
        manage = True
    else:
        print(f'unsupported mode: {mode}', file=sys.stderr)
        return 2
    evidence = Evidence(exe, out, mode, backend, manage)
    title = f'taba 标签复验 ({mode}/{backend})'
    print(title, flush=True)
    code = 1
    try:
        if mode == 'tui':
            run_tui(exe, out, evidence)
            code = 0
        else:
            code = run_gui(exe, out, backend, evidence)
            # The isolated child itself writes the evidence for GUI runs.
            if os.environ.get('TABA_VIRTUAL_KWIN') != '1':
                return code
    except Exception as exc:
        # Failures outside an individual step (including display startup and
        # teardown) must never create a success record.
        if not evidence.failed:
            evidence.failed = True
            evidence.errors.append(evidence.clean(f'{type(exc).__name__}: {exc}'))
        code = 1
    path, _ = evidence.write()
    print(f'证据: {path.name}', flush=True)
    if code == 0:
        print(f'结果: 通过 ({mode}/{backend})', flush=True)
    else:
        print(f'结果: 失败 ({mode}/{backend})', file=sys.stderr, flush=True)
    return code


if __name__ == '__main__':
    sys.exit(main(sys.argv))
