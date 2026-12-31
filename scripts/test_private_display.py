"""The package test harness may only retry a still-live, private X server."""
from pathlib import Path
import runpy
import unittest
from unittest.mock import Mock, patch

from Xlib import display, error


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
