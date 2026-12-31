"""The package test harness may only retry a still-live, private X server."""
import os
from pathlib import Path
import runpy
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


if __name__ == '__main__':
    unittest.main()
