"""在隔离 LOCALAPPDATA 下验证 Windows 后台 worker。"""

import json
import msvcrt
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
import zipfile


executable = Path(sys.argv[1]).resolve(strict=True)


def invoke(root, environment, *arguments, sentinel=None):
    startup = None
    if sentinel is not None:
        startup = subprocess.STARTUPINFO()
        startup.lpAttributeList = {"handle_list": [sentinel]}
    with subprocess.Popen(
        [str(executable), *arguments, "--json"],
        cwd=root,
        env=environment,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        startupinfo=startup,
    ) as process:
        try:
            stdout, stderr = process.communicate(timeout=30)
        except subprocess.TimeoutExpired as error:
            code = process.poll()
            if code is None:
                process.kill()
            raise RuntimeError(
                f"{arguments[0]} timed out, client exit={code}, "
                f"published={(root / 'sample.zip').is_file()}"
            ) from error
        return subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)


def call(root, environment, *arguments, sentinel=None):
    process = invoke(root, environment, *arguments, sentinel=sentinel)
    try:
        document = json.loads(process.stdout)
    except json.JSONDecodeError as error:
        raise RuntimeError(f"{arguments[0]} exit {process.returncode}, invalid JSON") from error
    if process.returncode:
        code = (document.get("error") or {}).get("code")
        raise RuntimeError(f"{arguments[0]} failed with exit {process.returncode} ({code})")
    return document.get("data")


def expect_failure(root, environment, *arguments):
    process = invoke(root, environment, *arguments)
    if process.returncode == 0:
        raise RuntimeError(f"{arguments[0]} unexpectedly succeeded")


def wait_for_job(root, environment, job_id, terminal, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        job = call(root, environment, "jobs", "show", job_id)
        if job["status"] in terminal:
            return job
        time.sleep(0.05)
    raise TimeoutError("job did not reach a terminal status")


def wait_for_worker_exit(lock_path, timeout=50):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with lock_path.open("r+b", buffering=0) as lock:
                lock.seek(0)
                try:
                    msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
                except OSError:
                    pass
                else:
                    msvcrt.locking(lock.fileno(), msvcrt.LK_UNLCK, 1)
                    return
        except FileNotFoundError:
            pass
        time.sleep(0.1)
    raise TimeoutError("worker did not release its state lock")


def foreground_competition(root, environment, payload):
    destination = root / "overlap"
    destination.mkdir()
    old = destination / "sample.txt"
    old.write_bytes(b"keep until explicitly released")
    original = (root / "sample.zip").read_bytes()
    args = ("extract", "sample.zip", "--dest", destination.name)
    identifier = call(root, environment, *args, "--background", "--on-conflict", "ask")["job_id"]
    foreground = None
    released = False
    try:
        job = wait_for_job(root, environment, identifier, {"conflict", "failed", "completed"})
        if job["status"] != "conflict":
            raise RuntimeError("worker never acquired the conflicting destination")
        ordinary = Path(job["children"][0]["dest"])
        resolved = destination.resolve(strict=True)
        assert ordinary.samefile(resolved) and resolved.is_absolute()
        print(json.dumps({
            "same_directory": True,
            "expanded_names_differ": ordinary != resolved,
            "contains_short_form": "~" in str(ordinary),
        }), flush=True)
        for spelling in (ordinary, resolved):
            extended = "\\\\?\\" + str(spelling).removeprefix("\\\\?\\")
            alias = call(root, environment, "extract", "sample.zip", "--dest", extended,
                         "--background", "--on-conflict", "overwrite")["job_id"]
            try:
                independent = root / ("test-" + alias)
                another = call(root, environment, "extract", "sample.zip", "--dest",
                               independent, "--background")["job_id"]
                wait_for_job(root, environment, another, {"completed"})
                if (independent / "sample.txt").read_bytes() != payload:
                    raise RuntimeError("unrelated archive delivery failed")
                rival = call(root, environment, "jobs", "show", alias)
                status = rival["status"]
                if status != "queued" or old.read_bytes() != b"keep until explicitly released":
                    raise RuntimeError(f"equivalent target escaped queue: {status}, "
                                       f"original preserved={old.read_bytes() == b'keep until explicitly released'}")
            except BaseException:
                invoke(root, environment, "jobs", "cancel", alias)
                raise
            call(root, environment, "jobs", "cancel", alias)
            wait_for_job(root, environment, alias, {"cancelled"})
        foreground = subprocess.Popen(
            [str(executable), *args, "--on-conflict", "overwrite", "--json"],
            cwd=root,
            env=environment,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            stdin=subprocess.DEVNULL,
        )
        call(root, environment, "extract", "sample.zip", "--dest", "independent")
        if (root / "independent/sample.txt").read_bytes() != payload:
            raise RuntimeError("independent destination was not delivered")
        try:
            foreground.wait(timeout=0.6)
        except subprocess.TimeoutExpired:
            pass
        else:
            raise RuntimeError("foreground process bypassed the worker reservation")
        if old.read_bytes() != b"keep until explicitly released":
            raise RuntimeError("foreground changed the held target")
        call(root, environment, "jobs", "cancel", identifier)
        released = True
        wait_for_job(root, environment, identifier, {"cancelled"})
        data, _ = foreground.communicate(timeout=30)
        if foreground.returncode or json.loads(data)["status"] != "ok":
            raise RuntimeError("foreground failed after cancellation released the target")
        if old.read_bytes() != payload or (root / "sample.zip").read_bytes() != original:
            raise RuntimeError("wrong foreground delivery or modified source")
    finally:
        if not released:
            invoke(root, environment, "jobs", "cancel", identifier)
        if foreground is not None and foreground.poll() is None:
            foreground.terminate()
            foreground.communicate(timeout=10)


def verify(root, local_app_data):
    environment = dict(
        os.environ,
        LOCALAPPDATA=str(local_app_data),
        TEMP=str(root),
        TMP=str(root),
    )
    sample_bytes = b"synthetic Windows worker fixture\n"
    (root / "sample.txt").write_bytes(sample_bytes)

    submit_arguments = (
        "create",
        "sample.zip",
        "sample.txt",
        "--format",
        "zip",
        "--background",
        "--request-id",
        "windows-worker-submit-v1",
    )
    # Both submitting processes inherit a file that prevents deletion while
    # open. Neither this handle nor the captured output pipes may reach the
    # long-lived worker, even when both clients race to start it.
    marker = root / "caller-only.bin"
    with marker.open("xb") as stream, ThreadPoolExecutor(max_workers=2) as pool:
        handle = msvcrt.get_osfhandle(stream.fileno())
        os.set_handle_inheritable(handle, True)
        submitted = list(
            pool.map(lambda _: call(root, environment, *submit_arguments, sentinel=handle), range(2))
        )
    marker.unlink()
    job_id = submitted[0]["job_id"]
    if any(item["job_id"] != job_id for item in submitted):
        raise RuntimeError("concurrent submissions created different jobs")

    job = wait_for_job(
        root,
        environment,
        job_id,
        {"completed", "failed", "partial", "cancelled"},
    )
    if job["status"] != "completed":
        raise RuntimeError("background create did not complete")
    with zipfile.ZipFile(root / "sample.zip") as archive:
        if archive.testzip() is not None or archive.read("sample.txt") != sample_bytes:
            raise RuntimeError("independent ZIP readback failed")

    dashboard = call(root, environment, "jobs", "status")
    if (
        not isinstance(dashboard, dict)
        or not isinstance(dashboard.get("jobs"), list)
        or not isinstance(dashboard.get("parallelism"), int)
        or not 1 <= dashboard["parallelism"] <= 8
        or not isinstance(dashboard.get("invalid_records"), int)
    ):
        raise RuntimeError("jobs status response exceeded or missed its contract")
    call(root, environment, "jobs", "limit", "--parallel", "1")
    if call(root, environment, "jobs", "status")["parallelism"] != 1:
        raise RuntimeError("minimum parallelism was not applied")
    call(root, environment, "jobs", "limit", "--parallel", "8")
    if call(root, environment, "jobs", "status")["parallelism"] != 8:
        raise RuntimeError("maximum parallelism was not applied")
    expect_failure(root, environment, "jobs", "limit", "--parallel", "0")
    expect_failure(root, environment, "jobs", "limit", "--parallel", "9")

    retry_source = root / "retry.zip"
    retry_source.write_bytes(b"synthetic invalid ZIP fixture")
    failed_id = call(root, environment, "test", str(retry_source), "--background")[
        "job_id"
    ]
    failed = wait_for_job(
        root,
        environment,
        failed_id,
        {"failed", "completed", "partial", "cancelled"},
    )
    if failed["status"] != "failed":
        raise RuntimeError("invalid synthetic ZIP did not fail as expected")
    with zipfile.ZipFile(retry_source, "w") as archive:
        archive.writestr("repaired.txt", b"synthetic retry fixture\n")

    retry_arguments = ("jobs", "retry", failed_id, "--confirm-changed")
    with ThreadPoolExecutor(max_workers=2) as pool:
        retried = list(
            pool.map(lambda _: call(root, environment, *retry_arguments), range(2))
        )
    retry_id = retried[0]["job_id"]
    if any(item["job_id"] != retry_id for item in retried):
        raise RuntimeError("concurrent retries created different jobs")
    retried_job = wait_for_job(
        root,
        environment,
        retry_id,
        {"completed", "failed", "partial", "cancelled"},
    )
    if retried_job["status"] != "completed":
        raise RuntimeError("retried background test did not complete")
    foreground_competition(root, environment, sample_bytes)

    jobs = call(root, environment, "jobs", "list")
    if not any(item["job_id"] == job_id for item in jobs):
        raise RuntimeError("jobs list omitted the submitted job")
    state_dir = local_app_data / "taba" / "jobs-v1"
    if not state_dir.is_dir() or not any(state_dir.glob("*.json")):
        raise RuntimeError("worker state was not isolated under LOCALAPPDATA")
    lock_path = state_dir / "lock"
    target_lock = local_app_data / "taba" / "locks" / "targets.lock"
    if not lock_path.is_file() or not target_lock.is_file() or target_lock.stat().st_size:
        raise RuntimeError("worker lock was not isolated under LOCALAPPDATA")

    with lock_path.open("r+b", buffering=0) as lock:
        try:
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError:
            pass
        else:
            msvcrt.locking(lock.fileno(), msvcrt.LK_UNLCK, 1)
            raise RuntimeError("live worker did not hold the expected state lock")
    return job_id, retry_id, job["status"], retried_job["status"]


with tempfile.TemporaryDirectory(prefix="taba-worker-windows-") as temporary:
    root = Path(temporary)
    local_app_data = root / "Local App Data"
    local_app_data.mkdir()
    try:
        job_id, retry_id, status, retry_status = verify(root, local_app_data)
    finally:
        lock_path = local_app_data / "taba" / "jobs-v1" / "lock"
        if lock_path.is_file():
            wait_for_worker_exit(lock_path)
    print(
        json.dumps(
            {
                "job_id": job_id,
                "retry_job_id": retry_id,
                "status": status,
                "retry_status": retry_status,
                "isolated_state": True,
                "concurrent_submit": "deduplicated",
                "inherited_handles": "caller output closed and private marker removed",
                "concurrent_retry": "deduplicated",
                "foreground_overlap": "released after worker cancellation",
                "extended_destination": "queued, cancelled without delivery",
                "zip_readback": "passed",
                "jobs_status_limits": "passed",
                "worker_exit": "lock released",
            },
            ensure_ascii=False,
        )
    )
