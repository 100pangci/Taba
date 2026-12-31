"""Time a new Taba process through its own GPUI frame callback.
This probe never sends input, reads the desktop, or attaches to a running application.
"""

import argparse
import json
import os
import statistics
import subprocess
import tempfile
import threading
import time
from pathlib import Path

from console_probes import counters
from fixtures import DRIVER, digest, large_files, make_zip
from pty_test import ROOT


def sample(exe, archive):
    env = os.environ.copy()
    env.update(
        TABA_STARTUP_PROBE="1",
        PATH=str(Path(env["WINDIR"]) / "System32"),
        TMP=str(archive.parent),
        TEMP=str(archive.parent),
    )
    before = time.perf_counter()
    p = subprocess.Popen(
        [exe, "--gui", "--", archive],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=archive.parent,
        env=env,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    seen = []

    def consume():
        for raw in p.stdout:
            if raw.startswith(b'{"ready":'):
                observed = round((time.perf_counter() - before) * 1000, 2)
                probe = json.loads(raw)
                probe["ms_from_spawn"] = observed
                time.sleep(1.8)
                probe.update(counters(p))
                seen.append(probe)

    reader = threading.Thread(target=consume, daemon=True)
    reader.start()
    try:
        p.wait(timeout=18)
        reader.join(3)
        assert len(seen) == 1 and seen[0]["ready"] and not p.returncode, (
            seen,
            p.returncode,
            p.stderr.read(400),
        )
        return seen[0]
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()
        reader.join(1)


def measure(exe, trials, large):
    with tempfile.TemporaryDirectory(dir=ROOT / "qa", prefix="桌面 启动-") as temp:
        d = Path(temp)
        archive = d / "打印机驱动.zip"
        make_zip(archive, DRIVER.items())
        warm = []
        first = sample(exe, archive)
        assert first["rows"] == 1
        for _ in range(trials - 1):
            warm.append(sample(exe, archive))
        results = {
            "exe_sha256": digest(exe),
            "engine_sha256": digest(exe.parent / "engine/7z.dll"),
            "method": "Real process, GPUI next frame after index, no activation. Idle at +1.8s. No cache flush.",
            "first": first,
            "following": warm,
            "warm_median": {
                k: round(statistics.median(v[k] for v in warm), 2)
                for k in ("ms_from_spawn", "ms_from_main", "working_set", "peak")
            }
            if warm
            else {},
        }
        if large:
            big = d / "十万.zip"
            make_zip(big, large_files(100000))
            results["large"] = sample(exe, big)
            assert results["large"]["rows"] == 100000
        return results


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--exe", type=Path, default=ROOT / "target/release/taba.exe"
    )
    ap.add_argument("--trials", type=int, default=4)
    ap.add_argument("--large", action="store_true")
    ap.add_argument("--record", action="store_true")
    args = ap.parse_args()
    text = json.dumps(
        measure(args.exe.resolve(), args.trials, args.large),
        ensure_ascii=False,
        indent=2,
    )
    print(text)
    if args.record:
        (ROOT / "evidence/desktop-benchmark.json").write_text(text, encoding="utf-8")
