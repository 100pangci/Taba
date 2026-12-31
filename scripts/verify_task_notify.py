"""Exercise notify-send on a disposable Linux bus, with no desktop or power action."""
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
from urllib.parse import quote
import random
import runpy
import subprocess
import sys
import tempfile
import threading
import time
import zipfile

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib


progress = runpy.run_path(str(Path(__file__).with_name("verify_task_progress.py")))
lab = progress["lab"]
NOTIFICATIONS = "org.freedesktop.Notifications"


class Receiver(dbus.service.Object):
    def __init__(self, bus):
        super().__init__(bus, "/org/freedesktop/Notifications")
        self.messages = []

    @dbus.service.method(NOTIFICATIONS, in_signature="", out_signature="ssss")
    def GetServerInformation(self):
        return ("synthetic", "test", "1.0", "1.2")

    @dbus.service.method(NOTIFICATIONS, in_signature="", out_signature="as")
    def GetCapabilities(self):
        return ["body"]

    @dbus.service.method(NOTIFICATIONS, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(self, app, replace, icon, title, body, actions, hints, timeout):
        self.messages.append((time.monotonic(), str(app), str(title), str(body)))
        return len(self.messages)


@contextmanager
def service(env):
    address = env["DBUS_SESSION_BUS_ADDRESS"]
    with subprocess.Popen(
        ["dbus-daemon", "--session", "--address=" + address, "--nofork",
         "--nopidfile", "--print-address=1"],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, env=env,
    ) as daemon:
        try:
            assert daemon.stdout.readline().decode().startswith(address)
            bus = dbus.bus.BusConnection(address)
            assert NOTIFICATIONS not in bus.list_names()
            name = dbus.service.BusName(NOTIFICATIONS, bus=bus, do_not_queue=True)
            receiver = Receiver(bus)
            loop = GLib.MainLoop()
            thread = threading.Thread(target=loop.run, daemon=True)
            thread.start()
            try:
                yield receiver.messages
            finally:
                loop.quit()
                thread.join(timeout=3)
                receiver.remove_from_connection()
                del name
                bus.close()
        finally:
            daemon.terminate()


def verify(runner, source, digest, received):
    for test in ["withdraw", "send"]:
        output = runner.root / (test + ".zip")
        job = progress["create_job"](runner, output, source, "notification-" + test)
        action = runner.call("jobs", "arm", job, "--after", "notify", "--countdown", "30")
        assert action["action"] == "notify" and action["state"] == "armed"

        def countdown():
            current = runner.call("jobs", "status")["completion"]
            assert current["job_id"] == job and current["state"] in ("armed", "countdown")
            return current if current["state"] == "countdown" else None

        snapshot = lab.wait_until(countdown, 90, "notification countdown")
        started = time.monotonic()
        assert not received and 28 <= snapshot["remaining"] <= 30
        assert runner.show(job)["status"] == "completed"
        with zipfile.ZipFile(output) as archive:
            assert archive.namelist() == [source.name]
            with archive.open(source.name) as member:
                assert hashlib.file_digest(member, "sha256").digest() == digest
        if test == "withdraw":
            runner.call("jobs", "disarm", job)
            assert runner.call("jobs", "status")["completion"]["state"] == "cancelled"
            continue

        lab.wait_until(lambda: received, 42, "private notification")
        lab.wait_until(lambda: runner.call("jobs", "status")["completion"]["state"] == "done",
                       5, "notification completion")
        assert len(received) == 1
        stamp, app, title, body = received[0]
        assert stamp - started >= 28 and app == "Taba" and "Taba" in title
        assert body and "1" in body and source.name not in body + title
        assert str(runner.root) not in body + title
        print(json.dumps({"withdrawn": True, "notifications": 1, "private": True,
                          "seconds_after_observation": round(stamp - started, 3)}))


def check(executable, root):
    env, paths = lab.isolated_environment(root)
    env["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=" + quote(str(paths["runtime"] / "test-bus"))
    source = root / "synthetic-private-name.bin"
    block = random.Random(2243).randbytes(4096) + bytes(32768)
    digest = hashlib.sha256()
    with source.open("xb") as stream:
        for _ in range(2048):
            stream.write(block)
            digest.update(block)
    with service(env) as messages, subprocess.Popen(
        [executable, "__worker"], cwd=root, env=env, stdin=subprocess.DEVNULL,
    ) as worker:
        try:
            def ready():
                assert worker.poll() is None
                return any((paths["runtime"] / "taba").glob("v1-*.sock"))

            lab.wait_until(ready, 10, "private worker")
            runner = lab.Runner(executable, root, env, paths)
            verify(runner, source, digest.digest(), messages)
        finally:
            worker.terminate()
            try:
                worker.wait(timeout=4)
            except subprocess.TimeoutExpired:
                worker.kill()


if __name__ == "__main__":
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    with tempfile.TemporaryDirectory(prefix="notify-") as tmp:
        check(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
