"""Isolated real KDE sessions for file-transfer and document acceptance.

XTEST talks only to a new authenticated Xwayland inside isolated-kde.sh
or a separate Xvfb for synthetic package screenshots. The 'x11' route
uses the test X server directly. Otherwise it hosts a monitor for another
KWin. 'wayland' clients have no DISPLAY. 'xwayland' clients use that
KWin's private rootless X server and have no WAYLAND_DISPLAY. The mixed
routes name Taba's backend first and Dolphin's second. Only KWin connects
the two desktops' selections and drag protocols.
"""
import json
import os
from pathlib import Path
import re
import secrets
import select
import shutil
import signal
import struct
import subprocess as sp
import time

from Xlib import display, error, X, XK
from Xlib.ext import xtest


def wait(check, label, timeout=10):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = check()
        if result:
            return result
        time.sleep(.07)
    raise AssertionError('timeout ' + label)


def display_number(fd, timeout=10):
    # Xwayland can write the digits and newline separately. Closing on
    # the first read would make its second write fail with EPIPE.
    deadline = time.monotonic() + timeout
    data = b''
    while len(data) < 32:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([fd], [], [], remaining)[0]:
            raise TimeoutError('private display number not received')
        chunk = os.read(fd, 32 - len(data))
        if not chunk:
            break
        data += chunk
        if b'\n' in data:
            if data.endswith(b'\n') and data[:-1].isdigit():
                return data[:-1]
            break
    raise ValueError('invalid or incomplete private display number')


def private_display(name, server):
    if not re.fullmatch(r':[0-9]+', name):
        raise ValueError('a local display number is required')

    def monitor():
        if server.poll() is not None:
            raise RuntimeError('private X server exited before accepting connections')
        try:
            return display.Display(name)
        except error.DisplayConnectionError as exc:
            # displayfd may be written before accept(). Never retry auth errors
            # or a connection to any other display.
            if not isinstance(exc.__context__, ConnectionRefusedError):
                raise
            return None

    return wait(monitor, 'private monitor', timeout=3)


def probe_box(trace, app, identifier, group='buttons', offset=0, *, only=False):
    """Locate a real control in the latest GPUI layout at the current scale."""
    pattern = re.compile(r'(?:^|[|])' + re.escape(identifier) + r'@(\d+),(\d+),(\d+),(\d+)[|]')

    def read():
        if app.poll() is not None:
            raise RuntimeError('Taba exited before showing the control')
        with trace.open('rb') as stream:
            stream.seek(offset)
            layouts = [line for line in stream if line.startswith(b'TABA_UI layout ')]
        if not layouts:
            return None
        field = layouts[-1].decode(errors='replace').split(group+'=', 1)
        if len(field) != 2:
            return None
        area = field[1].split(' ', 1)[0]
        if only and area.count('@') != 1:
            return None
        match = pattern.search(area)
        return tuple(map(int, match.groups())) if match else None

    return wait(read, 'control ' + identifier, timeout=6)


def statx_delay(source, log):
    # Keep concurrent system calls on separate streams so one thread's
    # "unfinished" marker cannot split another thread's event.
    return ['strace', '-qq', '-ff', '--kill-on-exit', '--seccomp-bpf', '-ttt', '-T', '-P', source,
            '-o', log, '-e', 'trace=statx', '-e', 'inject=statx:delay_enter=5000ms']


def delayed_calls(log):
    for stream in log.parent.glob(log.name+'.*'):
        if not stream.stat().st_size:
            continue
        for line in stream.read_text(errors='replace').splitlines():
            found = re.search(r'(\d{10}\.\d+) statx\(AT_FDCWD, .* \(DELAYED\) <([\d.]+)>', line)
            if found:
                yield tuple(map(float, found.groups()))


class Desktop:
    def __init__(self, exe, out, backend, *, xvfb_root=None, rime=False, capture_root=None):
        self.rime = rime
        self.xvfb = xvfb_root is not None
        if self.xvfb:
            assert backend == 'x11'
            parent = Path(xvfb_root)
            assert not any(parent.iterdir())
        else:
            parent = Path.home()
            assert os.environ.get('TABA_VIRTUAL_KWIN') == '1'
            assert parent.parent == Path('/tmp') and parent.name.startswith('taba-kde.')
            assert Path(os.environ['WAYLAND_DISPLAY']) == parent / 'run/taba-virtual'
            assert not os.getenv('DISPLAY') and not os.getenv('WAYLAND_SOCKET')
            assert backend in ('wayland', 'x11', 'xwayland', 'xwayland-native', 'native-xwayland')
            if capture_root is not None:
                # Use the same private path length as the Xvfb capture job.
                # Wrapped fields must keep their layout and redaction bounds.
                parent = Path(capture_root).resolve(strict=True)
                assert backend == 'x11' and parent.parent == Path('/tmp')
                assert parent.name.startswith('taba-display-') and not any(parent.iterdir())
        os.umask(0o077)
        self.exe = Path(exe).resolve(strict=True)
        self.out = Path(out).resolve()
        self.out.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.home = parent / 'clients'
        self.home.mkdir()
        self.work = self.home / 'work'
        self.work.mkdir()
        # On a nested monitor KWin handles focus and draws the title bars.
        self.wayland = backend != 'x11'
        self.rootless = 'xwayland' in backend
        self.dolphin_env = None
        self.backend = backend
        self.trace = self.home / 'probe'
        self.server_log = self.home / 'server'
        self.children = []
        self.env = dict(os.environ)
        for var in ['DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS',
                    'XDG_ACTIVATION_TOKEN', 'GDK_BACKEND', 'LANGUAGE', 'LC_ALL', 'XAUTHORITY',
                    'WAYLAND_SOCKET', 'TABA_RAR', 'RAR']:
            self.env.pop(var, None)
        self.env.update(XDG_SESSION_TYPE='wayland' if self.wayland else 'x11', QT_QPA_PLATFORM='wayland' if self.wayland else 'xcb',
                        HOME=str(self.home), LANG='C.UTF-8', LC_MESSAGES='en_US.UTF-8', KDE_NO_GLOBAL_MENU='1')
        for var, value in [('CONFIG_HOME', 'config'), ('DATA_HOME', 'data'), ('STATE_HOME', 'state'),
                           ('RUNTIME_DIR', 'run'), ('CACHE_HOME', 'cache')]:
            (self.home / value).mkdir()
            self.env['XDG_' + var] = str(self.home / value)
        if self.xvfb:
            self.env.update(XDG_CURRENT_DESKTOP='TabaTest', XDG_SESSION_DESKTOP='TabaTest')
        cfg = self.home / 'config/taba'
        cfg.mkdir()
        (cfg / 'settings.json').write_text(json.dumps(dict(language='zh-CN', theme='light')))
        # Disable onboarding only in this disposable user profile.
        (self.home / 'config/dolphinrc').write_text(
            '[General]\nShowFullPathInTitlebar=false\nVersion=220\n'
            '[KFileDialog Settings]\nShow hidden files=false\n')
        (self.home / 'config/kwinrulesrc').write_text(
            '[General]\ncount=2\nrules=taba,dolphin\n'
            '[taba]\nDescription=Taba\nwmclass=taba\nwmclassmatch=2\nposition=0,0\npositionrule=3\nsize=990,760\nsizerule=3\n'
            '[dolphin]\nDescription=Dolphin\nwmclass=dolphin\nwmclassmatch=2\nposition=1000,0\npositionrule=3\nsize=760,890\nsizerule=3\n')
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
            server = (['Xvfb', '-screen', '0', '1440x900x24', '-dpi', '96']
                      if self.xvfb else ['/usr/bin/Xwayland', '-geometry', '1800x1050'])
            try:
                self.xserver = self.spawn([*server, '-displayfd', str(w), '-nolisten', 'tcp',
                                           '-auth', auth, '-noreset'], pass_fds=(w,),
                                          env=self.env if self.xvfb else dict(os.environ))
            finally:
                os.close(w)
            number = display_number(r)
        finally:
            os.close(r)
        self.name = ':' + number.decode()
        auth = self.home / 'client-authority'
        auth.write_bytes(record(number) + b'\x01\x00' + packet(os.uname().nodename.encode())
                         + packet(number) + packet(b'MIT-MAGIC-COOKIE-1') + packet(cookie))
        os.environ['XAUTHORITY'] = str(auth)
        self.d = private_display(self.name, self.xserver)
        self.screen = self.d.screen().root
        bus = self.spawn(['dbus-daemon', '--session', '--nofork', '--print-address=1'], stdout=sp.PIPE)
        self.env['DBUS_SESSION_BUS_ADDRESS'] = bus.stdout.readline().decode().strip()
        assert self.env['DBUS_SESSION_BUS_ADDRESS']
        if self.wayland:
            args = ['kwin_wayland', '--x11-display', self.name, '--width', '1760',
                    '--height', '1000', '--no-lockscreen']
            if self.rootless:
                script = self.home/'monitor'
                script.write_text('#!/bin/sh\nprintf "%s\\n" "$DISPLAY" "$XAUTHORITY" "$WAYLAND_DISPLAY" > "$HOME/server-pair"\n')
                script.chmod(0o700)
                # Let the wrapper allocate the rootless pair, including its
                # own MIT cookie. Never fall back to the outer X11 monitor.
                args[0] = 'kwin_wayland_wrapper'
                args.extend(['--xwayland', str(script)])
            else:
                args.extend(['--socket', 'nested'])
                if self.rime:
                    args.extend(['--inputmethod', '/usr/bin/fcitx5 --disable=xcb,xim,clipboard'])
            self.compositor = self.spawn(args,
                                         env=dict(self.env, DISPLAY=self.name, XAUTHORITY=str(auth),
                                                  QT_LOGGING_RULES='kwin_scripting.debug=true;js.debug=true'),
                                         stdout=None)
            if not self.rootless:
                self.env['WAYLAND_DISPLAY'] = str(self.home / 'run/nested')
                wait(lambda: Path(self.env['WAYLAND_DISPLAY']).is_socket(), 'native socket')
            self.output = wait(lambda: next((w for w in self.windows() if w.get_geometry().width > 1550), None),
                               'nested compositor')
            self.activate(self.output)
            if self.rootless:
                pair = self.home/'server-pair'
                wait(lambda: pair.is_file() and pair.stat().st_size, 'isolated Xwayland')
                display_name, cookie_path, socket_name = pair.read_text().splitlines()
                assert display_name.startswith(':') and display_name != self.name
                assert Path(cookie_path).resolve(strict=True).is_relative_to(self.home)
                native = (self.home/'run'/socket_name).resolve(strict=True)
                assert native.is_relative_to(self.home/'run') and native.is_socket()
                xenv = dict(self.env, DISPLAY=display_name, XAUTHORITY=cookie_path, QT_QPA_PLATFORM='xcb')
                wenv = dict(self.env, WAYLAND_DISPLAY=str(native), QT_QPA_PLATFORM='wayland')
                assert 'WAYLAND_DISPLAY' not in xenv and 'DISPLAY' not in wenv
                self.env = wenv if self.backend == 'native-xwayland' else xenv
                self.dolphin_env = wenv if self.backend == 'xwayland-native' else xenv
        else:
            self.env.update(DISPLAY=self.name, XAUTHORITY=str(auth))
            # The selection probe must verify both the server and its client
            # authority. A direct X11 session has no paired Wayland socket.
            (self.home / 'server-pair').write_text(f'{self.name}\n{auth}\n\n')
        self.run('dbus-update-activation-environment', 'WAYLAND_DISPLAY' if 'WAYLAND_DISPLAY' in self.env else 'DISPLAY',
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
            # Preserve an actual modifier interval across the XTEST → KWin
            # → wl_keyboard boundary. Zero-duration chords can be reordered
            # by the nested input backend.
            for code in codes:
                xtest.fake_input(self.d, X.KeyPress, code)
                if len(codes) > 1 and self.wayland:
                    self.d.sync()
                    time.sleep(.05)
            for code in reversed(codes):
                xtest.fake_input(self.d, X.KeyRelease, code)
                if len(codes) > 1 and self.wayland:
                    self.d.sync()
                    time.sleep(.035)
            self.d.sync()
            time.sleep(.17 if len(action) > 1 else .045)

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

    def launch(self, prefix=()):
        self.app = self.spawn([*prefix, self.exe, '--gui', '--', self.work], sink=self.trace,
                              env=dict(self.env, TABA_UI_PROBE='1'))
        if not self.wayland:
            self.win = wait(lambda: next((w for w in self.windows()
                            if w.get_geometry().width > 700 and w != getattr(self, 'dwin', None)
                            and 'dolphin' not in str(w.get_wm_class()).lower()), None), 'Taba window')
            self.activate(self.win)
        self.frame('active=true', 'loading=false', 'depth=0', timeout=18)
        self.frame('rows=', kind='layout')
        time.sleep(.3)

    def capture(self, tag, rect=None, private=False):
        time.sleep(.4)
        win = self.output if self.wayland else self.screen
        args = (['magick'] if shutil.which('magick') else []) + [
            'import', '-silent', '-window', str(win.id), '-strip']
        if rect:
            args.extend(['-crop', rect, '+repage'])
        path = (self.home if private else self.out) / (tag + '.png')
        sp.run([*args, path], env=dict(self.env, DISPLAY=self.name, XAUTHORITY=str(self.home/'client-authority')),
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

    def quit(self):
        self.key('F9', *(['Down'] * 8), 'Return')
        assert self.app.wait(timeout=8) == 0

    def offers(self, action, offset=0, timeout=8):
        def events():
            lines = self.trace.read_bytes()[offset:].decode(errors='replace').splitlines()
            return [s for s in lines if s.startswith('TABA_UI files ')]
        try:
            wait(lambda: any(s.startswith('TABA_UI files ' + action + ' ') for s in events()), action, timeout)
        except AssertionError:
            print('transfer events', events()[-12:], self.latest(), self.latest('layout'), flush=True)
            raise

    def dolphin(self, path):
        self.manager = self.spawn(['dolphin', '--new-window', str(path)], env=self.dolphin_env or self.env)
        time.sleep(1.6)
        if self.wayland:
            self.frame("viewport=990x", kind="layout")
        else:
            self.dwin = wait(lambda: next((w for w in self.windows() if w.get_wm_class() and
                         'dolphin' in str(w.get_wm_class()).lower()), None), 'Dolphin')
            self.win.configure(x=0, y=0, width=990, height=760)
            self.dwin.configure(x=1000, y=0, width=760, height=890)
            self.d.sync()
            time.sleep(.4)

    def focus(self, app):
        if not self.wayland:
            self.activate(self.win if app == 'taba' else self.dwin)
        else:
            self.click(300 if app=='taba' else 1350, 22)
        self.frame('active=' + ('true' if app == 'taba' else 'false'))
        time.sleep(.25)
