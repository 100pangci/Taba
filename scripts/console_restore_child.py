"""An isolated parent for Taba. Check the inherited ConPTY handles after Taba returns."""

import ctypes as C
import subprocess
import sys
from ctypes import wintypes as W

kernel = C.WinDLL("kernel32", use_last_error=True)
kernel.GetStdHandle.restype = W.HANDLE
kernel.GetStdHandle.argtypes = [W.DWORD]
kernel.GetConsoleMode.argtypes = [W.HANDLE, C.POINTER(W.DWORD)]


def mode(index):
    out = W.DWORD()
    if not kernel.GetConsoleMode(kernel.GetStdHandle(index), C.byref(out)):
        raise C.WinError(C.get_last_error())
    return out.value


before = [mode(-10), mode(-11)]
status = subprocess.run(sys.argv[1:], shell=False).returncode
after = [mode(-10), mode(-11)]
if before != after or status != 0:
    print("restore failed", before, after, status, flush=True)
    sys.exit(1)
print("restored", before, after, flush=True)
if input() != "Taba ok 测试":
    sys.exit(2)
print("echo ok", flush=True)
