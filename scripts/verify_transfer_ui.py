"""Linux TUI uses a session-bound selection, even when no display exists."""
import importlib.util
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import zipfile

spec = importlib.util.spec_from_file_location('pty_linux', Path(__file__).with_name('pty_linux.py'))
ui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ui)
ui.exe = Path(sys.argv[1]).resolve(strict=True)
ui.output = Path(sys.argv[2]).resolve()
ui.output.mkdir(mode=0o700, exist_ok=True, parents=True)
ui.mode = sys.argv[3]
mouse = ui.mode == 'mouse'


def enter(name):
    t.wait_for(name)
    if mouse:
        t.open_row(name)
    else:
        t.move_to(name)
        t.key('enter')


with tempfile.TemporaryDirectory(prefix='taba-files-') as tmp:
    root = Path(tmp)
    cwd = root / 'work'
    cwd.mkdir()
    (root / 'run').mkdir()
    out = cwd / 'result'
    out.mkdir()
    env = ui.base_env(root)
    for k in ['DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS']:
        env.pop(k, None)
    inner = io.BytesIO()
    with zipfile.ZipFile(inner, 'w') as archive:
        archive.writestr('tree/empty/', b'')
        archive.writestr('tree/中文 #%.txt', b'content')
        archive.writestr('test.inf', b'driver')
        archive.writestr('skip.txt', b'unselected')
    with zipfile.ZipFile(cwd / 'outer.zip', 'w') as archive:
        archive.writestr('inner.zip', inner.getvalue())
    t = ui.Terminal(cwd, env=env, root=root)
    try:
        enter('outer.zip')
        enter('inner.zip')
        t.wait_for('test.inf')
        for name in ['tree', 'test.inf']:
            (t.click_mark if mouse else t.mark_by_name)(name)
        if mouse:
            t.menu(True, 0, 0, '复制文件')
        else:
            t.key('ctrl-c')
        t.wait_for('本次会话复制')
        for _ in range(2):
            if mouse:
                t.click_text('↑', min_y=3, max_y=3)
            else:
                t.key('back')
        enter('result')
        if mouse:
            t.menu(True, 0, 0, '粘贴文件')
        else:
            t.key('ctrl-v')
        t.wait_for('已选条目')
        t.read(.5)
        if mouse:
            t.click_button('确定')
        else:
            t.key('enter')
        t.wait_for('完成')
        assert {p.relative_to(out).as_posix() for p in out.rglob('*')} == {
            'tree', 'tree/empty', 'tree/中文 #%.txt', 'test.inf'}
        assert (out / 'tree/中文 #%.txt').read_bytes() == b'content'
        assert (out / 'test.inf').read_bytes() == b'driver'
        t.key('esc', 'f10')
        assert t.process.wait(timeout=5) == 0
        assert not list((root / 'run/taba/transfers').glob('send-*'))
        print(json.dumps(dict(mode=ui.mode, headless=True, relative_paths=True, session=True)))
    finally:
        t.close()
