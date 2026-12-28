"""Measure only the launched Taba images on the local Windows machine."""

import argparse
import json
import statistics
import tempfile
import time
from pathlib import Path

from console_probes import counters
from fixtures import DRIVER, digest, large_files, make_zip
from interactive import END, F3, F8, HOME, PGDN
from pty_test import ROOT, TabaPty
from route1 import ENTER, TAB

clock = time.perf_counter


def until(c, label, start, timeout=15):
    while clock() - start < timeout:
        if label in c.text:
            return round((clock() - start) * 1000, 2)
        time.sleep(0.002)
    raise AssertionError(f"timeout {label}\n{c.text}")


def do(c, sequence, needle):
    before = clock()
    c.child.write(sequence)
    return until(c, needle, before)


def once(exe, path, big):
    start = clock()
    c = TabaPty(exe, path, 120, 32)
    try:
        frame = until(c, " Taba  │", start)
        ready = until(c, "文書 000001" if big else "+ Drivers", start)
        time.sleep(0.4)
        usage = counters(c.child)
        result = {
            "frame_ms": frame,
            "indexed_ms": ready,
            "idle_bytes": usage["working_set"],
            "peak_bytes": usage["peak"],
        }
        if big:
            result["end_ms"] = do(c, END, "文書 099998")
            result["home_ms"] = do(c, HOME, "文書 000000")
            result["page_10_ms"] = do(c, PGDN * 10, "240/100000")
            c.send(HOME)
            result["sort_ms"] = do(c, TAB * 4 + ENTER, "文書 099998")
            result["search_ms"] = do(
                c, F3 + "目标说明" + ENTER, "资料/日本語/目标说明.txt"
            )
            result["peak_bytes"] = counters(c.child)["peak"]
            c.wait("递归查找")
        c.send("q")
        c.reader.join(4)
        assert c.child.exitstatus == 0
        return result
    finally:
        c.close()


def reroute(exe, path):
    destination = path.parent / "切换位置"
    destination.mkdir()
    (destination / "仍在新位置.txt").write_text("active", encoding="utf-8")
    start = clock()
    c = TabaPty(exe, path, 120, 32)
    try:
        until(c, " Taba  │", start)
        c.wait("正在读取")
        c.child.write("\x0c")
        c.wait("转到 取消")
        c.send(str(destination), 0.05)
        c.send(ENTER)
        c.wait("仍在新位置.txt")
        elapsed = round(1000 * (clock() - start), 2)
        time.sleep(1.3)
        assert "仍在新位置.txt" in c.text and "文書 000001" not in c.text
        c.send("q")
        c.reader.join(3)
        assert c.child.exitstatus == 0
        return elapsed
    finally:
        c.close()


def cancel_reader(exe, path, mouse):
    start = clock()
    c = TabaPty(exe, path, 120, 32)

    def activate(key, needle):
        if mouse:
            x, y = c.at(needle)
            c.child.write(f"\x1b[<0;{x + 1};{y + 1}M\x1b[<0;{x + 1};{y + 1}m")
        else:
            c.child.write(key)

    try:
        until(c, "正在读取", start)
        activate(F8, "正在读取")
        until(c, "取消任务", start)
        assert "读取任务详情" in c.text
        activate(TAB + ENTER, "取消任务")
        elapsed = until(c, "打印机驱动.zip", start)
        # Check after a complete indexing duration that no late result wins.
        time.sleep(0.65)
        assert path.name in c.text and "文書 000001" not in c.text
        activate(F8, "任务 F8")
        c.wait("打开 · 已取消")
        if mouse:
            c.wait("<关闭>")
            c.label("<关闭>")
            c.label("文件")
            c.wait("关闭菜单")
            c.label("退出")
        else:
            c.send(ENTER + "q")
        c.reader.join(4)
        assert c.child.exitstatus == 0
        return elapsed
    finally:
        c.close()


def run(exe, n):
    with tempfile.TemporaryDirectory(prefix="测量-", dir=ROOT / "qa") as td:
        d = Path(td)
        small = d / "打印机驱动.zip"
        big = d / "十万.zip"
        make_zip(small, DRIVER.items())
        make_zip(big, large_files(100000))
        results = {
            "exe_sha256": digest(exe),
            "backend_sha256": digest(exe.parent / "engine/7z.dll"),
            "driver_zip": digest(small),
            "large_zip": digest(big),
            "large_zip_bytes": big.stat().st_size,
            "host": "ConPTY 120x32, output sampled via pyte, cache not flushed",
        }
        for name, path in [("driver", small), ("large", big)]:
            values = [once(exe, path, name == "large") for _ in range(n)]
            results[name] = {
                "first": values[0],
                "following": values[1:],
                "warm_median": {
                    k: round(statistics.median(v[k] for v in values[1:]), 2)
                    for k in values[0]
                },
            }
        results["cancel_open_mouse_ms"] = cancel_reader(exe, big, True)
        results["cancel_open_keys_ms"] = cancel_reader(exe, big, False)
        results["redirect_during_index_ms"] = reroute(exe, big)
        return results


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--exe", type=Path, default=ROOT / "target/release/taba.exe")
    p.add_argument("--trials", type=int, default=4)
    p.add_argument("--record", action="store_true")
    args = p.parse_args()
    results = run(args.exe.resolve(), args.trials)
    text = json.dumps(results, ensure_ascii=False, indent=2)
    print(text)
    if args.record:
        (ROOT / "evidence/tui-benchmark.json").write_text(text, encoding="utf-8")
