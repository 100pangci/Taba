"""Exercise the packaged DLL without COM registration or user configuration changes.

Run on 64-bit Windows with an installed Rust compiler and matching linker using
python -I scripts/verify_explorer.py <packaged-taba_explorer.dll>.
Only synthetic files and a recording-only taba.exe are used in a fresh temporary
directory. Every worker and receiver belongs to a kill-on-close Windows job.
The fixture is never a release artifact. This verifies direct COM activation and
stdin delivery, not Explorer menu installation, MSIX identity or the real GUI.
Workers have a 120-second deadline. For each invocation the job may contain
only the worker, one receiver and their Windows console hosts. Check process
images, unique receiver PID and the final job lifetime count. On failure, the
job is terminated and reaped before cleanup. Pipe stress queries the actual stdin
buffer capacity in the Windows fixture and requires a larger complete message.
Use --self-test for the platform-independent verifier regression tests.
"""

from __future__ import annotations

import ctypes
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path


ACTIONS = ("open", "extract-here", "extract-named", "extract", "add", "quick-add")
MAX_BYTES = 16 * 1024 * 1024
MAX_PATH_BYTES = 1024 * 1024
MAGIC = b"TABAPTH1"


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def encode_strings(values: list[str]) -> bytes:
    encoded = [value.encode("utf-8") for value in values]
    return struct.pack("<I", len(encoded)) + b"".join(
        struct.pack("<I", len(value)) + value for value in encoded
    )


def decode_strings(data: bytes, *, allow_empty: bool = False) -> list[str]:
    require(4 <= len(data) <= MAX_BYTES, "invalid record size")
    count = struct.unpack_from("<I", data)[0]
    require(1 <= count <= 100_000, "invalid item count")
    require(count <= (len(data) - 4) // 4, "truncated item lengths")
    offset = 4
    values = []
    for _ in range(count):
        require(offset + 4 <= len(data), "truncated item length")
        length = struct.unpack_from("<I", data, offset)[0]
        offset += 4
        require((allow_empty or length > 0) and length <= MAX_PATH_BYTES, "invalid item length")
        require(offset + length <= len(data), "truncated item")
        values.append(data[offset:offset + length].decode("utf-8", errors="strict"))
        offset += length
    require(offset == len(data), "trailing record bytes")
    return values


def encode_frame(paths: list[str]) -> bytes:
    return MAGIC + encode_strings(paths)


def decode_frame(data: bytes) -> list[str]:
    require(12 <= len(data) <= MAX_BYTES and data[:8] == MAGIC, "invalid TABAPTH1 header")
    return decode_strings(data[8:])


def verify_capture(arguments: bytes, frame: bytes, executable: str, action: str, paths: list[str]) -> None:
    expected_arguments = [executable, "--gui", "--action", action, "--paths-stdin"]
    require(decode_strings(arguments, allow_empty=True) == expected_arguments, "receiver argv differs")
    require(decode_frame(frame) == paths, "receiver paths or their order differ")
    require(frame == encode_frame(paths), "receiver TABAPTH1 bytes differ")


def receiver_pid(starts: bytes, worker: int) -> int:
    require(len(starts) == 4, f"expected one receiver PID, got {len(starts)} bytes")
    pid = struct.unpack("<I", starts)[0]
    require(pid not in (0, worker), "invalid receiver PID")
    return pid


def verify_members(before, after, worker, receiver, total):
    require(before.get(worker) == "worker", "worker missing before DLL load")
    require(before.items() <= after.items(), "worker or console host changed")
    require(after.get(receiver) == "receiver" and receiver not in before,
            "recorded receiver is not the new executable")
    for stage, group, owner in (("setup", before, worker),
                                ("invoke", {k: v for k, v in after.items() if k not in before}, receiver)):
        require(1 <= len(group) <= 2 and all(role == "conhost" for pid, role in group.items() if pid != owner),
                f"unexpected {stage} process list {list(group.values())}")
    require(total == len(after), f"unobserved job processes, saw {len(after)} of {total}")


def make_selection(directory: Path, action: str) -> list[str]:
    samples = directory / "samples"
    samples.mkdir()
    names = ["- leading 中文 🦀 100% %PATH% & (x)^!.zip", "--gui.zip", "日本語 space.7z"]
    if action == "quick-add":
        names += [f"- synthetic {index:04d} 中文 %TEMP% " + "x" * 48 + ".zip" for index in range(2048)]
    paths = []
    for name in names:
        path = samples / name
        path.write_bytes(b"synthetic Explorer COM input\n")
        paths.append(str(path))
    if action in ("open", "add", "quick-add"):
        path = samples / "- directory 空格 🦀 %USERPROFILE%"
        path.mkdir()
        paths.insert(1, str(path))
    return paths


class Guid(ctypes.Structure):
    _fields_ = [
        ("Data1", ctypes.c_uint32), ("Data2", ctypes.c_uint16),
        ("Data3", ctypes.c_uint16), ("Data4", ctypes.c_ubyte * 8),
    ]


def guid(value: str) -> Guid:
    return Guid.from_buffer_copy(uuid.UUID(value).bytes_le)


class BasicLimits(ctypes.Structure):
    _fields_ = [
        ("PerProcessUserTimeLimit", ctypes.c_int64), ("PerJobUserTimeLimit", ctypes.c_int64),
        ("LimitFlags", ctypes.c_uint32), ("MinimumWorkingSetSize", ctypes.c_size_t),
        ("MaximumWorkingSetSize", ctypes.c_size_t), ("ActiveProcessLimit", ctypes.c_uint32),
        ("Affinity", ctypes.c_size_t), ("PriorityClass", ctypes.c_uint32),
        ("SchedulingClass", ctypes.c_uint32),
    ]


class ExtendedLimits(ctypes.Structure):
    _fields_ = [
        ("BasicLimitInformation", BasicLimits), ("IoInfo", ctypes.c_uint64 * 6),
        ("ProcessMemoryLimit", ctypes.c_size_t), ("JobMemoryLimit", ctypes.c_size_t),
        ("PeakProcessMemoryUsed", ctypes.c_size_t), ("PeakJobMemoryUsed", ctypes.c_size_t),
    ]


class Accounting(ctypes.Structure):
    _fields_ = [
        ("Times", ctypes.c_int64 * 4), ("TotalPageFaultCount", ctypes.c_uint32),
        ("TotalProcesses", ctypes.c_uint32), ("ActiveProcesses", ctypes.c_uint32),
        ("TotalTerminatedProcesses", ctypes.c_uint32),
    ]


def bind(library, name, result, arguments):
    function = getattr(library, name)
    function.restype = result
    function.argtypes = arguments
    return function


class JobMembers(ctypes.Structure):
    _fields_ = [("assigned", ctypes.c_uint32), ("count", ctypes.c_uint32),
                ("pids", ctypes.c_size_t * 8)]


def query_job(handle, kind, result):
    # A null handle selects the calling process's immediate job, including
    # when the runner already placed the parent in an outer Windows job.
    query = bind(ctypes.WinDLL("kernel32", use_last_error=True), "QueryInformationJobObject",
                 ctypes.c_int32, [ctypes.c_void_p, ctypes.c_int32, ctypes.c_void_p,
                                   ctypes.c_uint32, ctypes.c_void_p])
    if not query(handle, kind, ctypes.byref(result), ctypes.sizeof(result), None):
        raise ctypes.WinError(ctypes.get_last_error())
    return result


def job_members(directory: Path) -> dict[int, str]:
    # A hidden console can still have a real system console host. Verify its
    # absolute executable in the live job. A matching basename is insufficient.
    members = query_job(None, 3, JobMembers())
    require(0 < members.count == members.assigned <= len(members.pids), "incomplete job process list")
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    pointer, integer = ctypes.c_void_p, ctypes.c_uint32
    system = bind(kernel, "GetSystemDirectoryW", integer, [ctypes.c_wchar_p, integer])
    open_process = bind(kernel, "OpenProcess", pointer, [integer, ctypes.c_int32, integer])
    close = bind(kernel, "CloseHandle", ctypes.c_int32, [pointer])
    image = bind(kernel, "QueryFullProcessImageNameW", ctypes.c_int32,
                 [pointer, integer, ctypes.c_wchar_p, ctypes.POINTER(integer)])
    buffer = ctypes.create_unicode_buffer(32768)
    require(0 < system(buffer, len(buffer)) < len(buffer), "system directory unavailable")
    allowed = {Path(sys.executable): "worker", directory / "taba.exe": "receiver",
               Path(buffer.value) / "conhost.exe": "conhost"}
    observed = {}
    for pid in members.pids[:members.count]:
        handle = open_process(0x1000, 0, pid)
        if not handle:
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            size = integer(len(buffer))
            if not image(handle, 0, buffer, ctypes.byref(size)):
                raise ctypes.WinError(ctypes.get_last_error())
            path = Path(buffer[:size.value])
            require(path in allowed, f"unexpected executable in invocation job: {path.name}")
            observed[pid] = allowed[path]
        finally:
            if not close(handle):
                raise ctypes.WinError(ctypes.get_last_error())
    require(len(observed) == members.count, "duplicate job process ID")
    return observed


class WindowsJob:
    def __init__(self):
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        pointer = ctypes.c_void_p
        integer = ctypes.c_uint32
        create = bind(kernel, "CreateJobObjectW", pointer, [pointer, ctypes.c_wchar_p])
        self.close_handle = bind(kernel, "CloseHandle", ctypes.c_int32, [pointer])
        self.assign_process = bind(kernel, "AssignProcessToJobObject", ctypes.c_int32, [pointer, pointer])
        self.terminate_processes = bind(kernel, "TerminateJobObject", ctypes.c_int32, [pointer, integer])
        configure = bind(kernel, "SetInformationJobObject", ctypes.c_int32,
                         [pointer, ctypes.c_int32, pointer, integer])
        require(ctypes.sizeof(ExtendedLimits) == 144, "unexpected 64-bit Job Object layout")
        self.handle = create(None, None)
        if not self.handle:
            raise ctypes.WinError(ctypes.get_last_error())
        limits = ExtendedLimits()
        limits.BasicLimitInformation.LimitFlags = 0x2000
        if not configure(self.handle, 9, ctypes.byref(limits), ctypes.sizeof(limits)):
            error = ctypes.WinError(ctypes.get_last_error())
            self.close()
            raise error

    def assign(self, process):
        if not self.assign_process(self.handle, int(process._handle)):
            raise ctypes.WinError(ctypes.get_last_error())

    def wait_empty(self):
        deadline = time.monotonic() + 5
        while True:
            accounting = query_job(self.handle, 1, Accounting())
            if accounting.ActiveProcesses == 0:
                return accounting
            require(time.monotonic() < deadline, "worker left a live receiver or compiler process")
            time.sleep(0.05)

    def close(self):
        if self.handle:
            handle, self.handle = self.handle, None
            if not self.close_handle(handle):
                raise ctypes.WinError(ctypes.get_last_error())


def run_worker(arguments: list[str], environment: dict[str, str], directory: Path, timeout: int) -> dict:
    job = WindowsJob()
    process = None
    completed = False
    try:
        process = subprocess.Popen(
            [sys.executable, "-I", str(Path(__file__).resolve()), "--worker", *arguments],
            cwd=directory, env=environment, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        job.assign(process)
        try:
            output, errors = process.communicate(b"!", timeout=timeout)
        except subprocess.TimeoutExpired as error:
            raise ValueError(f"{arguments[0]} worker exceeded {timeout}s") from error
        require(process.returncode == 0,
                f"{arguments[0]} worker exited {process.returncode}\n"
                + errors.decode("utf-8", errors="replace")[:4000]
                + output.decode("utf-8", errors="replace")[:4000])
        accounting = job.wait_empty()
        result = json.loads(output)
        if arguments[0] == "invoke":
            require(accounting.TotalTerminatedProcesses == 0, "job forcibly terminated a process")
            pid = receiver_pid((directory / "invocations.bin").read_bytes(), process.pid)
            before = {int(k): v for k, v in result.pop("before").items()}
            after = {int(k): v for k, v in result.pop("after").items()}
            verify_members(before, after, process.pid, pid, accounting.TotalProcesses)
            result["consoles"] = list(after.values()).count("conhost")
        completed = True
        return result
    finally:
        try:
            try:
                if not completed:
                    if not job.terminate_processes(job.handle, 1):
                        raise ctypes.WinError(ctypes.get_last_error())
                    job.wait_empty()
            finally:
                job.close()
        finally:
            if process is not None:
                if process.poll() is None:
                    process.kill()
                process.communicate(timeout=10)


def com_method(instance, index, result, arguments=()):
    require(bool(instance.value), "null COM object")
    table = ctypes.cast(instance, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
    require(bool(table[index]), "null COM method")
    return ctypes.WINFUNCTYPE(result, ctypes.c_void_p, *arguments)(table[index])


def release(instance):
    if instance.value:
        com_method(instance, 2, ctypes.c_uint32)(instance)
        instance.value = None


def check_hresult(result, operation):
    require(result == 0, f"{operation} returned HRESULT 0x{result & 0xffffffff:08x}")


def invoke_com(directory: Path, action: str, paths: list[str]) -> dict[int, str]:
    pointer = ctypes.c_void_p
    output_pointer = ctypes.POINTER(pointer)
    hresult = ctypes.c_int32
    ole = ctypes.WinDLL("ole32", use_last_error=True)
    shell = ctypes.WinDLL("shell32", use_last_error=True)
    initialize = bind(ole, "CoInitializeEx", hresult, [pointer, ctypes.c_uint32])
    uninitialize = bind(ole, "CoUninitialize", None, [])
    free = bind(ole, "CoTaskMemFree", None, [pointer])
    parse = bind(shell, "SHParseDisplayName", hresult,
                 [ctypes.c_wchar_p, pointer, output_pointer, ctypes.c_uint32, pointer])
    create_array = bind(shell, "SHCreateShellItemArrayFromIDLists", hresult,
                        [ctypes.c_uint32, ctypes.POINTER(pointer), output_pointer])
    initialized = initialize(None, 0x6)
    require(initialized in (0, 1), f"CoInitializeEx returned {initialized}")
    library = None
    factory, command, array = pointer(), pointer(), pointer()
    pidls = []
    try:
        for path in paths:
            pidl = pointer()
            result = parse(path, None, ctypes.byref(pidl), 0, None)
            pidls.append(pidl)
            check_hresult(result, "SHParseDisplayName")
            require(bool(pidl.value), "SHParseDisplayName returned a null PIDL")
        pidl_array = (pointer * len(pidls))(*(pidl.value for pidl in pidls))
        check_hresult(create_array(len(pidls), pidl_array, ctypes.byref(array)),
                      "SHCreateShellItemArrayFromIDLists")
        count = ctypes.c_uint32()
        check_hresult(com_method(array, 7, hresult, [ctypes.POINTER(ctypes.c_uint32)])(
            array, ctypes.byref(count)), "IShellItemArray.GetCount")
        require(count.value == len(paths), "native shell array item count differs")
        setup = job_members(directory)
        library = ctypes.WinDLL(str(directory / "taba_explorer.dll"), winmode=0x900)
        get_class = bind(library, "DllGetClassObject", hresult,
                         [ctypes.POINTER(Guid), ctypes.POINTER(Guid), output_pointer])
        can_unload = bind(library, "DllCanUnloadNow", hresult, [])
        check_hresult(can_unload(), "initial DllCanUnloadNow")
        class_id = guid(f"B749B42A-5E11-44E9-A2C1-E75AA4490D{ACTIONS.index(action) + 1:02d}")
        factory_id = guid("00000001-0000-0000-C000-000000000046")
        command_id = guid("A08CE4D0-FA25-44AB-B57C-C7B1C323E0B9")
        check_hresult(get_class(ctypes.byref(class_id), ctypes.byref(factory_id), ctypes.byref(factory)),
                      "DllGetClassObject")
        check_hresult(com_method(factory, 3, hresult, [pointer, ctypes.POINTER(Guid), output_pointer])(
            factory, None, ctypes.byref(command_id), ctypes.byref(command)), "CreateInstance")
        require(can_unload() == 1, "live COM objects were reported unloadable")
        canonical = Guid()
        check_hresult(com_method(command, 6, hresult, [ctypes.POINTER(Guid)])(
            command, ctypes.byref(canonical)), "GetCanonicalName")
        require(bytes(canonical) == bytes(class_id), "command CLSID differs")
        check_hresult(com_method(command, 8, hresult, [pointer, pointer])(
            command, array, None), "IExplorerCommand.Invoke")
        release(array)
        release(command)
        release(factory)
        check_hresult(can_unload(), "final DllCanUnloadNow")
        return setup
    finally:
        release(array)
        release(command)
        release(factory)
        for pidl in pidls:
            if pidl.value:
                free(pidl)
        if library is not None:
            kernel = ctypes.WinDLL("kernel32", use_last_error=True)
            unload = bind(kernel, "FreeLibrary", ctypes.c_int32, [pointer])
            if not unload(library._handle):
                raise ctypes.WinError(ctypes.get_last_error())
        uninitialize()


def verify_invocation(directory: Path, action: str) -> dict:
    require(action in ACTIONS, "unknown action")
    paths = make_selection(directory, action)
    frame = encode_frame(paths)
    stress = action == "quick-add"
    if stress:
        require(sum(len(path.encode("utf-16-le")) // 2 + 1 for path in paths) > 32_767,
                "selection does not exceed the Windows command-line limit")
        require(len(frame) > 65_536, "selection is too small for the pipe regression")
    setup = invoke_com(directory, action, paths)
    arguments_path, input_path = directory / "argv.bin", directory / "stdin.bin"
    deadline = time.monotonic() + 10
    while not (arguments_path.is_file() and input_path.is_file()):
        require(time.monotonic() < deadline, "receiver did not publish complete argv and stdin records")
        time.sleep(0.02)
    verify_capture(arguments_path.read_bytes(), input_path.read_bytes(),
                   str(directory / "taba.exe"), action, paths)
    after = job_members(directory)
    (directory / "observed").touch(exist_ok=False)
    deadline = time.monotonic() + 5
    while not (directory / "finished").is_file():
        require(time.monotonic() < deadline, "receiver did not acknowledge observation")
        time.sleep(0.02)
    require((directory / "finished").read_bytes() == b"ok", "invalid receiver completion")
    return {"action": action, "items": len(paths), "bytes": len(frame),
            "pipe_stress": stress, "before": setup, "after": after}


def pe_machine(path: Path) -> int:
    with path.open("rb") as stream:
        header = stream.read(64)
        require(len(header) == 64 and header[:2] == b"MZ", f"not a PE file {path.name}")
        stream.seek(struct.unpack_from("<I", header, 60)[0])
        signature = stream.read(6)
    require(len(signature) == 6 and signature[:4] == b"PE\0\0", f"invalid PE header {path.name}")
    return struct.unpack_from("<H", signature, 4)[0]


def verify(dll: Path) -> None:
    require(os.name == "nt" and ctypes.sizeof(ctypes.c_void_p) == 8, "64-bit Windows Python is required")
    dll = dll.resolve(strict=True)
    require(dll.is_file(), "DLL is not a regular file")
    machine = pe_machine(Path(sys.executable))
    require(pe_machine(dll) == machine, "Python and DLL PE architectures differ")
    compiler = shutil.which("rustc")
    require(compiler is not None, "rustc and its matching linker must already be installed")
    fixture = Path(__file__).resolve().parent / "fixtures" / "explorer_receiver.rs"
    require(fixture.is_file(), "missing explorer_receiver.rs fixture")
    with tempfile.TemporaryDirectory(prefix="taba-explorer-") as temporary:
        root = Path(temporary).resolve()
        require(len(root.drive) == 2 and root.drive[1] == ":", "temporary directory must be on a local drive")
        environment = os.environ.copy()
        for variable in ("TEMP", "TMP", "TMPDIR", "XDG_RUNTIME_DIR"):
            private = root / variable.lower()
            private.mkdir()
            environment[variable] = str(private)
        seed = root / "fixture"
        seed.mkdir()
        shutil.copyfile(dll, seed / "taba_explorer.dll")
        executable = seed / "taba.exe"
        require(run_worker(["compile", compiler, str(fixture), str(executable)],
                           environment, seed, 120) == {"compiled": True}, "unexpected compiler result")
        require(pe_machine(executable) == machine, "compiled receiver and Python PE architectures differ")
        for action in ACTIONS:
            directory = root / f"{action} space 中文 %literal%"
            directory.mkdir()
            shutil.copyfile(seed / "taba_explorer.dll", directory / "taba_explorer.dll")
            shutil.copyfile(executable, directory / "taba.exe")
            worker_environment = environment.copy()
            for variable in (
                "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA",
                "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
            ):
                private = directory / variable.lower()
                private.mkdir()
                worker_environment[variable] = str(private)
            worker_environment.pop("TABA_EXPLORER_PIPE_STRESS", None)
            worker_environment["TABA_EXPLORER_OBSERVE"] = "1"
            if action == "quick-add":
                worker_environment["TABA_EXPLORER_PIPE_STRESS"] = "1"
            result = run_worker(["invoke", str(directory), action], worker_environment, directory, 120)
            require(result.get("action") == action, "worker reported another action")
            print(f"OK {action} items={result['items']} bytes={result['bytes']} "
                  f"pipe_stress={result['pipe_stress']} conhost={result['consoles']} receivers=1", flush=True)
    print("PASS all six packaged Explorer COM invocations; isolated files and processes cleaned")


def main() -> None:
    arguments = sys.argv[1:]
    if arguments == ["--self-test"]:
        self_test()
    elif arguments[:1] == ["--worker"]:
        require(os.name == "nt", "COM workers require Windows")
        require(sys.stdin.buffer.read(1) == b"!", "worker start gate is missing")
        if len(arguments) == 5 and arguments[1] == "compile":
            result = subprocess.run(
                [arguments[2], "--edition", "2024", "-D", "warnings", arguments[3], "-o", arguments[4]],
                stdin=subprocess.DEVNULL, capture_output=True, check=False,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            require(result.returncode == 0, "fixture compilation failed\n"
                    + result.stderr.decode("utf-8", errors="replace")[:4000])
            print(json.dumps({"compiled": True}))
        elif len(arguments) == 4 and arguments[1] == "invoke":
            print(json.dumps(verify_invocation(Path(arguments[2]), arguments[3])))
        else:
            raise ValueError("invalid worker arguments")
    else:
        require(len(arguments) == 1, "usage: python -I scripts/verify_explorer.py <packaged-taba_explorer.dll>")
        verify(Path(arguments[0]))


def self_test() -> None:
    import unittest

    class RegressionTests(unittest.TestCase):
        def test_job_counts_exactly_one_receiver_after_setup(self):
            pid = struct.pack("<I", 17)
            self.assertEqual(receiver_pid(pid, 23), 17)
            for record in (b"", pid[:3], pid * 2, bytes(4), struct.pack("<I", 23)):
                with self.subTest(record=record), self.assertRaises(ValueError):
                    receiver_pid(record, 23)

        def test_console_host_is_distinct_from_a_duplicate_receiver(self):
            before = {23: "worker"}
            both = {**before, 17: "receiver"}
            verify_members(before, both, 23, 17, 2)
            setup = {**before, 31: "conhost"}
            active = {**both, 31: "conhost", 32: "conhost"}
            verify_members(setup, active, 23, 17, 4)
            for initial, final, total in (
                (before, both, 3), (before, active, 4), (setup, both, 2),
                (before, {**both, 33: "receiver"}, 3), (before, {**both, 33: "worker"}, 3),
                (before, {**both, 33: "other"}, 3), (before, {**before, 61: "receiver"}, 2),
                ({**before, 31: "receiver"}, active, 4),
            ):
                with self.subTest(final=final, total=total), self.assertRaises(ValueError):
                    verify_members(initial, final, 23, 17, total)

        def test_protocol_preserves_order_and_special_characters(self):
            paths = [r"C:\synthetic\- 中文 🦀 %PATH% & (x)^!.zip", r"C:\a b\two.zip"]
            frame = encode_frame(paths)
            self.assertEqual(frame[:12], MAGIC + struct.pack("<I", 2))
            self.assertEqual(decode_frame(frame), paths)

        def test_protocol_rejects_every_truncation_and_trailing_data(self):
            frame = encode_frame([r"C:\synthetic.zip"])
            for size in range(len(frame)):
                with self.subTest(size=size), self.assertRaises((ValueError, UnicodeError)):
                    decode_frame(frame[:size])
            with self.assertRaises(ValueError):
                decode_frame(frame + b"\0")

        def test_protocol_rejects_bad_magic_count_length_and_utf8(self):
            invalid = [
                b"BADMAGIC" + struct.pack("<I", 1),
                MAGIC + struct.pack("<I", 0),
                MAGIC + struct.pack("<I", 100_001),
                MAGIC + struct.pack("<II", 1, 0),
                MAGIC + struct.pack("<II", 1, MAX_PATH_BYTES + 1),
                MAGIC + struct.pack("<II", 1, 1) + b"\xff",
                MAGIC + b"\0" * MAX_BYTES,
            ]
            for frame in invalid:
                with self.subTest(length=len(frame)), self.assertRaises((ValueError, UnicodeError)):
                    decode_frame(frame)

        def test_receiver_records_are_checked_independently(self):
            paths = [r"C:\synthetic\one.zip", r"C:\synthetic\two.zip"]
            arguments = [r"C:\private\taba.exe", "--gui", "--action", "add", "--paths-stdin"]
            verify_capture(encode_strings(arguments), encode_frame(paths), arguments[0], "add", paths)
            failures = [
                (arguments + [paths[0]], paths),
                (arguments[:3] + ["open"] + arguments[4:], paths),
                (arguments, paths[::-1]),
                (arguments, paths[:1]),
            ]
            for received_arguments, received_paths in failures:
                with self.subTest(arguments=received_arguments, paths=received_paths):
                    with self.assertRaises(ValueError):
                        verify_capture(
                            encode_strings(received_arguments), encode_frame(received_paths),
                            arguments[0], "add", paths,
                        )

        def test_fixed_width_guid_abi(self):
            class_id = guid("B749B42A-5E11-44E9-A2C1-E75AA4490D01")
            self.assertEqual(ctypes.sizeof(Guid), 16)
            self.assertEqual(bytes(class_id), uuid.UUID("B749B42A-5E11-44E9-A2C1-E75AA4490D01").bytes_le)
            if ctypes.sizeof(ctypes.c_void_p) == 8:
                self.assertEqual(ctypes.sizeof(BasicLimits), 64)
                self.assertEqual(ctypes.sizeof(ExtendedLimits), 144)
                self.assertEqual(ctypes.sizeof(Accounting), 48)
                self.assertEqual(ctypes.sizeof(JobMembers), 72)

        def test_pe_architecture_reader_rejects_truncation(self):
            with tempfile.TemporaryDirectory(prefix="explorer-pe-test-") as directory:
                path = Path(directory) / "synthetic.dll"
                header = bytearray(134)
                header[:2] = b"MZ"
                struct.pack_into("<I", header, 60, 128)
                header[128:134] = b"PE\0\0" + struct.pack("<H", 0x8664)
                path.write_bytes(header)
                self.assertEqual(pe_machine(path), 0x8664)
                for size in (0, 2, 63, 64, 128, 133):
                    path.write_bytes(header[:size])
                    with self.subTest(size=size), self.assertRaises(ValueError):
                        pe_machine(path)

        def test_large_selection_exceeds_command_line_and_pipe_default(self):
            with tempfile.TemporaryDirectory(prefix="explorer-self-test-") as directory:
                paths = make_selection(Path(directory), "quick-add")
                self.assertGreater(sum(len(path.encode("utf-16-le")) // 2 + 1 for path in paths), 32_767)
                self.assertGreater(len(encode_frame(paths)), 65_536)
                self.assertTrue(all(Path(path).exists() for path in paths))

    result = unittest.TextTestRunner(verbosity=1).run(
        unittest.defaultTestLoader.loadTestsFromTestCase(RegressionTests)
    )
    if not result.wasSuccessful():
        raise SystemExit(1)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"FAIL {type(error).__name__} {error}", file=sys.stderr)
        raise SystemExit(1)
