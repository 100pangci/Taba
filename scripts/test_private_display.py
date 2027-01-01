"""The package test harness may only retry a still-live, private X server."""
import os
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import Mock, patch

from Xlib import display, error


class DisplayNumber(unittest.TestCase):
    def read_number(self, data, *, keep_open=False):
        read = runpy.run_path(str(Path(__file__).with_name('desktop_linux.py')))['display_number']
        r, w = os.pipe()
        try:
            os.write(w, data)
            if not keep_open:
                os.close(w)
                w = None
            # Force short reads even when the kernel coalesces two writes.
            real_read = os.read
            with patch.object(os, 'read', side_effect=lambda fd, size: real_read(fd, 1)):
                return read(r, timeout=0 if keep_open else 1)
        finally:
            os.close(r)
            if w is not None:
                os.close(w)

    def test_digits_and_terminator_arrive_separately(self):
        self.assertEqual(self.read_number(b'123\n'), b'123')

    def test_truncated_invalid_and_hung_server(self):
        for data in (b'', b'2', b'\n', b' 1\n', b':1\n', b'2' * 32 + b'\n'):
            with self.subTest(data=data), self.assertRaises(ValueError):
                self.read_number(data)
        with self.assertRaises(TimeoutError):
            self.read_number(b'42', keep_open=True)


class PrivateDisplay(unittest.TestCase):
    def setUp(self):
        self.connect = runpy.run_path(str(Path(__file__).with_name('desktop_linux.py')))['private_display']
        self.server = Mock()
        self.server.poll.return_value = None

    def test_delayed_socket(self):
        failure = error.DisplayConnectionError(':99', 'not ready')
        failure.__context__ = ConnectionRefusedError()
        ready = object()
        with patch.object(display, 'Display', side_effect=[failure, ready]) as open_display:
            self.assertIs(self.connect(':99', self.server), ready)
            self.assertEqual([call.args for call in open_display.call_args_list], [(':99',), (':99',)])

    def test_denied_or_dead_server_never_retried(self):
        denied = error.DisplayConnectionError(':99', 'not authorised')
        with patch.object(display, 'Display', side_effect=denied) as open_display:
            with self.assertRaises(error.DisplayConnectionError):
                self.connect(':99', self.server)
            self.server.poll.return_value = 1
            with self.assertRaises(RuntimeError):
                self.connect(':99', self.server)
            open_display.assert_called_once_with(':99')

    def test_no_implicit_or_remote_display(self):
        with patch.object(display, 'Display') as open_display:
            for name in ('', 'localhost:0', 'private:1', ':0:1'):
                with self.assertRaises(ValueError):
                    self.connect(name, self.server)
            open_display.assert_not_called()


class WindowProbe(unittest.TestCase):
    def test_interleaved_windows_require_fresh_complete_observations(self):
        layout = runpy.run_path(str(Path(__file__).with_name('verify_integration_gui.py')))['window_layout']
        focused = b'TABA_UI frame active=true loading=false busy=false depth=0\n'
        blurred = focused.replace(b'active=true', b'active=false')
        first = focused + b'TABA_UI layout rows=1 cursor=0 top=0 tabs=1 active_tab=1 targets=\n'
        second = first.replace(b'cursor=0', b'cursor=1')
        primary = focused + b'TABA_UI layout rows=4 cursor=1 top=0 tabs=10 active_tab=10 targets=\n'
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'observations'
            path.write_bytes(first + primary + second[:-1])
            self.assertIsNone(layout(path, len(first), 1))
            self.assertEqual(layout(path, len(first), 10), (4, 1, 0, 10))
            path.write_bytes(first + primary + second + primary.replace(focused, blurred))
            self.assertEqual(layout(path, 0, 1), (1, 1, 0, 1))
            self.assertIsNone(layout(path, 0, 10))
            self.assertIsNone(layout(path, len(first + primary + second), 1))
            self.assertIsNone(layout(path, 0, 2))
            for state in (blurred, focused.replace(b'loading=false', b'loading=true'), b''):
                path.write_bytes(first.replace(focused, state))
                self.assertIsNone(layout(path, 0, 1))


class SelectionServer(unittest.TestCase):
    def test_reader_binds_both_x_servers_to_their_recorded_authority(self):
        check = runpy.run_path(str(Path(__file__).with_name('read_x_selection.py')))['selection_server']
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            home = root / 'clients'
            home.mkdir()
            client = home / 'client-authority'
            nested = home / 'run' / 'nested-auth'
            nested.parent.mkdir()
            outside = root / 'other'
            for path in (client, nested, outside):
                path.touch()
            for name, path, native in ((':47', client, ''), (':48', nested, 'wayland-2')):
                pair = home / 'server-pair'
                pair.write_text(f'{name}\n{path}\n{native}\n')
                self.assertEqual(check(home, name, path), name)
                for display_name, cookie in ((':49', path), (name, outside),
                                             (name, nested if path == client else client)):
                    with self.assertRaises(ValueError):
                        check(home, display_name, cookie)
            for display_name, path in (('localhost:0', client), (':47', outside)):
                pair.write_text(f'{display_name}\n{path}\n\n')
                with self.assertRaises(ValueError):
                    check(home, display_name, path)
            pair.unlink()
            with self.assertRaises(FileNotFoundError):
                check(home, ':47', client)


if __name__ == '__main__':
    unittest.main()
