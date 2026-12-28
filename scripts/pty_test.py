"""Launch Taba directly as a ConPTY child, never a shell. UTF-8 snapshots come from its VT stream."""

import json
import os
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".work/py"))
import pyte
from wcwidth import wcswidth
from winpty import PtyProcess


class OutputCells(pyte.Screen):
    @property
    def display(self):
        # ConPTY may split a frame after replacing only the leading half of a
        # wide character. pyte assumes every empty continuation has a leader.
        # Keep the untouched VT stream and render orphan cells as one blank.
        def line(y):
            x = 0
            cells = self.buffer[y]
            while x < self.columns:
                text = cells[x].data or " "
                yield text
                x += max(1, wcswidth(text))

        return ["".join(line(y)) for y in range(self.lines)]


class TabaPty:
    def __init__(
        self,
        exe,
        path,
        cols=80,
        rows=24,
        *,
        restore_probe=False,
        bare=False,
        working_directory=None,
    ):
        self.stream = pyte.Stream()
        self.screen = OutputCells(cols, rows)
        self.stream.attach(self.screen)
        self.raw = []
        self.events = []
        self.cols = cols
        self.rows = rows
        self.start = time.monotonic()
        self.guard = threading.RLock()
        env = os.environ.copy()
        env.pop("NO_COLOR", None)
        env.update(
            TERM="xterm-256color",
            COLORTERM="truecolor",
            PATH=str(Path(env["WINDIR"]) / "System32"),
            TMP=str(ROOT / "qa"),
            TEMP=str(ROOT / "qa"),
        )
        args = [str(exe), *([str(path)] if bare else ["tui", str(path)])]
        if bare and path is None:
            args = [str(exe)]
        if restore_probe:
            args = [
                sys.executable,
                str(ROOT / "scripts/console_restore_child.py"),
                *args,
            ]
        self.child = PtyProcess.spawn(
            args,
            cwd=str(
                working_directory
                or (path if bare and path is not None and Path(path).is_dir() else ROOT)
            ),
            env=env,
            dimensions=(rows, cols),
            backend="0",
        )

        def pump():
            try:
                while True:
                    s = self.child.read(32768)
                    self.raw.append(s)
                    self.events.append(
                        [round(time.monotonic() - self.start, 4), "o", s]
                    )
                    with self.guard:
                        self.stream.feed(s)
            except (OSError, EOFError):
                pass

        self.reader = threading.Thread(target=pump, daemon=True)
        self.reader.start()

    def wait(self, needle, timeout=6):
        start = time.monotonic()
        while time.monotonic() - start < timeout:
            if needle in self.text:
                return
            time.sleep(0.02)
        raise AssertionError(f"Timeout waiting for {needle}\n{self.text}")

    @property
    def text(self):
        with self.guard:
            return "\n".join(t.rstrip() for t in self.screen.display)

    def resize(self, cols, rows):
        with self.guard:
            self.child.setwinsize(rows, cols)
            self.screen.resize(lines=rows, columns=cols)
            self.events.append(
                [round(time.monotonic() - self.start, 4), "r", f"{cols}x{rows}"]
            )
        time.sleep(0.26)

    def send(self, s, delay=0.10):
        self.child.write(s)
        time.sleep(delay)

    def click(self, x, y, right=False):
        btn = 2 if right else 0
        self.send(f"\x1b[<{btn};{x + 1};{y + 1}M\x1b[<{btn};{x + 1};{y + 1}m", 0.12)

    def record(self, name):
        with Path(name).open("w", encoding="utf8") as fp:
            fp.write(
                json.dumps(
                    {
                        "version": 2,
                        "width": self.cols,
                        "height": self.rows,
                        "title": "Taba · Windows ConPTY",
                        "env": {"TERM": "xterm-256color"},
                    }
                )
                + "\n"
            )
            for t, kind, s in self.events:
                fp.write(json.dumps([t, kind, s], ensure_ascii=False) + "\n")

    def at(self, needle, last=False):
        with self.guard:
            rows = self.screen.display
        for y in reversed(range(len(rows))) if last else range(len(rows)):
            if needle in rows[y]:
                return wcswidth(rows[y][: rows[y].index(needle)]) + 1, y
        raise AssertionError(f"missing {needle}\n{self.text}")

    def label(self, needle, right=False, double=False, last=False):
        x, y = self.at(needle, last)
        self.click(x, y, right)
        if double:
            self.click(x, y, right)

    def keys(self, *keys):
        for k in keys:
            self.send(k, 0.13)

    def close(self):
        for _ in range(6):
            if not self.child.isalive():
                break
            self.send("\x1b", 0.1)
        if self.child.isalive():
            self.send("q", 0.35)
        if self.child.isalive():
            self.child.terminate(force=True)
        self.reader.join(2)


if __name__ == "__main__":
    child = TabaPty(
        ROOT / "target/release/taba.exe", ROOT / "qa/first/tui-keys/打印机驱动.zip"
    )
    try:
        time.sleep(1)
        print(repr("".join(child.raw)[:210]))
        print(child.text)
        child.send("\r", 0.3)
        print(child.text)
        child.click(12, 7)
        print(child.text)
    finally:
        child.close()
