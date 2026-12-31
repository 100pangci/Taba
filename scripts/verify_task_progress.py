"""Verify isolated worker progress, pause, scheduling, and cancellation."""
import hashlib
from importlib import util
import json
import math
import os
from pathlib import Path, PurePosixPath
import random
import re
import sys
import tempfile
import traceback
import zipfile


MAIN_BYTES = 192 * 1024 * 1024
# Keep real directory enumeration observable on an optimized binary on NVMe.
# Do not add delays to the worker or infer a missing phase from the next one.
EMPTY_FILES = 36_000
# Beyond the DEFLATE dictionary so we can observe real output and a
# measured transfer rate instead of accepting the initial zero snapshot.
BLOCK_BYTES = 65536
STATE_TIMEOUT = 180

spec = util.spec_from_file_location(
    "smart_worker", Path(__file__).with_name("verify_smart_worker.py")
)
lab = util.module_from_spec(spec)
spec.loader.exec_module(lab)
lab.COMMAND_TIMEOUT = 60
lab.JOB_TIMEOUT = STATE_TIMEOUT


def synthetic_sources(root):
    source = root / "source"
    source.mkdir()
    for index in range(EMPTY_FILES):
        (source / f"empty-{index:04}.bin").touch()

    # Keep the independent 10% compression bound meaningful. The first
    # 4 KiB of each block must be encoded, the rest compresses readily.
    block = random.Random(0x7ABA).randbytes(4096) + bytes(BLOCK_BYTES - 4096)
    digest = hashlib.sha256()
    with (source / "payload.bin").open("wb") as stream:
        for _ in range(MAIN_BYTES // len(block)):
            stream.write(block)
            digest.update(block)

    small = root / "small.bin"
    small.write_bytes(b"independent synthetic task\n" * 4096)
    return source, digest.digest(), small


def child_view(runner, job_id):
    shown = runner.show(job_id)
    assert shown["job_id"] == job_id
    assert len(shown["children"]) == 1
    return shown, shown["children"][0]


def dashboard_child(runner, job_id):
    dashboard = runner.call("jobs", "status")
    row = next(row for row in dashboard["jobs"] if row["job_id"] == job_id)
    assert len(row["children"]) == 1
    return dashboard, row, row["children"][0]


def validate_progress(child, expected_item_total=None, require_item=True):
    for name in (
        "stage_id",
        "phase_id",
        "item",
        "item_done",
        "item_total",
        "bytes",
        "input_bytes",
        "output_bytes",
        "ratio",
        "total",
        "rate",
        "remaining",
    ):
        assert name in child, f"progress field missing: {name}"
    assert isinstance(child["stage_id"], str) and child["stage_id"]
    assert isinstance(child["phase_id"], str) and child["phase_id"]
    assert isinstance(child["item"], str)
    if require_item:
        assert child["item"]
    for name in ("item_done", "item_total", "bytes", "input_bytes", "output_bytes",
                 "total", "rate", "remaining"):
        value = child[name]
        assert value is None or (isinstance(value, int) and not isinstance(value, bool) and value >= 0), (
            f"invalid nonnegative progress value: {name}"
        )
    ratio = child["ratio"]
    assert ratio is None or (
        isinstance(ratio, (int, float)) and math.isfinite(ratio) and ratio >= 0
    )
    if child["total"] is None:
        assert child["remaining"] is None, "unknown total produced a remaining estimate"
    if expected_item_total is not None:
        assert child["item_total"] == expected_item_total
        assert child["item_done"] <= expected_item_total
    return child


def progress_tuple(child):
    return tuple(
        child[name]
        for name in ("bytes", "item_done", "input_bytes", "output_bytes", "ratio")
    )


def progress_report(child):
    return {
        "stage_id": child["stage_id"],
        "phase_id": child["phase_id"],
        "item": PurePosixPath(child["item"]).name,
        "item_done": child["item_done"],
        "item_total": child["item_total"],
        "bytes": child["bytes"],
        "input_bytes": child["input_bytes"],
        "output_bytes": child["output_bytes"],
        "ratio": child["ratio"],
        "total": child["total"],
        "rate": child["rate"],
        "remaining": child["remaining"],
    }


def create_job(runner, output, source, request_id):
    accepted = runner.call(
        "create",
        output,
        source,
        "--format",
        "zip",
        "--level",
        "max",
        "--threads",
        "1",
        "--background",
        "--request-id",
        request_id,
    )
    return accepted["job_id"]


def wait_for_prepare(runner, job_id):
    def observe():
        shown, child = child_view(runner, job_id)
        if child.get("stage_id") == "stage.prepare":
            return shown, child
        dashboard, row, child = dashboard_child(runner, job_id)
        if child.get("stage_id") == "stage.prepare":
            return row, child
        assert shown["status"] not in {
            "completed",
            "cancelled",
            "failed",
            "partial",
            "interrupted",
        }
        return None

    shown, child = lab.wait_until(observe, STATE_TIMEOUT, "unknown-total prepare stage")
    validate_progress(child, require_item=False)
    assert child["total"] is None
    assert child["remaining"] is None
    return shown, child


def wait_for_payload_progress(runner, job_id, *, estimates=False):
    def observe():
        shown, child = child_view(runner, job_id)
        if child.get("stage_id") == "stage.compress":
            validate_progress(child)
            if (
                child["item_total"] == MAIN_BYTES
                and child["input_bytes"]
                and child["item_done"]
                and (not estimates or (child["output_bytes"] and child["rate"]
                                      and child["remaining"] is not None))
            ):
                validate_progress(child, MAIN_BYTES)
                assert PurePosixPath(child["item"]).name == "payload.bin"
                return shown, child
        assert shown["status"] not in {
            "completed",
            "cancelled",
            "failed",
            "partial",
            "interrupted",
        }, "compression ended before progress could be observed"
        return None

    return lab.wait_until(observe, STATE_TIMEOUT, "payload compression progress")


def wait_for_paused(runner, job_id):
    def observe():
        shown, child = child_view(runner, job_id)
        if shown["status"] == "paused" and child.get("phase_id") == "phase.paused":
            return shown, validate_progress(child, MAIN_BYTES)
        assert shown["status"] in {"running", "pausing", "paused"}
        return None

    return lab.wait_until(observe, STATE_TIMEOUT, "stable paused compression")


def wait_for_resume(runner, job_id):
    def observe():
        shown, child = child_view(runner, job_id)
        if shown["status"] == "completed":
            return shown, child
        assert shown["status"] in {"running", "pausing"}
        if child.get("stage_id") == "stage.compress":
            validate_progress(child, MAIN_BYTES)
            if child["phase_id"] in {"phase.running", "phase.commit"}:
                return shown, child
        return None

    return lab.wait_until(observe, STATE_TIMEOUT, "resumed compression snapshot")


def assert_paused_views_unchanged(runner, job_id, baseline):
    shown, child = child_view(runner, job_id)
    dashboard, row, status_child = dashboard_child(runner, job_id)
    assert shown["status"] == row["status"] == "paused"
    assert dashboard["parallelism"] in (1, 2)
    assert child["phase_id"] == status_child["phase_id"] == "phase.paused"
    validate_progress(child, MAIN_BYTES)
    validate_progress(status_child, MAIN_BYTES)
    assert progress_tuple(child) == baseline
    assert progress_tuple(status_child) == baseline


def verify_archive(path, expected_digest, expected_size):
    assert path.is_file()
    assert path.stat().st_size < expected_size // 10
    with zipfile.ZipFile(path) as archive:
        assert archive.testzip() is None
        payload_names = [
            name for name in archive.namelist()
            if PurePosixPath(name).name == "payload.bin"
        ]
        empty_names = [
            name for name in archive.namelist()
            if PurePosixPath(name).name.startswith("empty-")
        ]
        assert len(payload_names) == 1
        assert len(empty_names) == EMPTY_FILES
        info = archive.getinfo(payload_names[0])
        assert info.file_size == expected_size
        digest = hashlib.sha256()
        with archive.open(info) as stream:
            while chunk := stream.read(1024 * 1024):
                digest.update(chunk)
        assert digest.digest() == expected_digest


def check(executable, root):
    source, expected_digest, small = synthetic_sources(root)
    primary_output = root / "primary.zip"
    small_output = root / "independent.zip"
    same_output = primary_output
    nested_output = primary_output / "nested.zip"
    cancelled_output = root / "cancelled.zip"

    env, paths = lab.isolated_environment(root)
    runner = lab.Runner(executable, root, env, paths)
    try:
        assert runner.call("jobs", "limit", "--parallel", "1")["parallelism"] == 1
        # Establish the worker identity before the submission. An extra pipe
        # connection here can otherwise span the whole preparation stage.
        worker_pid = runner.worker()
        primary = create_job(runner, primary_output, source, "progress-primary")

        prepare_view, prepare_child = wait_for_prepare(runner, primary)
        assert runner.worker() == worker_pid
        assert prepare_view["job_id"] == primary
        assert prepare_child["total"] is None

        running_view, running_child = wait_for_payload_progress(runner, primary, estimates=True)
        assert running_view["status"] == "running"
        assert running_child["stage_id"] == "stage.compress"
        assert running_child["phase_id"] == "phase.running"
        validate_progress(running_child, MAIN_BYTES)
        assert running_child["total"] >= MAIN_BYTES
        assert math.isclose(running_child["ratio"],
                            100 * running_child["output_bytes"] / running_child["input_bytes"])
        runner.call("jobs", "pause", primary)
        paused_view, paused_child = wait_for_paused(runner, primary)
        assert paused_view["status"] == "paused"
        baseline = progress_tuple(paused_child)
        assert_paused_views_unchanged(runner, primary, baseline)

        independent = create_job(runner, small_output, small, "progress-independent")
        queued_view, queued_child = child_view(runner, independent)
        limit_state, _, limit_child = dashboard_child(runner, independent)
        assert queued_view["status"] == "queued"
        assert queued_child["status"] == "queued"
        assert limit_state["parallelism"] == 1
        assert limit_child["status"] == "queued"

        assert runner.call("jobs", "limit", "--parallel", "2")["parallelism"] == 2
        independent_done = runner.wait(independent, "completed")
        assert independent_done["children"][0]["status"] == "completed"
        assert small_output.is_file()
        assert_paused_views_unchanged(runner, primary, baseline)

        same_job = create_job(runner, same_output, small, "progress-same-target")
        nested_job = create_job(runner, nested_output, small, "progress-nested-target")
        assert child_view(runner, same_job)[0]["status"] == "queued"
        assert child_view(runner, nested_job)[0]["status"] == "queued"
        _, same_status, _ = dashboard_child(runner, same_job)
        _, nested_status, _ = dashboard_child(runner, nested_job)
        assert same_status["status"] == nested_status["status"] == "queued"
        for blocked_job, blocked_output in (
            (same_job, same_output),
            (nested_job, nested_output),
        ):
            runner.call("jobs", "cancel", blocked_job)
            runner.wait(blocked_job, "cancelled", codes=(130,))
            assert not blocked_output.exists()

        cancelled = create_job(runner, cancelled_output, source, "progress-cancelled")
        _, cancelling_child = wait_for_payload_progress(runner, cancelled)
        validate_progress(cancelling_child, MAIN_BYTES)
        runner.call("jobs", "cancel", cancelled)
        cancelled_view = runner.wait(cancelled, "cancelled", codes=(130,))
        assert cancelled_view["children"][0]["status"] == "cancelled"
        assert not cancelled_output.exists()
        assert_paused_views_unchanged(runner, primary, baseline)

        runner.call("jobs", "resume", primary)
        resumed = wait_for_resume(runner, primary)
        resumed_view, resumed_child = resumed
        assert resumed_view["status"] in {"running", "completed"}
        if resumed_child.get("stage_id") == "stage.compress":
            validate_progress(resumed_child, MAIN_BYTES)
            assert resumed_child["phase_id"] in {"phase.running", "phase.commit"}
            assert progress_tuple(resumed_child)[0] >= baseline[0]
        completed = runner.wait(primary, "completed")
        assert completed["children"][0]["bytes"] >= baseline[0]
        verify_archive(primary_output, expected_digest, MAIN_BYTES)

        final_dashboard = runner.call("jobs", "status")
        assert final_dashboard["parallelism"] == 2
        resumed_report = (
            progress_report(resumed_child)
            if resumed_child.get("stage_id") == "stage.compress"
            else {
                "phase_id": "phase.done",
                "bytes": completed["children"][0]["bytes"],
            }
        )
        return {
            "result": "passed",
            "sample_input_bytes": MAIN_BYTES,
            "verified_empty_files": EMPTY_FILES,
            "progress_observed": {
                "measured": progress_report(running_child),
                "paused": progress_report(paused_child),
                "resumed": resumed_report,
            },
            "unknown_total_observed": {
                "stage_id": prepare_child["stage_id"],
                "total": prepare_child["total"],
                "remaining": prepare_child["remaining"],
            },
            "pause_stable_across_observers": True,
            "parallelism_one_queued_independent": True,
            "parallelism_two_independent_completed": True,
            "same_and_nested_targets_queued": True,
            "cancelled_output_not_published": True,
            "resumed_archive_python_verified": True,
        }
    finally:
        runner.stop_worker_safely()


def main():
    if not __debug__:
        raise SystemExit("Python assertions are required")
    if not sys.platform.startswith("linux"):
        raise SystemExit("Linux is required")
    if len(sys.argv) != 2:
        raise SystemExit("usage: verify_task_progress.py <built-taba>")
    executable = Path(sys.argv[1]).resolve(strict=True)
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise SystemExit("argument must be an executable")

    os.umask(0o077)
    root = None
    try:
        with tempfile.TemporaryDirectory(prefix="task-progress-") as temporary:
            root = Path(temporary).resolve()
            root.chmod(0o700)
            summary = check(executable, root)
    except Exception as error:
        frame = traceback.extract_tb(error.__traceback__)[-1]
        detail = str(error)
        if root is not None:
            detail = detail.replace(str(root), "<private-temp>")
        detail = re.sub(r"\b[0-9a-f]{32}\b", "<job-id>", detail)
        print(
            json.dumps(
                {
                    "result": "failed",
                    "error_type": type(error).__name__,
                    "failure": f"{frame.name}:{frame.lineno}",
                    "detail": detail[:200],
                },
                ensure_ascii=False,
            )
        )
        return 1
    print(json.dumps(summary, ensure_ascii=False, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
