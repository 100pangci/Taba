"""Exercise settings through real terminal input with an isolated preferences file."""
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import termios


def main():
    spec = importlib.util.spec_from_file_location('ui', Path(__file__).with_name('pty_linux.py'))
    ui = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(ui)
    ui.exe = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_STATE_HOME=tmp,
                   XDG_RUNTIME_DIR=tmp, TERM='xterm-256color', LC_ALL='C.UTF-8')
        for name in ('TABA_PORTABLE', 'DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS'):
            env.pop(name, None)
        cfg = root / 'taba/settings.json'
        cfg.parent.mkdir()
        initial = b'{"language":"en","last":"/private/recent"}'
        cfg.write_bytes(initial)
        theme = Path(__file__).resolve().parents[1] / 'crates/taba-classic/resources/themes/dark.json'
        (root / 'palette.json').write_bytes(theme.read_bytes())
        a = ui.Terminal(root, 135, 48, env=env, prefix='settings', root=root)
        try:
            def settings():
                a.menu(False, 3, 0, '')
                a.wait_for('On confirmation')

            def file_action(path, steps):
                a.key(*(['shift-tab'] * 7))
                a.paste(str(root / path))
                a.key(*(['tab'] * 4 + ['right'] * steps + ['tab', 'enter']))

            a.wait_for('palette.json')
            settings()
            file_action('palette.json', 7)
            a.wait_for('Theme preview.')
            assert cfg.read_bytes() == initial
            a.key('esc')
            assert cfg.read_bytes() == initial
            settings()
            file_action('palette.json', 7)
            a.wait_for('Theme preview.')
            a.click_button('OK')
            a.wait_for('Settings saved')
            current = json.loads(cfg.read_bytes())
            assert current['terminal_theme']['custom'] == json.loads(theme.read_bytes())
            assert current['theme'] == 'system'
            settings()
            file_action('safe.json', 1)
            a.wait_for('Settings saved')
            safe = root / 'safe.json'
            content = safe.read_bytes()
            assert b'private' not in content and b'editor' not in content
            settings()
            file_action('safe.json', 1)
            a.wait_for('Target exists or changed')
            a.key('f1')
            a.wait_for('Draft retained')
            a.key('esc')
            assert safe.read_bytes() == content
            a.key('esc')
            settings()
            a.key(*(['shift-tab'] * 5))
            a.paste('Alt+J')
            a.key('tab','right','tab','tab','enter')
            a.wait_for('Settings saved')
            bound = json.loads(cfg.read_bytes())['bindings']
            assert list(bound.values()) == ['alt-j'], bound
            a.key('q')
            assert a.process.wait(timeout=8) == 0
            assert termios.tcgetattr(a.fd) == a.initial_termios
            print('Preview cancel/save, safe export, conflict, binding and termios passed')
        finally:
            a.close()


if __name__ == '__main__':
    main()
