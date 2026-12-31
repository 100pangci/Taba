"""Exercise the shipped terminal, including handing its real PTY to Vim."""
import importlib.util
import io
import json
import os
import re
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import termios
import time
import zipfile

spec = importlib.util.spec_from_file_location('pty_linux', Path(__file__).with_name('pty_linux.py'))
ui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ui)
# Vim probes xterm modifyOtherKeys with CSI ? ... m (a query, not SGR).
class Screen(ui.pyte.Screen):
    def select_graphic_rendition(self, *args, private=False):
        if not private:
            super().select_graphic_rendition(*args)


ui.pyte.Screen = Screen
ui.exe = Path(sys.argv[1]).resolve(strict=True)
ui.output = Path(sys.argv[2]).resolve()
ui.output.mkdir(mode=0o700, exist_ok=True, parents=True)
mouse = sys.argv[3] == 'mouse'
ui.mode = 'mouse' if mouse else 'keyboard'


def choose(term, text, keys):
    if mouse:
        term.click_button(text)
    else:
        term.key(*keys)


def opening(term, name):
    term.wait_for(name)
    if mouse:
        term.open_row(name)
    else:
        term.move_to(name)
        term.key('enter')


def close(term):
    term.key('f10')
    term.process.wait(timeout=5)
    assert termios.tcgetattr(term.fd) == term.initial_termios
    term.close()


def check(term, selected=None, other=None):
    if mouse:
        term.click_text('工具', max_y=2)
        term.click_text('检查编辑')
    else:
        term.key('\x05')
    term.wait_for('编辑文档')
    if selected:
        # Two copies have the same archive, member and length. The first
        # step must cycle to the intended one even if recent order changes.
        wanted = '[' + selected[4:12] + ']'
        alternate = '[' + other[4:12] + ']'
        term.read(.15)
        current = wanted if wanted in term.text_screen() else alternate
        assert current in term.text_screen()
        if current != wanted:
            if mouse:
                term.click_text(current)
                term.wait_for(wanted)
                term.click_text(wanted, last=True)
            else:
                term.key('shift-tab', 'right', 'tab')
        term.wait_for(wanted)
        term.wait_absent(alternate)
    choose(term, '确定', ['enter'])
    if selected:
        term.wait_for(wanted)


def capture(term, name, expected):
    text = term.read(.15)
    assert expected in text, text
    # Only retain the bounded, sanitized dialog region. Never capture Vim,
    # terminal usernames, arbitrary application chrome or temporary paths.
    lines = [row for row in text.splitlines() if str(root) not in row
             and '/tmp/' not in row and 'doc-' not in row]
    clean = re.sub(r'\[[a-zA-Z0-9]{8}\]', '[copy]', '\n'.join(lines))
    assert expected in clean and '/home/' not in clean
    (ui.output / (ui.mode + '-' + name + '.txt')).write_text(clean)


def document(archive):
    with zipfile.ZipFile(archive) as outer:
        assert outer.testzip() is None and outer.namelist() == ['inner.zip', 'other']
        assert outer.read('other') == b'sentinel'
        with zipfile.ZipFile(io.BytesIO(outer.read('inner.zip'))) as z:
            assert z.testzip() is None
            return z.read('doc.txt')


def launch_editor(t):
    opening(t, 'doc.txt')
    t.wait_for('终端编辑器')
    t.key('f11', 'f12', 'f12')
    t.wait_for('terminal editor')
    t.key('f12', 'f11')
    choose(t, '确定', ['enter'])
    t.wait_for('Hello', timeout=12)
    assert 'Taba' not in t.text_screen()
    os.write(t.fd, b'gg0rA:wq\r')
    t.wait_for('编辑内容已改变', timeout=15)
    assert t.process.poll() is None
    assert not (termios.tcgetattr(t.fd)[3] & termios.ICANON)


with tempfile.TemporaryDirectory(prefix='taba-editor-ui-') as tmp:
    root = Path(tmp)
    cwd = root / 'work'
    cwd.mkdir()
    (root / 'run').mkdir()
    env = ui.base_env(root)
    env.update(EDITOR='vim', VISUAL='vim', TMPDIR=tmp,
               XDG_DATA_HOME=tmp, XDG_CACHE_HOME=tmp)
    for key in ['VIMINIT', 'EXINIT', 'DBUS_SESSION_BUS_ADDRESS']:
        env.pop(key, None)
    nested = io.BytesIO()
    with zipfile.ZipFile(nested, 'w') as z:
        z.writestr('doc.txt', 'Hello\n')
    source = cwd / 'outer.zip'
    with zipfile.ZipFile(source, 'w') as z:
        z.writestr('inner.zip', nested.getvalue())
        z.writestr('other', b'sentinel')
    before = source.read_bytes()
    t = ui.Terminal(cwd, env=env, root=root)
    try:
        opening(t, 'outer.zip')
        opening(t, 'inner.zip')
        launch_editor(t)
        capture(t, 'changed', '写回原包')
        assert source.read_bytes() == before
        choose(t, '稍后', ['enter'])
        t.wait_absent('编辑内容已改变')
        store = root / 'state/taba/edits'
        first, = store.glob('doc-*/document.txt')
        assert first.read_bytes() == b'Aello\n'
        first_id = first.parent.name
        # Same bytes in a new inode after Later must not reopen the prompt.
        temp = first.with_suffix('.new')
        temp.write_bytes(first.read_bytes())
        temp.replace(first)
        assert '编辑内容已改变' not in t.read(1.7)
        t.key('back')
        t.wait_for('inner.zip')
        # Abrupt exit after the user deferred the edit.
        t.process.kill()
        t.process.wait(timeout=5)
    finally:
        os.close(t.fd)
        if t.process.poll() is None:
            t.process.kill()
            t.process.wait()
    handoff = subprocess.run([ui.exe, 'edit', 'checkout', source, '--inner', 'inner.zip',
                              '--entry', 'doc.txt', '--json'], cwd=cwd, env=env, timeout=12,
                             input=b'', capture_output=True, check=True)
    other = json.loads(handoff.stdout)['data']
    other_id = other['id']
    second = Path(other['file'])
    assert second.parent.parent == store and second.read_bytes() == b'Hello\n'
    assert first_id != other_id and first.read_bytes() == b'Aello\n'
    t = ui.Terminal(cwd, env=env, root=root)
    try:
        t.wait_for('outer.zip')
        check(t, first_id, other_id)
        t.wait_for('写回原包')
        capture(t, 'recovered', '编辑内容已改变')
        choose(t, '写回原包', ['left', 'enter'])
        t.wait_for('写回并读回验证成功')
        assert document(source) == b'Aello\n'
        assert first.read_bytes() == b'Aello\n' and second.read_bytes() == b'Hello\n'
        check(t, first_id, other_id)
        t.wait_for('编辑内容未改变')
        choose(t, '放弃副本', ['right', 'right', 'enter'])
        t.wait_for('请先关闭编辑器')
        choose(t, '放弃副本', ['right', 'enter'])
        t.wait_for('已清理指定的编辑副本')
        assert not first.parent.exists() and second.read_bytes() == b'Hello\n'
        check(t)
        t.wait_for('编辑内容未改变')
        t.wait_for('[' + other_id[4:12] + ']')
        choose(t, '放弃副本', ['right', 'right', 'enter'])
        t.wait_for('请先关闭编辑器')
        choose(t, '放弃副本', ['right', 'enter'])
        t.wait_for('已清理指定的编辑副本')
        assert not list((root / 'state/taba/edits').glob('doc-*'))
        opening(t, 'outer.zip')
        opening(t, 'inner.zip')
        (cwd / 'doc.txt').write_bytes(b'new version')
        if mouse:
            t.click_text('命令', max_y=2)
            t.click_text('追加到当前目录')
        else:
            t.key('\x1bi')
        t.wait_for('磁盘来源')
        t.paste('doc.txt')
        choose(t, '确定', ['enter'])
        t.wait_for('其中替换 1 项')
        capture(t, 'append', '其中替换 1 项')
        choose(t, '取消', ['esc'])
        assert document(source) == b'Aello\n'
        t.resize(82, 25)
        t.read(.3)
        t.key('\x1bi')
        t.wait_for('磁盘来源')
        t.paste('doc.txt')
        t.key('enter')
        t.wait_for('其中替换 1 项')
        choose(t, '应用', ['right', 'enter'])
        t.wait_for('已更新原包并读回验证')
        assert document(source) == b'new version'
        close(t)
    finally:
        if t.process.poll() is None:
            t.close()
    print(json.dumps({'tty': True, 'route': ui.mode, 'vim': True, 'restart': True, 'distinct_copies': True,
                      'readback': True, 'append_cancel_retry': True}))
