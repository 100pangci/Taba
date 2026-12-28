"""Generate a local report from verified measurements."""

import argparse
import json
import re
import zipfile

from evidence import ACCEPT, BUILD, EVIDENCE, NAME, ROOT, acceptance, load, require


def mib(n):
    return f"{n / 1048576:.2f}"


def table():
    pkg = load(ACCEPT / "package.json")
    verified = load(EVIDENCE / "verified.json")
    terminal = load(EVIDENCE / "tui-benchmark.json")
    routes = load(EVIDENCE / "conpty/routes.json")
    build = (BUILD / "03-tests.log").read_text(encoding="utf8")
    passed = sum(map(int, re.findall(r"test result: ok\. (\d+) passed", build)))
    ignored = sum(map(int, re.findall(r"(\d+) ignored;", build)))
    zip_file = ROOT / "dist" / f"{NAME}.zip"
    with zipfile.ZipFile(zip_file) as z:
        total = sum(i.file_size for i in z.infolist())
        backend = sum(
            i.file_size for i in z.infolist() if i.filename.startswith("engine/")
        )
    items = [
        dict(path=zip_file.name, bytes=pkg["bytes"], sha256=pkg["sha256"]),
        *pkg["files"],
    ]
    text = [
        "## 本轮构建和测量",
        "",
        f"本轮验收 `{pkg['run']}` 完成于 `{pkg['finished']}`（UTC）。[证据清单](../evidence/verified.json) 已核对 {len(verified['zip_files'])} 个包内文件。解包后合计 {mib(total)} MiB，其中引擎目录含许可及对应源码 {mib(backend)} MiB。最后两行是依赖隔离用的额外构建，不在交付 ZIP 内。",
        "",
        "| 文件 | 字节 | MiB | SHA-256 |",
        "| --- | ---: | ---: | --- |",
    ]
    for i in items:
        text.append(
            f"| `{i['path']}` | {i['bytes']:,} | {mib(i['bytes'])} | `{i['sha256']}` |"
        )
    tests = verified["cli_cases"]
    text += [
        "",
        f"九项 Cargo 检查通过。[工作区测试](../evidence/build/03-tests.log) {passed} 项通过，0 失败，{ignored} 项需专用环境。终端异常恢复单独在 ConPTY 执行，D3D11 绘制{'另跑通过' if verified['render'] else '未测试'}。独立构建和精简 CLI 测试通过。[依赖树和实际编译记录](../evidence/build/isolation.txt) 未发现 GPUI、渲染链进入控制台，精简版也未编译 Ratatui、Crossterm 或 Classic。",
        "",
        f"完整、独立终端、精简 CLI 的 PowerShell 检查各通过 {tests['full']}、{tests['terminal']}、{tests['cli-only']} 项。[跨入口](../evidence/cross.json) 共 {verified['archive_readbacks']} 次解包树比对。[80 × 24 终端](../evidence/conpty/routes.json) 的事件统计如下，自由文本不计入键盘命令数。",
        "",
        "| 路线 | 键盘命令组 | 鼠标事件组 |",
        "| --- | ---: | ---: |",
    ]
    labels = {"mouse": "鼠标", "keys": "全键盘", "basic": "基础键补跑"}
    for item in routes:
        text.append(
            f"| {labels[item['route']]} | {item['keyboard_commands']} | {item['mouse_events']} |"
        )
    trace = load(ACCEPT / "gpui-input.json")
    text += [
        "",
        "[桌面组件路线](../evidence/accept/gpui-input.json) 在 GPUI TestPlatform 上记录测试程序发出的输入。每组计一次点击或一条按键命令，另计在已聚焦编辑框中录入的自由文本。选择器回调由测试提供路径。混合输入、设备缩放和关闭窗口等专项用例另测，未计入下表。",
        "",
        "| 桌面路线 | 用例数 | 键盘命令 | 鼠标操作 | 文本录入次数 | 选择器回调 |",
        "| --- | ---: | ---: | ---: | ---: | ---: |",
    ]
    for route, group in trace["cases"].items():
        fields = [
            sum(case[k] for case in group.values())
            for k in ["keyboard", "mouse", "text_edits", "picker_callbacks"]
        ]
        text.append(
            "| " + " | ".join(map(str, [labels[route], len(group), *fields])) + " |"
        )
    text += ["", "| 驱动选择输出 | SHA-256 |", "| --- | --- |"]
    for name, sha in verified["driver_pair"].items():
        text.append(f"| {name} | `{sha}` |")
    text += [
        "",
        "### 时间与内存",
        "",
        "测量对象为解包后的 Windows x64 Release 程序，含本地加载引擎和索引。未重启或主动清理系统缓存，首次样本可能已经预热。**真正的冷启动未测试。** 热启动取紧随其后的三个新进程中位数。工作集仅含被测进程，未将显存或测试框架计入。单位为毫秒及 MiB。",
        "",
        "| 对象与样本 | 首帧或标题出现 ms | 文件列表可用 ms | 空闲工作集 MiB | 峰值工作集 MiB |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    if verified["desktop_benchmark"]:
        desk = load(EVIDENCE / "desktop-benchmark.json")
        for k, label in (
            ("first", "驱动包首次"),
            ("warm_median", "驱动包热启动"),
            ("large", "十万条单次"),
        ):
            row = desk[k]
            text.append(
                f"| 桌面 {label} | 未单测 | {row['ms_from_spawn']:.2f} | {mib(row['working_set'])} | {mib(row['peak'])} |"
            )
    for case, title in (("driver", "驱动包"), ("large", "十万条")):
        for k, label in (("first", "首次"), ("warm_median", "热启动")):
            row = terminal[case][k]
            text.append(
                f"| 终端 {title}{label} | {row['frame_ms']:.2f} | {row['indexed_ms']:.2f} | {mib(row['idle_bytes'])} | {mib(row['peak_bytes'])} |"
            )
    t = terminal["large"]["warm_median"]
    ranges = load(ACCEPT / "range-times.json")
    values = ranges["timing"]
    text += [""]
    if verified["desktop_benchmark"]:
        row = desk["warm_median"]
        text += [
            f"[桌面](../evidence/desktop-benchmark.json) 从创建进程前计时至 GPUI 在索引就绪后触发下一帧回调并报告行数。就绪后 1.8 s 读取工作集。窗口不主动抢焦点，耗时是可交互的代理测量，不含人工按键验证。从 main 起算热启动中位 {row['ms_from_main']:.2f} ms。",
            "",
        ]
    text += [
        f"[解压范围预览](../evidence/accept/range-times.json) 在 110 × 30 ConPTY 测十万条目 ZIP，记录按 F6 到范围、目的地及首批输出路径可见的时间。各 {ranges['trials']} 次中位数，未勾选 {values['folder']['median']:.2f} ms，显式全选 {values['all_checked']['median']:.2f} ms，保留目录且排除一个文件 {values['subset']['median']:.2f} ms。切为仅当前项后等待 300 ms，旧范围未覆盖当前内容，取消未落盘。",
        "",
        f"[终端](../evidence/tui-benchmark.json) 每种样本四次，Windows ConPTY 120 × 32，计时包括建立会话、接收与解析 VT 流。标题出现后等待目标行，就绪 0.4 s 后取工作集。十万条热启动中位数下，End {t['end_ms']:.2f} ms，Home {t['home_ms']:.2f} ms，连续十次 PgDn {t['page_10_ms']:.2f} ms，排序 {t['sort_ms']:.2f} ms，递归定位到匹配结果 {t['search_ms']:.2f} ms。加载时换目录后未被迟到的结果带回。时延含测试端读屏开销，未测帧率或最坏停顿。",
        "",
    ]
    after = [
        json.loads(line)
        for line in (ACCEPT / "list-large.log").read_text(encoding="utf8").splitlines()
        if line.startswith("{")
    ]
    baseline = EVIDENCE / "cli-before-streaming.jsonl"
    before = {}
    if baseline.is_file():
        for line in baseline.read_text(encoding="utf8").splitlines():
            old = json.loads(line)
            require(old["entries"] == 100000, "CLI 历史基线条目数不匹配")
            before[old["format"]] = old
        require(set(before) == {"text", "json"}, "CLI 历史基线不完整")
    require(sorted(row["format"] for row in after) == ["json", "text"], "CLI 探针不完整")
    for row in after:
        require(
            row["entries"] == 100000
            and row["binary"] == verified["zip_files"]["taba.exe"],
            "CLI 探针与验收记录不匹配",
        )
        comparison = ""
        if before:
            old = before[row["format"]]
            comparison = (
                f"[流式输出前](cli-before-streaming.jsonl) {old['milliseconds']} ms，"
                f"峰值 {mib(old['peak_bytes'])} MiB。"
            )
        text.append(
            f"- CLI 十万条 {row['format']} 单次列举，{comparison}"
            f"[本轮](accept/list-large.log) {row['milliseconds']} ms，峰值 {mib(row['peak_bytes'])} MiB。"
        )
    text += [
        "",
        "参考值为冷启动 300 ms、空闲工作集 50 MiB、便携包 20 MiB。冷启动缺少有效测量，桌面空闲工作集仍有优化空间。",
    ]
    return "\n".join(text)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    opts = parser.parse_args()
    acceptance(False)
    path = ROOT / "evidence/measurements.md"
    after = table() + "\n"
    if opts.check:
        require(path.read_text(encoding="utf8") == after, "报告中的量化数据已过期")
    else:
        path.write_text(after, encoding="utf8", newline="\n")
