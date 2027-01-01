"""Exercise independent clients of a disposable worker. Never arm a device action."""
from concurrent.futures import ThreadPoolExecutor
from importlib import util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

spec = util.spec_from_file_location("smart_worker", Path(__file__).with_name("verify_smart_worker.py"))
lab = util.module_from_spec(spec)
spec.loader.exec_module(lab)


def check(executable, root):
    runner = lab.Runner(executable, root, *lab.isolated_environment(root))
    call = runner.call

    def submit(name, target, policy):
        return call("extract", name + ".zip", "--dest", target, "--background",
                    "--on-conflict", policy)["job_id"]

    try:
        target = root / "out"
        target.mkdir()
        old = target / "file.txt"
        old.write_bytes(b"old")
        for name in ("first", "second", "other"):
            lab.write_zip(root / (name + ".zip"), {"file.txt": name.encode()})
        runtime = runner.paths["runtime"]
        runtime.chmod(0o755)
        args = ("extract", "first.zip", "--dest", "out", "--background",
                "--on-conflict", "ask", "--request-id", "concurrent-first")
        with ThreadPoolExecutor(2) as pool:
            first, duplicate = pool.map(lambda _: call(*args)["job_id"], range(2))
        assert first == duplicate
        pid = runner.worker()
        assert (runtime / "taba").stat().st_mode & 0o777 == 0o700
        assert runtime.stat().st_mode & 0o777 == 0o755
        runtime.chmod(0o700)
        other = lab.private_directory(root / "another-session")
        for directory in (None, "", str(other)):
            env = runner.env.copy()
            if directory is None:
                del env["XDG_RUNTIME_DIR"]
            else:
                env["XDG_RUNTIME_DIR"] = directory
            client = lab.Runner(executable, root, env, runner.paths)
            assert client.call(*args)["job_id"] == first
            assert client.show(first)["attempt"] == 1
        assert runner.worker() == pid and not any(other.iterdir())
        runner.wait(first, "conflict", codes=(4,))
        second = submit("second", "out", "overwrite")
        unrelated = submit("other", "separate", "fail")
        runner.wait(unrelated, "completed")
        assert (root / "separate/file.txt").read_bytes() == b"other"
        assert runner.show(second)["status"] == "queued" and old.read_bytes() == b"old"
        assert runner.show(first)["status"] == "conflict"
        # The next target is a descendant, not an exact string match. The
        # original conflict still owns the whole extraction subtree.
        nested = submit("other", "out/driver", "fail")
        assert runner.show(nested)["status"] == "queued"
        call("jobs", "cancel", nested)
        runner.wait(nested, "cancelled", codes=(130,))
        call("jobs", "clear", nested)
        assert not (target / "driver").exists()
        call("jobs", "cancel", first)
        runner.wait(first, "cancelled", codes=(130,))
        runner.wait(second, "completed")
        assert old.read_bytes() == b"second"
        print("overlap waits across jobs, independent destination delivered, cancellation releases it")

        # A different spelling must not occupy the last execution slot
        # waiting on a lock held by the first job. Exercise a real directory.
        (root / "alias").mkdir()
        held = root / "held/file.txt"
        held.parent.mkdir()
        held.write_bytes(b"original")
        owner = submit("first", "held", "ask")
        runner.wait(owner, "conflict", codes=(4,))
        alias = submit("second", "alias/../held", "overwrite")
        assert runner.show(alias)["status"] == "queued"
        separate = submit("other", "another", "fail")
        runner.wait(separate, "completed")
        assert (root / "another/file.txt").read_bytes() == b"other"
        assert runner.show(alias)["status"] == "queued" and held.read_bytes() == b"original"
        call("jobs", "cancel", owner)
        runner.wait(owner, "cancelled", codes=(130,))
        runner.wait(alias, "completed")
        assert held.read_bytes() == b"second" and old.read_bytes() == b"second"
        for token in (alias, owner, separate):
            call("jobs", "clear", token)
        print("equivalent destination queued without starving independent delivery")

        def retry(_):
            return call("jobs", "retry", first, "--child", "1")["job_id"]

        with ThreadPoolExecutor(2) as pool:
            a, b = pool.map(retry, range(2))
        assert a == b
        waiting = runner.wait(a, "conflict", codes=(4,))
        assert waiting["parent"] == first and waiting["attempt"] == 2
        with ThreadPoolExecutor(2) as pool:
            views = list(pool.map(runner.show, (a, a)))
        assert all(v["children"][0]["request_id"] == waiting["children"][0]["request_id"]
                   for v in views)
        assert call("jobs", "limit", "--parallel", "1")["parallelism"] == 1
        state = call("jobs", "status")
        assert state["parallelism"] == 1 and state["completion"] is None
        assert len(state["jobs"]) == 4
        runner.expect_rejected("jobs", "limit", "--parallel", "9", code=2)
        assert call("jobs", "status")["parallelism"] == 1
        runner.expect_rejected("jobs", "arm", a, "--after", "notify", code=3)
        assert call("jobs", "status")["completion"] is None
        call("jobs", "cancel", a)
        runner.wait(a, "cancelled", codes=(130,))
        assert retry(0) == a
        jobs = runner.paths["state"] / "taba/jobs-v1"
        runner.stop_worker_safely()
        # Reproduce the exact on-disk boundary between saving the child
        # and the parent. Only the original request's reverse index is absent.
        parent = jobs / (first + ".json")
        saved = json.loads(parent.read_bytes())
        assert saved["children"][0]["retried_as"] == a
        saved["children"][0]["retried_as"] = None
        parent.write_text(json.dumps(saved))
        assert retry(0) == a and json.loads(parent.read_bytes())["children"][0]["retried_as"] == a
        assert runner.show(a)["restored"] and len(call("jobs", "list")) == 4
        call("jobs", "clear", a)
        runner.expect_rejected("jobs", "retry", first, "--child", "1", code=3)
        assert old.read_bytes() == b"second"
        print("two observers, duplicate retry, cleared retry and parallelism limits OK")

        failed = submit("other", "out", "fail")
        runner.wait(failed, "failed", codes=(1,))
        listing = call("jobs", "list", "--sort", "oldest")
        dates = [r["created"] for r in listing]
        assert dates == sorted(dates) and len(dates) == 4
        dest = root / "failed.json"
        assert call("jobs", "export", failed, "--output", dest)["count"] == 1
        original = dest.read_bytes()
        export = json.loads(original)
        assert export["job_id"] == failed and len(export["failures"]) == 1
        assert export["failures"][0]["status"] == "failed"
        assert all(k not in export["failures"][0] for k in ("request_id", "password", "item", "collision"))
        runner.expect_rejected("jobs", "export", first, "--output", dest, code=3)
        assert dest.read_bytes() == original and old.read_bytes() == b"second"
        assert not list(root.glob(".taba-*"))
        print("ordered history, no-overwrite failure export and preserved originals OK")

        # Stop only the worker whose peer identity and executable we verified.
        runner.stop_worker_safely()
        damaged = jobs / ("1" * 32 + ".json")
        with damaged.open("xb") as stream:
            stream.write(b'{"version":')
        state = call("jobs", "status")
        assert state["invalid_records"] == 1 and damaged.read_bytes() == b'{"version":'
        assert state["completion"] is None and len(state["jobs"]) == 4
        assert all(j["restored"] for j in state["jobs"])
        assert old.read_bytes() == b"second" and dest.read_bytes() == original
        assert runner.show(failed)["status"] == "failed"
        print("corrupt state reported, job history reload and no automatic replay OK")
        runner.expect_rejected("jobs", "retry", first, "--child", "1", code=3)

        # Simulate a different boot ID in the stopped worker's private copy.
        # Never reboot the host or attempt to run any system power command.
        runner.stop_worker_safely()
        failed_path = jobs / (failed + ".json")
        data = json.loads(failed_path.read_bytes())
        assert data["boot_id"] and len(data["boot_id"]) == 64
        data["boot_id"] = "0" * 64
        data["children"][0]["status"] = "running"
        failed_path.write_text(json.dumps(data))
        rebooted = runner.show(failed)
        assert rebooted["status"] == "interrupted" and rebooted["recovery"] == "reboot"
        assert rebooted["children"][0]["retryable"]
        runner.stop_worker_safely()
        # Missing publication evidence for a started write is not permission
        # to repeat it. It must appear in the review/export path instead.
        (jobs / (failed + "-1.delivery")).unlink()
        recovered = runner.show(failed)
        assert recovered["status"] == "partial" and not recovered["children"][0]["retryable"]
        runner.expect_rejected("jobs", "retry", failed, "--child", "1", code=3)
        assert old.read_bytes() == b"second" and call("jobs", "status")["invalid_records"] == 2
        print("simulated reboot and missing delivery evidence preserved output without replay")

        # A different *foreground* process must not preempt a pending
        # decision, even though its own overwrite policy was explicit.
        owner = submit("first", "out", "ask")
        runner.wait(owner, "conflict", codes=(4,))
        runner.worker()
        with subprocess.Popen(
            [executable, "extract", "other.zip", "--dest", "out", "--on-conflict", "overwrite", "--json"],
            cwd=root, env=dict(runner.env, XDG_RUNTIME_DIR=str(other)), stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE
        ) as child:
            try:
                try:
                    child.wait(timeout=0.5)
                    raise AssertionError("foreground write bypassed an active conflict")
                except subprocess.TimeoutExpired:
                    assert old.read_bytes() == b"second"
                call("jobs", "cancel", owner)
                runner.wait(owner, "cancelled", codes=(130,))
                output, error = child.communicate(timeout=10)
                assert child.returncode == 0 and not error and json.loads(output)["status"] == "ok"
                assert old.read_bytes() == b"other"
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=5)
        print("foreground writer waited for the background conflict and then delivered")
        race = submit("first", "out", "ask")
        prompt = runner.wait(race, "conflict", codes=(4,))["children"][0]["request_id"]

        def respond(_):
            return subprocess.run(
                [executable, "jobs", "resolve", race, "--request", prompt,
                 "--action", "skip", "--json"], cwd=root, env=runner.env,
                stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
            ).returncode

        with ThreadPoolExecutor(2) as pool:
            assert list(pool.map(respond, range(2))).count(0) == 1
        runner.wait(race, "partial", codes=(4,))
        assert old.read_bytes() == b"other"
    finally:
        runner.stop_worker_safely()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions are required")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="task-") as folder:
        check(Path(sys.argv[1]).resolve(strict=True), Path(folder))
