"""Measure large CLI listings and verify every emitted name against Python's ZIP reader."""

import argparse
import json
import os
import subprocess
import tempfile
import time
import zipfile
from pathlib import Path

from console_probes import counters
from fixtures import BASE, digest


def verify(exe: Path):
    src = BASE / "gpui" / "大型.zip"
    with zipfile.ZipFile(src) as z:
        expected = z.namelist()
    assert len(expected) == 100000
    with tempfile.TemporaryDirectory(dir=BASE, prefix="list-") as d:
        env = dict(
            os.environ, TEMP=d, TMP=d, PATH=str(Path(os.environ["WINDIR"]) / "System32")
        )
        for structured in [False, True]:
            file = Path(d) / "list"
            args = [exe, "list", src]
            if structured:
                args.append("--json")
            peak = 0
            before = time.perf_counter()
            with (
                file.open("wb") as f,
                subprocess.Popen(
                    args,
                    cwd=d,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    stdout=f,
                    stderr=subprocess.PIPE,
                ) as p,
            ):
                try:
                    while p.poll() is None:
                        if time.perf_counter() - before > 40:
                            p.kill()
                            raise TimeoutError("listing stalled")
                        try:
                            peak = max(peak, counters(p)["peak"])
                        except OSError:
                            if p.poll() is None:
                                raise
                        time.sleep(0.006)
                    assert p.returncode == 0 and not p.stderr.read()
                finally:
                    if p.poll() is None:
                        p.kill()
            ms = round(1000 * (time.perf_counter() - before), 1)
            if structured:
                payload = json.loads(file.read_bytes())
                assert (
                    payload["status"] == "ok"
                    and payload["schema_version"] == 1
                    and payload["command"] == "list"
                )
                names = [row["path"] for row in payload["data"]["entries"]]
            else:
                names = [
                    line.split(maxsplit=2)[2]
                    for line in file.read_text(encoding="utf-8").splitlines()[1:]
                ]
            assert names == expected
            print(
                json.dumps(
                    dict(
                        binary=digest(exe),
                        format="json" if structured else "text",
                        entries=len(names),
                        milliseconds=ms,
                        peak_bytes=peak,
                        stdout_bytes=file.stat().st_size,
                    ),
                    ensure_ascii=False,
                )
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    verify(parser.parse_args().exe.resolve())
