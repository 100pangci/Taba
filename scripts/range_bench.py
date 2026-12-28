"""Time full, empty and mixed selection previews from real Taba ConPTY output."""

import argparse
import json
import re
import shutil
import statistics
import tempfile
import time
from pathlib import Path

from fixtures import BASE, digest
from pty_test import TabaPty
from route1 import DOWN, ESC, F6, RIGHT, SPACE, TAB


def measure(exe, trials):
    with tempfile.TemporaryDirectory(prefix="范围复测-", dir=BASE) as tmp:
        large = Path(tmp) / "大型.zip"
        shutil.copyfile(BASE / "gpui/大型.zip", large)
        c = TabaPty(exe, large, 110, 30)
        try:
            c.wait("文書 000001", 12)

            def press(keys, label):
                start = time.perf_counter()
                c.send(keys, 0)
                while time.perf_counter() - start < 12:
                    if re.search(label, c.text):
                        return round((time.perf_counter() - start) * 1000, 2)
                    time.sleep(0.002)
                raise AssertionError((label, c.text))

            times = {}

            def series(key, expected):
                samples = []
                for _ in range(trials):
                    samples.append(
                        press(F6, expected + r"[\s\S]*?输出\s.+[\s\S]*?目的地")
                    )
                    assert "目的地" in c.text and "输出 " in c.text
                    press(ESC, "文書 000006")
                times[key] = {"ms": samples, "median": statistics.median(samples)}

            series("folder", r"当前目录全部\s+100000 项")
            times["select_ms"] = press("\x01", r"已选 100000 项")
            series("all_checked", r"已选条目\s+100000 项")
            # Exclude one file, but keep the implicit directory and its descendants.
            press(DOWN + SPACE, r"已选 99999 项")
            series("subset", r"已选条目\s+99999 项")
            # Switch immediately to the current file. A late answer for the
            # checked set must not replace the new scope or write anything.
            press(F6 + TAB + TAB + RIGHT + RIGHT, r"仅当前项\s+1 项")
            time.sleep(0.3)
            assert re.search(r"仅当前项\s+1 项", c.text)
            assert re.search(r"输出\s+文書 000000.txt", c.text)
            press(ESC, "文書 000006")
            c.send(F6 + ESC, 0.25)
            assert "文書 000006" in c.text
            assert list(large.parent.iterdir()) == [large]
            return {
                "program_sha256": digest(exe),
                "source_sha256": digest(large),
                "host": "Windows ConPTY 110x30",
                "entries": 100000,
                "trials": trials,
                "timing": times,
                "switched_scope": "文書 000000.txt",
                "unexpected_files": 0,
            }
        finally:
            c.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--trials", type=int, default=5)
    parser.add_argument("--record", action="store_true")
    a = parser.parse_args()
    data = measure(a.exe.resolve(), a.trials)
    result = json.dumps(data, indent=2, ensure_ascii=False)
    print(result)
    if a.record:
        (BASE.parent / "evidence/accept/range-times.json").write_text(
            result + "\n", encoding="utf-8"
        )
