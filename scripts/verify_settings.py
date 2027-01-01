"""Observe one settings replacement across a real GPUI and a separate PTY."""
from contextlib import contextmanager
import hashlib
import importlib.util
import json
from pathlib import Path
import sys
import termios


def module(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + '.py'))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


lab = module('desktop_linux')
ui = module('pty_linux')


@contextmanager
def terminal(prefix=()):
    # Both processes see exactly the same XDG configuration directory.
    env = dict(t.env, TERM='xterm-256color', LC_MESSAGES='zh_CN.UTF-8')
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS'):
        env.pop(key, None)
    a = ui.Terminal(t.work, 132, 40, env=env, prefix='settings', root=t.home, command_prefix=prefix)
    try:
        a.wait_for('sample.txt')
        yield a
        a.key('q')
        assert a.process.wait(timeout=8) == 0 and termios.tcgetattr(a.fd) == a.initial_termios
    finally:
        if a.process.poll() is None:
            a.key('esc','esc','esc','q')
        a.close()


def settings(a, title='预设与引擎'):
    a.menu(False, 3, 0, '')
    return a.wait_for(title)


def preview(a):
    settings(a)
    a.key('right', 'f11', 'f12')
    assert '7z' in a.wait_for('Presets and engines')


def detail(a, phrase):
    # Compare the entire expected text, ignoring only the terminal border,
    # padding and line breaks introduced by reflow.
    wanted = ''.join(phrase.split())
    a.wait_for(predicate=lambda s: wanted in ''.join(s.replace('│', '').split()))


def read():
    return json.loads(cfg.read_bytes())


def exchange():
    trace = t.home / 'replace'
    prefix = ['strace', '-f', '-qq', '--seccomp-bpf', '-o', trace, '-e', 'trace=renameat2',
              '-e', 'inject=renameat2:error=ENOSPC:when=1']
    with terminal(prefix) as a:
        before = cfg.read_bytes()
        preview(a)
        assert before == cfg.read_bytes()
        a.key('esc')
        a.wait_for('文件', absent='Presets and engines')
        assert before == cfg.read_bytes()
        preview(a)
        t.key('F11')
        t.frame('dark=true', 'language=Chinese')
        lab.wait(lambda: read()['theme'] == 'dark', 'GUI saved its own theme')
        before = cfg.read_bytes()
        before_id = cfg.stat().st_ino
        a.click_button('OK')
        assert '7z' in a.wait_for('No space left')
        a.key('f1')
        detail(a, 'Save failed. Draft retained. Esc discards the preview.')
        a.key('esc')
        a.wait_for('Presets and engines')
        assert cfg.read_bytes() == before and cfg.stat().st_ino == before_id
        a.click_button('OK')
        a.wait_for('Settings saved')
        after = read()
        assert after['language'] == 'en' and after['theme'] == after['terminal_theme'] == 'dark'
        assert after['format'] == '7z' and cfg.stat().st_ino != before_id
    lines = [row for row in trace.read_text().splitlines() if '"settings.json"' in row]
    failed = [row for row in lines if 'ENOSPC' in row]
    published = [row for row in lines if 'RENAME_EXCHANGE' in row and '= 0' in row]
    assert len(lines) == 2 and len(failed) == len(published) == 1, (len(lines), len(failed), len(published))
    print('preview discarded, external theme merged, ENOSPC retained draft, retry made one replacement', flush=True)
    return dict(formal_replacements=len(published), failed_attempts=len(failed))


def concurrent():
    # Reopen after a successful edit and keep two active drafts based on the
    # same record. The second editor must not overwrite the new level.
    t.quit()
    t.launch()
    t.frame('dark=true', 'language=English')
    with terminal() as a:
        assert '7z' in settings(a, 'Presets and engines')
        t.key('F9', 'Right', 'Right', 'Right', 'Return')
        t.frame('depth=1', 'field=format')
        t.key('Tab', 'Right')
        t.frame('field=level')
        a.key('tab', 'left')
        record = t.latest('layout').split('Ok@')[1].split('|')[0]
        x, y, w, h = map(int, record.split(','))
        if not t.wayland:
            geo = t.win.get_geometry()
            x, y = x + geo.x, y + geo.y
        t.click(x + w // 2, y + h // 2 + 46 * t.wayland)
        t.frame('depth=0', 'language=English')
        assert read()['level'] == 'max'
        before = cfg.read_bytes()
        a.click_button('OK')
        a.wait_for('Another window changed')
        a.key('f1')
        detail(a, 'Save failed. Draft retained. Esc discards the preview.')
        # The same typed diagnostic stays open through all four languages.
        a.key('f12')
        detail(a,'其他視窗已修改同一設定，請重新開啟設定後再儲存')
        a.key('f12')
        detail(a,'別のウィンドウで同じ設定が変更されました')
        a.key('f12')
        detail(a,'其他窗口已修改同一设置，请重新打开设置后再保存')
        a.key('f12', 'f12')
        a.wait_for('Another window changed')
        a.key('esc')
        a.wait_for('Presets and engines')
        assert cfg.read_bytes() == before
        a.key('esc')
        a.wait_for('File', absent='Presets and engines')
        # Reopen after a conflict. A new explicit edit based on the latest
        # record succeeds, without dropping the independent terminal choice.
        settings(a, 'Presets and engines')
        a.key('tab', 'left')
        a.click_button('OK')
        a.wait_for('Settings saved')
        assert read()['level'] == 'normal' and read()['terminal_theme'] == 'dark'
    t.quit()
    print('GUI and TUI same-field conflict, new draft based on latest, both restarted', flush=True)


def idle_writer():
    # A separate editor has opened the configuration but not saved yet.
    # Its eventual write must remain reachable through the public name.
    cfg.write_bytes(initial)
    with terminal() as a:
        settings(a)
        a.key('right')
        with cfg.open('r+b') as writer:
            before = cfg.stat()
            a.click_button('确定')
            a.wait_for('目标有写入者')
            assert cfg.read_bytes() == initial
            assert (cfg.stat().st_ino, cfg.stat().st_ctime_ns) == (before.st_ino, before.st_ctime_ns)
            external = dict(json.loads(initial), theme='dark')
            writer.write(json.dumps(external).encode())
            writer.truncate()
            writer.flush()
            assert read() == external
        a.click_button('确定')
        a.wait_for('已保存设置')
        assert read()['theme'] == 'dark' and read()['format'] == '7z'
    print('Idle writer kept original name and version, separate change merged on retry', flush=True)


def protected():
    for mode in ('read-only', 'invalid'):
        cfg.write_bytes(b'{' if mode == 'invalid' else initial)
        original = cfg.read_bytes()
        if mode == 'read-only':
            cfg.chmod(0o444)
        try:
            with terminal() as a:
                settings(a)
                a.key('right')
                a.click_button('确定')
                a.key('f1')
                detail(a,'保存失败，已保留草稿。Esc 放弃预览')
                a.key('esc')
                a.wait_for('预设与引擎')
                assert cfg.read_bytes() == original
                a.key('esc')
                a.wait_for('文件', absent='预设与引擎')
                a.key('f12')
                if mode == 'invalid':
                    # Unknown config starts at System. In this Chinese terminal
                    # the first cycle selects explicit Chinese, then English.
                    a.wait_for('仅本次会话生效')
                    a.key('f12')
                a.wait_for('Session only')
                assert cfg.read_bytes() == original
        finally:
            cfg.chmod(0o600)
        assert cfg.read_bytes() == original
        print(mode, 'business save blocked and appearance session only', flush=True)


with lab.Desktop(*sys.argv[1:]) as t:
    ui.exe, ui.output = t.exe, t.out
    cfg = t.home / 'config/taba/settings.json'
    initial = b'{"theme":"light","terminal_theme":"light","language":"zh-CN"}'
    cfg.write_bytes(initial)
    (t.work / 'sample.txt').write_bytes(b'test')
    t.launch()
    record = exchange()
    concurrent()
    idle_writer()
    protected()
    assert not list(cfg.parent.glob('.taba-*'))
    record.update(backend=t.backend, merged=True, same_field_conflict=True, restart=True,
                  read_only=True, invalid=True, idle_writer=True, elf=hashlib.sha256(t.exe.read_bytes()).hexdigest())
    (t.out / 'settings.json').write_text(json.dumps(record, indent=2) + '\n')
    print(json.dumps(record))
