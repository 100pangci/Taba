"""Offline chapter player for the checked ConPTY output-only recordings."""

import argparse
import base64
import hashlib
import json
import re
from pathlib import Path

from pty_test import OutputCells, pyte, wcswidth

from evidence import EVIDENCE, ROOT, digest, load, require

TRACKS = {
    "tui-mouse": "鼠标 · 场景 1–4",
    "tui-keys": "键盘 · 场景 1–4",
    "tui-basic": "基础按键 · 菜单提取",
    "extra-mouse": "鼠标 · RAR、7z 修改与 ZIP 加密",
    "extra-keys": "键盘 · RAR、7z 修改与 ZIP 加密",
    "task-mouse": "鼠标 · 测试与解压的任务控制",
    "task-keys": "键盘 · 测试与解压的任务控制",
    "partial-mouse": "鼠标 · 中断后核对落盘项",
    "partial-keys": "键盘 · 中断后核对落盘项",
    "mixed": "混合输入 · 同名冲突",
    "resize": "缩放、列宽与宽字符",
    "open-picker": "终端目录选择器",
    "preview": "文本预览与控制字符",
    "cancel-exit": "取消任务并退出",
}
OUT = EVIDENCE / "terminal-replay.html"


VIEWS = {
    "folder": "勾选 CAT、INF",
    "menu": "操作菜单",
    "extract": "提取范围",
    "main": "磁盘列表",
    "add": "添加到新压缩包",
    "advanced": "ZIP 加密",
    "seven": "7z 字典、分卷与密码",
    "progress": "暂停与任务控制",
    "conflict": "同名冲突",
    "overwrite": "确认覆盖",
    "delete": "包内删除",
    "search": "查找",
    "preview": "纯文本预览",
    "info": "压缩包信息",
    "retry": "重名后改名",
    "error": "损坏提示",
    "tasks": "任务列表",
    "task-record": "任务记录",
    "history": "地址历史",
    "settings": "设置",
    "layout": "显示与排序",
    "help": "操作与快捷键",
}


def desktop_frames(verified):
    if not verified.get("render"):
        return []
    manifest = EVIDENCE / "build/manifest.json"
    require(
        digest(manifest) == verified["evidence"]["build/manifest.json"],
        "桌面渲染清单与本次验收不符",
    )
    hashes = load(manifest)["evidence"]
    pictures = []
    for name, title in VIEWS.items():
        item = {"id": name, "title": title}
        for width in ("800", "1000"):
            key = f"gpui-d3d11/{name}-{width}.png"
            image = (EVIDENCE / key).read_bytes()
            require(
                hashes[key] == hashlib.sha256(image).hexdigest(),
                f"桌面画面与构建记录不符 {key}",
            )
            item[width] = base64.b64encode(image).decode("ascii")
        pictures.append(item)
    return pictures


def chapters(text):
    if "Taba" in text and "已选" in text and "关闭菜单" not in text and "×" not in text:
        yield "文件列表"
    if ("打开或预览" in text or "进入或预览" in text) and "关闭菜单" in text:
        if r"\Drivers\x64" in text and text.count("[x]") >= 2:
            yield "选区操作菜单"
        else:
            yield "操作菜单"
    if (
        r"\Drivers\x64" in text
        and "已选 2 项" in text
        and all("[x]   打印机." + a in text for a in ("cat", "inf"))
        and "×" not in text
    ):
        yield "选中 CAT 和 INF"
    if "起点 /Drivers/x64" in text and "2 项" in text:
        yield "核对提取范围"
    advanced = any(
        line.strip().startswith("字典、分卷与密码") and "×" in line
        for line in text.splitlines()
    )
    if advanced and "LZMA2" in text and "7z  ·  LZMA2" in text:
        yield "7z 参数"
    if advanced and "ZIP  ·  Deflate" in text:
        yield "ZIP 密码设置"
    if "已暂停" in text and "任务进度" in text:
        yield "暂停后进度"
    for snippet, title in [
        ("关闭菜单", "打开菜单"),
        ("右键 0/0", "操作入口与右键计数"),
        ("右键 1/1", "收到右键按下和松开"),
        ("右键 4/4", "缩放后的鼠标统计"),
        ("地址历史 ·", "选择访问记录"),
        ("选择目的地", "选择目的地"),
        ("添加到新压缩包", "新建压缩包"),
        ("压缩包信息", "压缩包信息"),
        ("目标说明.txt", "递归搜索"),
        ("纯文本 ·", "纯文本预览"),
        ("从压缩包移除", "核对删除清单"),
        ("再次确认删除", "删除确认"),
        ("原目录已不存在", "删除后恢复目录"),
        ("任务进度", "任务进度"),
        ("请补齐", "缺卷提示"),
        ("请重试密码", "错密重试"),
        ("跳过  打印机.cat", "跳过后取消"),
        ("已存在或已变化", "拒绝覆盖变化的目标"),
        ("文件冲突", "同名冲突"),
        ("确认覆盖", "确认覆盖"),
        ("退出前核对", "核对已写入项"),
        ("任务记录", "任务记录"),
        ("恢复窗口", "尺寸过小"),
        ("取消并等待", "退出确认"),
    ]:
        if snippet in text:
            yield title


def cell_data(cell):
    text = cell.data or " "
    fg = cell.fg if cell.fg != "default" else "e5e5e5"
    bg = cell.bg if cell.bg != "default" else "0c0c0c"
    if cell.reverse:
        fg, bg = bg, fg
    for rgb in (fg, bg):
        require(re.fullmatch("[0-9a-f]{6}", rgb), "不支持的录屏颜色")
    return (text, max(1, wcswidth(text)), fg, bg, int(cell.bold))


class Library:
    def __init__(self):
        self.cells = {}
        self.rows = {}
        self.cached = {}

    def row(self, screen, y):
        cells = screen.buffer[y]
        result = []
        x = 0
        while x < screen.columns:
            cell = cells[x]
            if cell not in self.cached:
                data = cell_data(cell)
                self.cached[cell] = (
                    self.cells.setdefault(data, len(self.cells)),
                    data[1],
                )
            idx, w = self.cached[cell]
            result.append(idx)
            x += w
        return self.rows.setdefault(tuple(result), len(self.rows))

    def convert(self, name, path, expected):
        lines = path.read_text(encoding="utf8").split("\n")
        header = json.loads(lines[0])
        events = [json.loads(line) for line in lines[1:] if line]
        require(
            header["version"] == 2
            and events
            and (not expected or expected == len(events)),
            "录屏头或事件数不匹配",
        )
        screen = OutputCells(header["width"], header["height"])
        stream = pyte.Stream(screen)
        frames = []
        marks = {}
        last = 0
        for i, (t, kind, value) in enumerate(events):
            require(
                t >= last - 0.03 and kind in ("o", "r"),
                "只支持按时间排序的输出与调整尺寸事件",
            )
            last = max(t, last)
            if kind == "r":
                w, h = map(int, value.split("x"))
                require(0 < w <= 400 and 0 < h <= 200, "录屏尺寸不受支持")
                screen.resize(lines=h, columns=w)
            else:
                stream.feed(value)
            # Combine contiguous chunks of one VT redraw. Preserve the original
            # timeline, even in a long burst of progress messages.
            ms = round(last * 1000)
            if (
                i + 1 < len(events)
                and events[i + 1][0] - t < 0.025
                and (not frames or ms - frames[-1][0] < 200)
            ):
                continue
            rows = [self.row(screen, j) for j in range(screen.lines)]
            cur = screen.cursor
            frame = [
                ms,
                screen.columns,
                screen.lines,
                -1 if cur.hidden else cur.x,
                cur.y,
                rows,
            ]
            if frames and frames[-1][1:] == frame[1:]:
                continue
            text = "\n".join(screen.display)
            if not frames and "Taba" not in text:
                continue
            for label in chapters(text):
                marks.setdefault(label, len(frames))
            frames.append(frame)
        require(frames, "无可显示帧")
        return dict(
            name=name,
            title=TRACKS[name],
            frames=frames,
            duration=max(frames[-1][0], round(last * 1000)),
            marks=list(marks.items()),
            events=len(events),
        )


def generate(draft):
    v = load(EVIDENCE / "verified.json") if not draft else {}
    lib = Library()
    tracks = []
    for name in TRACKS:
        path = EVIDENCE / "conpty" / (name + ".cast")
        if draft and not path.exists():
            continue
        sha = digest(path)
        if not draft:
            require(v["evidence"]["conpty/" + path.name] == sha, f"录屏校验失败 {name}")
        track = lib.convert(name, path, v.get("casts", {}).get(name))
        tracks.append(track)
        print(
            name,
            len(track["frames"]),
            "/",
            track["events"],
            " · ".join(m[0] for m in track["marks"]),
        )
    data = dict(
        run=v.get("run", "草稿"),
        zip=v.get("zip", ""),
        cells=list(lib.cells),
        rows=list(lib.rows),
        tracks=tracks,
        desktop=desktop_frames(v),
    )
    payload = (
        json.dumps(data, ensure_ascii=False, separators=(",", ":"))
        .replace("<", r"\u003c")
        .replace(">", r"\u003e")
        .replace("&", r"\u0026")
    )
    js = Path(__file__).with_suffix(".js").read_text(encoding="utf8").strip()
    csp = base64.b64encode(hashlib.sha256(js.encode("utf8")).digest()).decode("ascii")
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf8")
    return (
        template.replace("@SCRIPTHASH@", csp)
        .replace("@SCRIPT@", js)
        .replace("@PAYLOAD@", payload)
        .encode("utf8")
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--draft", action="store_true")
    group.add_argument("--check", action="store_true")
    args = parser.parse_args()
    dest = ROOT / ".work/draft-replay.html" if args.draft else OUT
    raw = generate(args.draft)
    if args.check:
        require(dest.read_bytes() == raw, "录屏回放已过期")
    else:
        dest.write_bytes(raw)
    print(dest.name, len(raw), "bytes")
