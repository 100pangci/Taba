"""隔离验证 Linux 后台 worker 的 smart 提取行为。"""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import select
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time
import zipfile


COMMAND_TIMEOUT = 12
JOB_TIMEOUT = 25
IDLE_TIMEOUT = 36
RACE_FILES = 1024
RACE_FILE_SIZE = 8192
FUTURE_TIME_NS = 1_893_456_000_000_000_000


def private_directory(path):
    path.mkdir(mode=0o700)
    path.chmod(0o700)
    assert stat.S_IMODE(path.stat().st_mode) == 0o700
    return path


def isolated_environment(root):
    paths = {
        "home": private_directory(root / "home"),
        "state": private_directory(root / "state"),
        "config": private_directory(root / "config"),
        "data": private_directory(root / "data"),
        "cache": private_directory(root / "cache"),
        "runtime": private_directory(root / "runtime"),
        "tmp": private_directory(root / "tmp"),
    }
    env = dict(os.environ)
    for key in tuple(env):
        if (
            key in {
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "WAYLAND_SOCKET",
                "TABA_RAR",
                "TABA_TEST_MANAGER",
                "TABA_UI_PROBE",
                "NOTIFY_SOCKET",
                "INVOCATION_ID",
                "JOURNAL_STREAM",
                "SYSTEMD_EXEC_PID",
                "LISTEN_PID",
                "LISTEN_FDS",
                "LISTEN_FDNAMES",
                "XDG_SESSION_ID",
            }
            or key.startswith("DBUS_")
            or key.startswith("SYSTEMD_")
        ):
            env.pop(key, None)
    env.update(
        HOME=str(paths["home"]),
        USERPROFILE=str(paths["home"]),
        LOCALAPPDATA=str(paths["data"]),
        APPDATA=str(paths["config"]),
        XDG_STATE_HOME=str(paths["state"]),
        XDG_CONFIG_HOME=str(paths["config"]),
        XDG_DATA_HOME=str(paths["data"]),
        XDG_CACHE_HOME=str(paths["cache"]),
        XDG_RUNTIME_DIR=str(paths["runtime"]),
        TMPDIR=str(paths["tmp"]),
        TEMP=str(paths["tmp"]),
        TMP=str(paths["tmp"]),
    )
    assert not any(
        key in env
        for key in (
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "DBUS_SESSION_BUS_ADDRESS",
            "SYSTEMD_EXEC_PID",
            "TABA_TEST_MANAGER",
        )
    )
    return env, paths


def write_zip(path, entries, modified=(2024, 1, 1, 0, 0, 0), stored=False):
    compression = zipfile.ZIP_STORED if stored else zipfile.ZIP_DEFLATED
    with zipfile.ZipFile(path, "w", compression=compression) as archive:
        for name, body in entries.items():
            info = zipfile.ZipInfo(name, date_time=modified)
            info.compress_type = compression
            archive.writestr(info, body)


def wait_until(predicate, timeout, label):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(0.02)
    raise RuntimeError(f"超时等待{label}")


class Runner:
    def __init__(self, executable, root, env, paths):
        self.executable = executable
        self.root = root
        self.env = env
        self.paths = paths
        self.worker_pidfds = {}
        self.forbidden_markers = set()

    def call(self, *args, codes=(0,), forbidden=(), input_data=None):
        input_args = (
            {"stdin": subprocess.DEVNULL}
            if input_data is None
            else {"input": input_data}
        )
        process = subprocess.run(
            [str(self.executable), *map(str, args), "--json"],
            cwd=self.root,
            env=self.env,
            **input_args,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=COMMAND_TIMEOUT,
        )
        if process.stderr:
            raise AssertionError(f"{args[0]} 将诊断写入 stderr")
        assert process.returncode in codes, (
            f"{args[0]} 返回码异常：{process.returncode}"
        )
        try:
            payload = json.loads(process.stdout)
        except (UnicodeDecodeError, json.JSONDecodeError):
            raise AssertionError(f"{args[0]} 未返回有效 JSON") from None
        assert payload.get("schema_version") == 1
        assert payload.get("command") == args[0]
        for marker in self.forbidden_markers | set(forbidden):
            assert marker not in process.stdout
            assert marker not in process.stderr
        assert payload.get("data") is not None, f"{args[0]} 未返回数据"
        return payload["data"]

    def expect_rejected(self, *args, code, input_data=None, error_code=None, forbidden=()):
        input_args = (
            {"stdin": subprocess.DEVNULL}
            if input_data is None
            else {"input": input_data}
        )
        process = subprocess.run(
            [str(self.executable), *map(str, args), "--json"],
            cwd=self.root,
            env=self.env,
            **input_args,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=COMMAND_TIMEOUT,
        )
        assert not process.stderr, f"{args[0]} 将诊断写入 stderr"
        assert process.returncode == code, (
            f"{args[0]} 拒绝返回码异常：{process.returncode}，预期 {code}"
        )
        try:
            payload = json.loads(process.stdout)
        except (UnicodeDecodeError, json.JSONDecodeError):
            raise AssertionError(f"{args[0]} 拒绝时未返回有效 JSON") from None
        assert payload.get("schema_version") == 1
        assert payload.get("command") == args[0]
        assert payload.get("status") == "error"
        assert payload.get("data") is None
        error = payload.get("error")
        assert isinstance(error, dict) and error.get("message"), (
            f"{args[0]} 拒绝时缺少结构化错误"
        )
        if error_code is not None:
            assert error.get("code") == error_code
        for marker in self.forbidden_markers | set(forbidden):
            assert marker not in process.stdout
            assert marker not in process.stderr
        return error

    def worker(self):
        socket_paths = sorted((self.paths["runtime"] / "taba").glob("v1-*.sock"))
        assert len(socket_paths) == 1, "隔离 worker socket 数量异常"
        pid = self.open_worker_socket(socket_paths[0])
        assert not self.worker_pidfds or pid in self.worker_pidfds, "worker PID 意外变化"
        return pid

    def open_worker_socket(self, endpoint):
        assert endpoint.parent.parent.resolve() == self.paths["runtime"].resolve()
        metadata = endpoint.lstat()
        assert stat.S_ISSOCK(metadata.st_mode)
        assert stat.S_IMODE(metadata.st_mode) == 0o600
        assert metadata.st_uid == os.getuid()
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
            connection.settimeout(0.5)
            connection.connect(str(endpoint))
            pid, uid, _ = struct.unpack(
                "3i",
                connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12),
            )
        assert uid == os.getuid()
        pidfd = os.pidfd_open(pid)
        try:
            assert not self.pidfd_exited(pidfd)
            arguments = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
            assert arguments[:2] == [os.fsencode(self.executable), b"__worker"]
            try:
                raw_environment = Path(f"/proc/{pid}/environ").read_bytes()
            except PermissionError:
                raw_environment = None
            if raw_environment is not None:
                worker_environment = dict(
                    item.split(b"=", 1)
                    for item in raw_environment.split(b"\0")
                    if b"=" in item
                )
                assert (
                    worker_environment.get(b"XDG_RUNTIME_DIR")
                    == os.fsencode(self.paths["runtime"])
                )
                assert not any(
                    key in worker_environment
                    for key in (
                        b"DISPLAY",
                        b"WAYLAND_DISPLAY",
                        b"WAYLAND_SOCKET",
                        b"DBUS_SESSION_BUS_ADDRESS",
                        b"SYSTEMD_EXEC_PID",
                    )
                )
            previous = self.worker_pidfds.get(pid)
            if previous is None:
                self.worker_pidfds[pid] = pidfd
            else:
                os.close(pidfd)
            return pid
        except BaseException:
            os.close(pidfd)
            raise

    @staticmethod
    def pidfd_exited(pidfd):
        poller = select.poll()
        poller.register(pidfd, select.POLLIN)
        return bool(poller.poll(0))

    def show(self, job_id):
        return self.call("jobs", "show", job_id)

    def wait(self, job_id, status, codes=(0,)):
        result = self.call(
            "jobs",
            "wait",
            job_id,
            "--timeout",
            str(JOB_TIMEOUT),
            codes=codes,
        )
        assert result.get("job_id") == job_id
        assert result.get("status") == status, "jobs wait 终态不符"
        shown = self.show(job_id)
        assert shown.get("job_id") == job_id
        assert shown.get("status") == status, "jobs show 与 jobs wait 不一致"
        assert result.get("children") == shown.get("children")
        return shown

    def stop_worker_safely(self):
        endpoint_dir = self.paths["runtime"] / "taba"
        for endpoint in endpoint_dir.glob("v1-*.sock"):
            try:
                self.open_worker_socket(endpoint)
            except (OSError, AssertionError):
                pass
        for pid, pidfd in tuple(self.worker_pidfds.items()):
            if not self.pidfd_exited(pidfd):
                signal.pidfd_send_signal(pidfd, signal.SIGCONT)
                signal.pidfd_send_signal(pidfd, signal.SIGTERM)
                deadline = time.monotonic() + 3
                while time.monotonic() < deadline and not self.pidfd_exited(pidfd):
                    time.sleep(0.05)
                if not self.pidfd_exited(pidfd):
                    signal.pidfd_send_signal(pidfd, signal.SIGKILL)
            os.close(pidfd)
        self.worker_pidfds.clear()

    def wait_for_idle_exit(self, pid):
        endpoint_dir = self.paths["runtime"] / "taba"
        pidfd = self.worker_pidfds[pid]
        deadline = time.monotonic() + IDLE_TIMEOUT
        while time.monotonic() < deadline:
            sockets = tuple(endpoint_dir.glob("v1-*.sock"))
            if not sockets and self.pidfd_exited(pidfd):
                return
            time.sleep(0.2)
        raise RuntimeError("worker 未在空闲期限内移除 socket 并退出")


@contextmanager
def isolated_ui_workspace(executable, prefix, runtime="."):
    """Stop the exact test worker even if the UI failed at a pending question."""
    with tempfile.TemporaryDirectory(prefix=prefix) as name:
        root = Path(name)
        runner = Runner(executable, root, {}, {"runtime": root / runtime})
        try:
            yield name
        finally:
            runner.stop_worker_safely()


def completed_single(runner, root):
    archive = root / "single.zip"
    payload = b"synthetic smart worker payload"
    note = b"second small member"
    write_zip(archive, {"wrapped/data.bin": payload, "wrapped/note.txt": note})
    parent = root / "single-parent"
    parent.mkdir()
    target = parent / "chosen-by-caller"
    request_id = "smart-single-reentry"
    accepted = runner.call(
        "extract",
        archive,
        "--dest",
        parent,
        "--smart",
        "--target",
        target,
        "--background",
        "--request-id",
        request_id,
    )
    job_id = accepted["job_id"]
    pid = runner.worker()
    shown = runner.wait(job_id, "completed")
    child = shown["children"][0]
    assert child["status"] == "completed"
    assert Path(child["dest"]) == target
    assert child["bytes"] > 0, "单包 worker 未报告 I/O 进度"
    assert (target / "data.bin").read_bytes() == payload
    assert (target / "note.txt").read_bytes() == note
    assert sum(path.stat().st_size for path in target.rglob("*") if path.is_file()) == (
        len(payload) + len(note)
    )
    repeated = runner.call(
        "extract",
        archive,
        "--dest",
        parent,
        "--smart",
        "--target",
        target,
        "--background",
        "--request-id",
        request_id,
    )
    assert repeated["job_id"] == job_id
    assert repeated["request_id"] == request_id
    assert len(repeated["children"]) == 1
    different_target = parent / "different-target"
    runner.expect_rejected(
        "extract",
        archive,
        "--dest",
        parent,
        "--smart",
        "--target",
        different_target,
        "--background",
        "--request-id",
        request_id,
        code=3,
        error_code="conflict",
    )
    assert not different_target.exists(), "相同 request-id 拒绝后创建了新目标"
    runner.expect_rejected(
        "extract",
        archive,
        "--dest",
        parent,
        "--smart",
        "--target",
        target,
        "--background",
        "--request-id",
        "smart-single-new-request",
        code=3,
        error_code="conflict",
    )
    assert {path.name for path in target.iterdir()} == {"data.bin", "note.txt"}
    assert (target / "data.bin").read_bytes() == payload
    assert (target / "note.txt").read_bytes() == note
    return pid


def completed_same_name_batch(runner, root):
    first_dir = root / "package-a"
    second_dir = root / "package-b"
    first_dir.mkdir()
    second_dir.mkdir()
    first_archive = first_dir / "same.zip"
    second_archive = second_dir / "same.zip"
    first_body = b"first package bytes"
    second_body = b"second package has distinct bytes"
    write_zip(first_archive, {"shared/value.bin": first_body})
    write_zip(second_archive, {"shared/value.bin": second_body})
    destination = root / "same-name-output"
    accepted = runner.call(
        "batch",
        "extract",
        first_archive,
        second_archive,
        "--dest",
        destination,
        "--layout",
        "smart",
        "--background",
        "--request-id",
        "smart-same-name-batch",
    )
    job_id = accepted["job_id"]
    shown = runner.wait(job_id, "completed")
    children = shown["children"]
    assert len(children) == 2
    assert all(child["status"] == "completed" for child in children)
    assert all(child["bytes"] > 0 for child in children)
    assert {Path(child["dest"]).name for child in children} == {
        "shared",
        "shared (2)",
    }
    outputs = {
        (Path(child["dest"]) / "value.bin").read_bytes()
        for child in children
    }
    assert outputs == {first_body, second_body}
    repeated = runner.call(
        "batch",
        "extract",
        first_archive,
        second_archive,
        "--dest",
        destination,
        "--layout",
        "smart",
        "--background",
        "--request-id",
        "smart-same-name-batch",
    )
    assert repeated["job_id"] == job_id
    assert len(repeated["children"]) == 2
    output_entries = tuple(destination.iterdir())
    assert len(output_entries) == 2
    assert all(path.is_dir() for path in output_entries)
    assert {path.name for path in output_entries} == {"shared", "shared (2)"}
    assert {
        (path / "value.bin").read_bytes()
        for path in output_entries
    } == {first_body, second_body}


def newer_all_conflict(runner, root):
    archive = root / "newer.zip"
    existing = root / "newer-output" / "pkg" / "item.bin"
    existing.parent.mkdir(parents=True)
    old_body = b"newer existing target"
    incoming = b"older archive member"
    existing.write_bytes(old_body)
    os.utime(existing, ns=(FUTURE_TIME_NS, FUTURE_TIME_NS))
    write_zip(
        archive,
        {"pkg/item.bin": incoming},
        modified=(2000, 1, 1, 0, 0, 0),
    )
    accepted = runner.call(
        "extract",
        archive,
        "--dest",
        existing.parents[1],
        "--background",
        "--on-conflict",
        "ask",
        "--request-id",
        "smart-newer-all",
    )
    job_id = accepted["job_id"]
    runner.worker()

    def conflict_request():
        shown = runner.show(job_id)
        child = shown["children"][0]
        if child["status"] == "conflict" and child.get("request_id"):
            return child["request_id"]
        assert child["status"] in {"queued", "running"}
        return None

    request_id = wait_until(conflict_request, 10, "后台时间冲突")
    runner.call(
        "jobs",
        "resolve",
        job_id,
        "--request",
        request_id,
        "--action",
        "newer-all",
    )
    shown = runner.wait(job_id, "partial", codes=(4,))
    child = shown["children"][0]
    assert child["status"] == "partial"
    assert child["result"].get("skipped") == 1
    assert existing.read_bytes() == old_body
    assert existing.stat().st_mtime_ns == FUTURE_TIME_NS


def encrypted_header_is_private(runner, root):
    marker = f"private-header-name-{secrets.token_hex(12)}".encode()
    password = secrets.token_hex(18).encode()
    runner.forbidden_markers.update({marker, password})
    source = root / f"{marker.decode()}.txt"
    source.write_bytes(b"synthetic encrypted-header payload")
    archive = root / "header-encrypted.7z"
    runner.call(
        "create",
        archive,
        source,
        "--encrypt-names",
        "--password-stdin",
        input_data=password + b"\n",
    )
    source.unlink()
    ciphertext = archive.read_bytes()
    assert marker not in ciphertext

    def job_ids():
        return {
            row["job_id"]
            for row in runner.call("jobs", "list")
        }

    before_rejections = job_ids()
    no_password_destination = root / "smart-encrypted-no-password"
    rejected_without_password = runner.expect_rejected(
        "extract",
        archive,
        "--dest",
        no_password_destination,
        "--smart",
        "--background",
        "--request-id",
        "smart-encrypted-no-password",
        code=1,
        error_code="password_required",
    )
    assert rejected_without_password["message"]
    assert not no_password_destination.exists()
    assert job_ids() == before_rejections

    password_destination = root / "smart-encrypted-with-password"
    rejected_with_password = runner.expect_rejected(
        "extract",
        archive,
        "--dest",
        password_destination,
        "--smart",
        "--background",
        "--request-id",
        "smart-encrypted-with-password",
        "--password-stdin",
        code=1,
        input_data=password + b"\n",
        error_code="unsupported",
    )
    assert rejected_with_password["message"]
    assert not password_destination.exists()
    assert job_ids() == before_rejections

    destination = root / "encrypted-output"
    accepted = runner.call(
        "extract",
        archive,
        "--dest",
        destination,
        "--background",
        "--request-id",
        "smart-encrypted-header",
        forbidden=(marker,),
    )
    job_id = accepted["job_id"]
    runner.worker()

    def password_request():
        shown = runner.show(job_id)
        child = shown["children"][0]
        if child["status"] == "password" and child.get("request_id"):
            return child["request_id"]
        assert child["status"] in {"queued", "running"}
        return None

    wait_until(password_request, 10, "后台口令等待")
    state_dir = runner.paths["state"] / "taba" / "jobs-v1"
    for path in state_dir.rglob("*"):
        if path.is_file():
            assert marker not in path.read_bytes()
            assert password not in path.read_bytes()
    for path in root.rglob("*"):
        if path.is_file():
            contents = path.read_bytes()
            assert marker not in contents
            assert password not in contents
    assert not destination.exists()
    runner.call("jobs", "cancel", job_id)
    shown = runner.wait(job_id, "cancelled", codes=(130,))
    assert shown["children"][0]["status"] == "cancelled"
    assert not destination.exists()


def slow_archive(path):
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as archive:
        for index in range(RACE_FILES):
            body = bytes([index % 251]) * RACE_FILE_SIZE
            archive.writestr(f"slow/{index:04}.bin", body)
    return RACE_FILES * RACE_FILE_SIZE


def paused_batch(runner, root, case, changed_source=False):
    case_root = root / case
    case_root.mkdir()
    slow = case_root / "00-slow.zip"
    subject = case_root / ("10-source.zip" if changed_source else "10-target.zip")
    total_bytes = slow_archive(slow)
    if changed_source:
        original_body = b"previewed source"
        write_zip(subject, {"source/value.bin": original_body})
        expected_target = case_root / "destination" / "source"
    else:
        target_body = b"previewed target"
        write_zip(subject, {"victim/value.bin": target_body})
        expected_target = case_root / "destination" / "victim"
    destination = case_root / "destination"
    batch_args = (
        "batch",
        "extract",
        slow,
        subject,
        "--dest",
        destination,
        "--layout",
        "smart",
    )
    preview = runner.call(*batch_args, "--dry-run")
    assert preview["dry_run"] and preview["failed"] == 0
    preview_by_source = {
        Path(child["source"]): Path(child["dest"])
        for child in preview["children"]
    }
    assert preview_by_source[subject] == expected_target
    accepted = runner.call(
        *batch_args,
        "--background",
        "--request-id",
        f"smart-race-{case}",
    )
    job_id = accepted["job_id"]
    runner.worker()
    runner.call("jobs", "pause", job_id)

    def paused():
        shown = runner.show(job_id)
        if shown["status"] == "paused":
            return shown
        assert shown["status"] in {"queued", "running", "pausing"}
        return None

    wait_until(paused, 10, f"{case} 后台任务暂停")
    if changed_source:
        replacement = case_root / "replacement.zip"
        write_zip(replacement, {"source/value.bin": b"swapped source body"})
        os.replace(replacement, subject)
    else:
        expected_target.mkdir(parents=True)
        sentinel = expected_target / "occupied.bin"
        sentinel.write_bytes(b"preempted after preview")
    runner.call("jobs", "resume", job_id)
    shown = runner.wait(job_id, "partial", codes=(4,))
    by_source = {Path(child["source"]): child for child in shown["children"]}
    first = by_source[slow]
    second = by_source[subject]
    assert first["status"] == "completed"
    assert first["bytes"] > 0
    assert second["status"] == "failed"
    expected_error = "Changed" if changed_source else "Conflict"
    assert second["error"] == expected_error
    first_target = Path(first["dest"])
    assert len(list(first_target.glob("*.bin"))) == RACE_FILES
    assert sum(path.stat().st_size for path in first_target.glob("*.bin")) == total_bytes
    if changed_source:
        assert not expected_target.exists()
    else:
        assert (expected_target / "occupied.bin").read_bytes() == b"preempted after preview"
        assert not (expected_target / "value.bin").exists()


def main():
    if not __debug__:
        raise SystemExit("Verification requires Python assertions")
    if not sys.platform.startswith("linux"):
        raise SystemExit("仅支持 Linux")
    if len(sys.argv) != 2:
        raise SystemExit("用法：verify_smart_worker.py <taba 可执行文件>")
    executable = Path(sys.argv[1]).resolve(strict=True)
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise SystemExit("参数必须是可执行文件")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="taba-smart-worker-") as temporary:
        root = Path(temporary).resolve()
        root.chmod(0o700)
        env, paths = isolated_environment(root)
        runner = Runner(executable, root, env, paths)
        try:
            pid = completed_single(runner, root)
            completed_same_name_batch(runner, root)
            newer_all_conflict(runner, root)
            encrypted_header_is_private(runner, root)
            paused_batch(runner, root, "target-preemption")
            paused_batch(runner, root, "source-swap", changed_source=True)
            shown = runner.call("jobs", "list")
            assert all(
                child["status"] not in {"queued", "running", "password", "conflict"}
                for job in shown
                for child in job["children"]
            )
            runner.wait_for_idle_exit(pid)
        finally:
            runner.stop_worker_safely()
    print(
        json.dumps(
            {
                "single_smart_target": "completed",
                "same_name_batch": "completed with distinct targets",
                "jobs_wait_show_bytes": "verified",
                "request_id_reentry": "same job",
                "newer_all": "newer destination preserved",
                "encrypted_header": "no persisted plaintext or output",
                "target_preemption": "rejected",
                "source_swap": "rejected",
                "worker_exit": "idle shutdown observed",
            },
            ensure_ascii=False,
        )
    )


if __name__ == "__main__":
    main()
