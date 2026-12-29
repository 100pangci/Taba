"""Isolated real KDE sessions for file-transfer and document acceptance.

XTEST talks exclusively to an authenticated rootful Xwayland server inside
isolated-kde.sh. For the Wayland route that server hosts one virtual monitor
of a second KWin. Clients of the inner KWin have no DISPLAY and must use
wl_surface, wl_keyboard, wl_pointer and wl_data_device directly.
"""
import json
import os
from pathlib import Path
import secrets
import select
import signal
import struct
import subprocess as sp
import time

from Xlib import display, X, XK
from Xlib.ext import xtest


def wait(check, label, timeout=10):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = check()
        if result:
            return result
        time.sleep(.07)
    raise AssertionError('timeout ' + label)


class Desktop:
    def __init__(self, exe, out, backend):
        parent = Path.home()
        assert os.environ.get('TABA_VIRTUAL_KWIN') == '1'
        assert parent.parent == Path('/tmp') and parent.name.startswith('taba-kde.')
        assert Path(os.environ['WAYLAND_DISPLAY']) == parent / 'run/taba-virtual'
        assert not os.getenv('DISPLAY') and not os.getenv('WAYLAND_SOCKET')
        assert backend in ('wayland', 'x11')
        os.umask(0o077)
        self.exe = Path(exe).resolve(strict=True)
        self.out = Path(out).resolve()
        self.out.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.home = parent / 'clients'
        self.home.mkdir()
        self.work = self.home / 'work'
        self.work.mkdir()
        self.wayland = backend == 'wayland'
        self.backend = backend
        self.trace = self.home / 'probe'
        self.server_log = self.home / 'server'
        self.children = []
        self.env = dict(os.environ)
        for var in ['DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS',
                    'XDG_ACTIVATION_TOKEN', 'GDK_BACKEND', 'LANGUAGE', 'LC_ALL', 'XAUTHORITY']:
            self.env.pop(var, None)
        self.env.update(XDG_SESSION_TYPE=backend, QT_QPA_PLATFORM='wayland' if self.wayland else 'xcb',
                        HOME=str(self.home), LANG='C.UTF-8', LC_MESSAGES='en_US.UTF-8', KDE_NO_GLOBAL_MENU='1')
        for var, value in [('CONFIG_HOME', 'config'), ('DATA_HOME', 'data'), ('STATE_HOME', 'state'),
                           ('RUNTIME_DIR', 'run'), ('CACHE_HOME', 'cache')]:
            (self.home / value).mkdir()
            self.env['XDG_' + var] = str(self.home / value)
        cfg = self.home / 'config/taba'
        cfg.mkdir()
        (cfg / 'settings.json').write_text(json.dumps(dict(language='zh-CN', theme='light')))
        # Disable onboarding only in this disposable user profile.
        (self.home / 'config/dolphinrc').write_text(
            '[General]\nShowFullPathInTitlebar=false\nVersion=220\n'
            '[KFileDialog Settings]\nShow hidden files=false\n')
        (self.home / 'config/kwinrc').write_text(
            '[Compositing]\nAnimationSpeed=0\n[Windows]\nFocusStealingPreventionLevel=0\n'
            '[Plugins]\noverviewEnabled=false\n')

    def spawn(self, args, sink=None, **kw):
        with (sink or self.server_log).open('ab') as log:
            child = sp.Popen(args, env=kw.pop('env', self.env), cwd=kw.pop('cwd', self.work),
                             stdin=sp.DEVNULL, stdout=kw.pop('stdout', sp.DEVNULL) or log,
                             stderr=log, start_new_session=True, **kw)
        self.children.append(child)
        return child

    def run(self, *args, **kw):
        return sp.check_output(args, env=self.env, timeout=10, stderr=sp.DEVNULL, **kw)

    def __enter__(self):
        try:
            self.connect()
            return self
        except Exception:
            self.__exit__(None, None, None)
            raise

    def connect(self):
        auth = self.home / 'authority'
        cookie = secrets.token_bytes(16)

        def packet(data):
            return struct.pack('!H', len(data)) + data

        def record(number):
            return b'\xff\xff' + packet(b'') + packet(number) + packet(b'MIT-MAGIC-COOKIE-1') + packet(cookie)

        auth.write_bytes(record(b''))
        r, w = os.pipe()
        try:
            self.xserver = self.spawn(['/usr/bin/Xwayland', '-displayfd', str(w), '-nolisten', 'tcp',
                                       '-geometry', '1800x1050', '-auth', auth, '-noreset'],
                                      pass_fds=(w,), env=dict(os.environ))
            os.close(w)
            assert select.select([r], [], [], 10)[0]
            number = os.read(r, 32).strip()
            assert number.isdigit()
        finally:
            os.close(r)
        self.name = ':' + number.decode()
        auth.write_bytes(record(number) + b'\x01\x00' + packet(os.uname().nodename.encode())
                         + packet(number) + packet(b'MIT-MAGIC-COOKIE-1') + packet(cookie))
        os.environ['XAUTHORITY'] = str(auth)
        self.d = display.Display(self.name)
        self.screen = self.d.screen().root
        bus = self.spawn(['dbus-daemon', '--session', '--nofork', '--print-address=1'], stdout=sp.PIPE)
        self.env['DBUS_SESSION_BUS_ADDRESS'] = bus.stdout.readline().decode().strip()
        assert self.env['DBUS_SESSION_BUS_ADDRESS']
        if self.wayland:
            self.compositor = self.spawn(['kwin_wayland', '--x11-display', self.name, '--width', '1760',
                                          '--height', '1000', '--no-lockscreen', '--socket', 'nested'],
                                         env=dict(self.env, DISPLAY=self.name, XAUTHORITY=str(auth),
                                                  QT_LOGGING_RULES='kwin_scripting.debug=true;js.debug=true'),
                                         stdout=None)
            self.env['WAYLAND_DISPLAY'] = str(self.home / 'run/nested')
            wait(lambda: Path(self.env['WAYLAND_DISPLAY']).is_socket(), 'native socket')
            self.output = wait(lambda: next((w for w in self.windows() if w.get_geometry().width > 1550), None),
                               'nested compositor')
            self.activate(self.output)
        else:
            self.env.update(DISPLAY=self.name, XAUTHORITY=str(auth))
        self.run('dbus-update-activation-environment', 'WAYLAND_DISPLAY' if self.wayland else 'DISPLAY',
                 'XDG_CURRENT_DESKTOP', 'XDG_SESSION_TYPE', 'QT_QPA_PLATFORM')

    def windows(self):
        return [w for w in self.screen.query_tree().children
                if w.get_attributes().map_state == X.IsViewable and w.get_geometry().width >= 175
                and w.get_geometry().height >= 100]

    def activate(self, win):
        win.configure(stack_mode=X.Above)
        win.set_input_focus(X.RevertToParent, X.CurrentTime)
        self.d.sync()

    def key(self, *actions):
        for action in actions:
            codes = [self.d.keysym_to_keycode(XK.string_to_keysym(s)) for s in action.split('+')]
            assert all(codes), action
            for code in codes:
                xtest.fake_input(self.d, X.KeyPress, code)
            for code in reversed(codes):
                xtest.fake_input(self.d, X.KeyRelease, code)
            self.d.sync()
            time.sleep(.17)

    def move(self, x, y):
        if self.wayland:
            g = self.output.get_geometry()
            x, y = x + g.x, y + g.y
        xtest.fake_input(self.d, X.MotionNotify, x=int(x), y=int(y))
        self.d.sync()

    def button(self, down, button=1):
        xtest.fake_input(self.d, X.ButtonPress if down else X.ButtonRelease, button)
        self.d.sync()
        time.sleep(.06)

    def click(self, x, y, count=1, button=1):
        self.move(x, y)
        time.sleep(.1)
        for _ in range(count):
            self.button(True, button)
            self.button(False, button)
        time.sleep(.24)

    def latest(self, kind='frame', offset=0):
        if self.app.poll() is not None:
            raise AssertionError(('Taba exited', self.app.returncode))
        lines = self.trace.read_bytes()[offset:].decode(errors='replace').splitlines()
        prefix = 'TABA_UI ' + kind + ' '
        return next((s for s in reversed(lines) if s.startswith(prefix)), '')

    def frame(self, *conditions, offset=0, kind='frame', timeout=10):
        def check():
            line = self.latest(kind, offset)
            if line and all(c in line for c in conditions):
                return line
        try:
            return wait(check, str(conditions), timeout)
        except AssertionError:
            print(self.latest(), self.latest('layout'), flush=True)
            raise

    def launch(self):
        self.app = self.spawn([self.exe, '--gui', '--', self.work], sink=self.trace,
                              env=dict(self.env, TABA_UI_PROBE='1'))
        if not self.wayland:
            self.win = wait(lambda: next((w for w in self.windows() if w.get_geometry().width > 700), None),
                            'Taba window')
            self.activate(self.win)
        self.frame('active=true', 'loading=false', 'depth=0', timeout=18)
        self.frame('rows=', kind='layout')
        time.sleep(.3)

    def capture(self, tag, rect=None, private=False):
        time.sleep(.4)
        win = self.output if self.wayland else self.screen
        args = ['magick', 'import', '-silent', '-window', str(win.id), '-strip']
        if rect:
            args.extend(['-crop', rect, '+repage'])
        path = (self.home if private else self.out) / (tag + '.png')
        sp.run([*args, path], env=dict(self.env, DISPLAY=self.name, XAUTHORITY=str(self.home/'authority')),
               timeout=10, check=True)
        return path

    def __exit__(self, *exc):
        if exc[0] and self.server_log.exists():
            # Do not print arbitrary application logs, titles, paths or payloads.
            log = self.server_log.read_text(errors='replace')
            print('server diagnostics', [s for s in ['Permission denied', 'dbus error', 'Failed to initialize',
                  'could not connect', 'No backend', 'No such file', 'already running'] if s in log], flush=True)
        for proc in reversed(self.children):
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=3)
                except sp.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()

    def kwin(self, snippet):
        assert self.wayland
        tag = 'lab' + secrets.token_hex(6)
        script = self.home / (tag + '.js')
        script.write_text(snippet.replace('REPORT', tag))
        def call(path, *args):
            return self.run('qdbus-qt6', 'org.kde.KWin', path, *args).strip().decode()
        offset = self.server_log.stat().st_size
        number = call('/Scripting', 'org.kde.kwin.Scripting.loadScript', str(script), tag)
        assert number.isdigit(), number
        try:
            call('/Scripting/Script' + number, 'org.kde.kwin.Script.run')
            time.sleep(.28)
            data = self.server_log.read_bytes()[offset:].decode(errors='replace')
            return [line.split(tag + ':', 1)[1] for line in data.splitlines() if tag + ':' in line]
        finally:
            call('/Scripting', 'org.kde.kwin.Scripting.unloadScript', tag)

    def kwin_windows(self):
        return self.kwin("""
        for (const w of workspace.windowList()) {
            if (!w.normalWindow) continue;
            const g = w.clientGeometry;
            console.warn("REPORT:" + [w.resourceClass, w.active, g.x, g.y, g.width, g.height].join(','));
        }""")

    def quit(self):
        self.key('F9', *(['Down'] * 8), 'Return')
        assert self.app.wait(timeout=8) == 0
