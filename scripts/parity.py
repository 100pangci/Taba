"""Render the Chinese audit table in registration order. No binary is inspected here."""

import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
dest = ROOT / "docs/parity.md"
# Menu, labels, shortcut strings and order are sourced from Rust. Extra descriptions
# describe evidence boundaries, not dispatch. Keep this list aligned with manual.md.
notes = {
    "Integration": ("选项菜单", "完整包管理当前用户的打开方式候选和右键菜单，独立终端说明限制", "系统集成"),
    "NewTab": ("标签菜单", "打开所在磁盘目录", "多标签"),
    "DuplicateTab": ("标签菜单", "独立复制当前视图、位置和历史", "多标签"),
    "CloseTab": ("标签菜单", "关闭当前页，保留窗口任务和编辑副本", "多标签"),
    "ReopenTab": ("标签菜单", "恢复最近关闭的标签", "多标签"),
    "PrevTab": ("标签菜单", "切换到左侧标签", "多标签"),
    "NextTab": ("标签菜单", "切换到右侧标签", "多标签"),
    "TabLeft": ("标签菜单", "调整当前页顺序", "多标签"),
    "TabRight": ("标签菜单", "调整当前页顺序", "多标签"),
    "DetachTab": ("标签菜单", "桌面创建独立窗口，失败保留原页", "多标签"),
    "Tree": ("标签菜单", "显示或隐藏当前目录分支和子目录", "多标签"),
    "Favorite": ("标签菜单", "收藏当前位置或取消收藏", "多标签"),
    "Favorites": ("标签菜单", "选择收藏地址并核对", "多标签"),
    "SaveSession": ("标签菜单", "手动保存各页路径和布局，排除口令与编辑输入", "多标签"),
    "RestoreSession": ("标签菜单", "保留当前页并按需恢复已保存的标签", "多标签"),
    "Rename": ("命令菜单", "核对单个文件或目录的新名称", "文件管理"),
    "CutFiles": ("命令菜单", "暂存选区，目标交付并校验后再处理来源", "文件管理"),
    "CopyToTab": ("命令菜单", "选择目标页并预览复制范围", "文件管理"),
    "MoveToTab": ("命令菜单", "确认移动范围，目标成功后复核再删除来源", "文件管理"),
    "Open": ("文件菜单", "输入路径或浏览，成功后换目录", "D1 / T边"),
    "Enter": ("双击名称", "进入目录和内包，支持的文档安全打开，其他文件预览，.. 上一级", "D1 / T1"),
    "Up": ("地址栏上一级", "存在父级或筛选，逐层返回并定位", "D1 / T1"),
    "Back": ("地址栏后退", "有后退历史，恢复上个位置", "D扩 / T扩"),
    "Next": ("地址栏前进", "有前进历史，恢复下一位置", "D扩 / T扩"),
    "Address": ("点地址文本", "可粘贴，转到或取消，失败保留文本", "D扩 / T边"),
    "History": (
        "地址栏历史",
        "有其他访问记录时，选择后填入地址，转到或取消，仅限本次会话",
        "D扩 / T扩",
    ),
    "Refresh": ("地址栏刷新", "重建当前目录或包内索引，按 ID 恢复", "D扩 / T扩"),
    "CopyFiles": ("文件菜单、右键", "只复制当前或勾选项，终端保留会话选区", "transfer"),
    "PasteFiles": ("文件菜单、右键", "按目标建包、追加或从终端会话提取", "transfer"),
    "OpenWith": ("文件菜单、右键", "选择文档处理器或终端编辑器，拒绝可执行内容", "verify_edits"),
    "Edits": ("工具菜单", "检查、写回、重开、定位、另存或明确放弃编辑副本", "verify_edits"),
    "Append": ("命令菜单、右键", "按当前包内目录预览并确认追加或替换，整链验证", "verify_update"),
    "OpenArchive": ("文件菜单、右键", "以签名试读本地文件或唯一选中成员，失败保留原位置", "verify_nested"),
    "Exit": ("文件菜单", "空闲退出，活动任务先询问", "T扩 / T边"),
    "Add": ("工具栏", "磁盘勾选优先，否则当前项，创建新 ZIP、7z 或 Linux RAR", "R / D2 / T2"),
    "Extract": (
        "工具栏或右键",
        "磁盘包、批量选区或包内，核对范围和映射后解压",
        "R / D1 / T1",
    ),
    "Test": ("工具栏", "单个压缩包或包内，完整性检查", "D2 / T2"),
    "Preview": ("工具栏或双击", "当前普通文本，限量显示和复制", "D3 / T3"),
    "Delete": (
        "工具栏",
        "磁盘删除或勾选可修改包内的成员，核对清单并两次确认，不能清空包",
        "R / D4 / T4",
    ),
    "Find": ("工具栏", "按名称查找，在包内默认递归", "D3 / T3"),
    "Info": ("工具栏", "单个压缩包或包内，读索引和方法信息", "D2 / T2"),
    "Locate": ("命令菜单", "在过滤或搜索结果中，打开并定位父目录", "D3 / T3"),
    "Actions": ("右键或操作", "行菜单保留已有选区，空白给出目录动作", "D1 / T1 / T边"),
    "Salvage": ("工具菜单、右键", "仅抢救可独立校验的 RAR 文件到新目录，保留未交付原因", "verify_salvage"),
    "Repair": ("工具菜单、右键", "在磁盘上修复单卷或由 REV 重建，独立测试后交付到新文件或新目录", "R / verify_recovery"),
    "Tasks": (
        "底部任务或工具菜单",
        "查看前台记录或本机后台队列，按任务状态操作",
        "D4 / T4 / T边",
    ),
    "Select": ("标记列", "有效条目独立切换，不标记父级", "D1 / T1"),
    "All": ("标记列表头", "当前视图全选，头部再次点击清空", "D扩 / T扩"),
    "Clear": ("工具菜单", "清空显式标记", "D扩 / T扩"),
    "Invert": ("工具菜单", "反转当前可见条目", "D扩 / T扩"),
    "Anchor": ("工具菜单或右键", "有效行设为范围起点", "D扩 / T扩"),
    "Range": ("工具菜单或右键", "有起点和有效终点，包含两端", "D扩 / T扩"),
    "Filter": ("工具菜单", "名称筛选，默认仅当前目录", "D扩 / T扩"),
    "Unfilter": ("工具菜单或上一级", "在筛选或搜索结果中，恢复原位置", "D扩 / T扩"),
    "Settings": ("选项菜单", "保存格式、等级、冲突策略，管理预设和引擎", "D扩 / T扩"),
    "Layout": ("选项菜单或表头", "排序、列宽、列显隐与水平偏移", "D扩 / T扩"),
    "Reset": ("选项菜单", "恢复显示与排序默认值", "D扩 / T扩"),
    "Mouse": ("选项菜单", "终端切换捕获，关闭后用键盘恢复", "T1 / T边"),
    "CycleTheme": ("选项菜单", "切换本界面的主题，保留选择和表单草稿", "B102"),
    "CycleLanguage": ("选项菜单", "切换显示语言，保持路径及协议不变", "B102"),
    "Help": ("帮助菜单", "显示操作、版本、鼠标计数和后端状态", "D扩 / T扩"),
    "About": ("帮助菜单", "显示 Taba 信息和引擎路径", "D扩 / T扩"),
}


def render():
    src = (ROOT / "crates/taba-classic/src/command.rs").read_text(encoding="utf8")
    labels = json.loads((ROOT / "crates/taba-core/resources/i18n/zh-CN.json").read_text(encoding="utf8"))
    registered = [(key, labels["cmd." + key], group, hint) for key, group, hint in
                  re.findall(r'^\s*(\w+),(\d),"([^"]*)",\[', src, re.M)]
    menus = re.findall(
        '"([^"]+)"',
        src.split("pub const MENUS:", 1)[1].split("];", 1)[0],
    )
    menus = [labels[item] for item in menus]
    assert {r[0] for r in registered} == set(notes) and len(registered) == len(notes)
    lines = [
        """# Taba 命令与输入对照

使用 `scripts/parity.py` 从 `taba-classic/src/command.rs` 生成本表。每一行都可以从括号里的主菜单进入。表中的“菜单”键盘路线是先按 F9，左右换组，上下选择后 Enter。终端列表也可按普通键 m。字段用 Tab 或 Shift+Tab 循环，左右箭头更改选项，Space 勾选或展开，Esc 逐层取消。

Linux 复验步骤见[构建手册](manual.md)。表中的 C、D、T 索引沿用 Phase 1。B102 对应 Linux 验收流程 102。测试定义和实际发行包结果分别记录。

**验证边界**　C 表示共享控制器用两种布局分别走命中和按键测试。D 表示 GPUI TestPlatform 的组件事件，目录选择器在回调边界提供测试结果。T 表示真正的控制台程序收到 Windows ConPTY 事件。编号对应复现场景，扩表示附加操作，边表示终端边界测试，R 表示核对请求与落盘。每行的实机状态针对最终发布文件在 Windows 桌面和 Windows Terminal 上的实体输入。ConPTY 与组件事件的结果另列在验收报告中。早期实际窗口的鼠标提取不能证明最后版本全部通过。

| ID | 名称（组） | GUI 鼠标 | GUI 键盘 | TUI 鼠标 | TUI 键盘 | 触发条件与结果 | 自动化用例 | 桌面 / Windows Terminal 实机 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |"""
    ]
    for key, label, group, hint in registered:
        click, desc, checks = notes[key]
        hot = hint or "菜单"
        gui = {"Exit": "Alt+F4 或菜单"}.get(key, hot)
        tui = {"Exit": "F10 / q 或菜单", "Mouse": "Ctrl+G 或 m"}.get(key, hot)
        gm = click
        status = "未测试 / 未测试"
        if key == "Mouse":
            gm = gui = "不适用"
            status = "不适用 / 未测试"
        if key == "DetachTab":
            tui = "使用独立终端会话"
            status = "未测试 / 仅桌面拆窗"
        lines.append(
            f"| `{key}` | {label}（{menus[int(group)]}） | {gm} | {gui} | {click} | {tui} | {desc} | C / {checks} | {status} |"
        )
    lines.append("""
## 如何核对

- C 在 `every_command_activates_from_both_menus_and_both_input_routes` 真正激活并检查结果。`command_ids_and_shortcuts_are_unique` 验证 ID、快捷键及工具栏顺序。`matrix_covers_every_command_once` 验证每一行、入口及测试索引。
- R 在 `identical_requests_and_disk_output_in_all_layouts` 比对解压、添加和删除的请求，检查实际文件。输入焦点、过期加载、双击捕获、表头与选区另有单测。
- D1 对应 `desktop_pointer_route` 和 `desktop_keyboard_route`。D2、D3 和 D4 的删除分支对应 `*_package_search_remove`。D4 的加密、暂停、取消与冲突对应 `*_encryption_conflict_cancel`。D扩对应 `*_menus_and_recovery`、`*_address_history`、`*_large_scope`、`*_implicit_parents` 和 `help_reports_pointer_delivery_and_size`。T1–T4 对应 `scripts/interactive.py`，T边对应 `scripts/terminal_edges.py`。D4 另有 `*_seven_delete_and_zip_aes` 与 `*_overwrite_requires_consent`、`*_changed_target_and_cancelled_conflict`，T4 另有 `scripts/extra_routes.py`。T扩由 `scripts/extra_routes.py`、`scripts/range_bench.py` 和 `scripts/terminal_edges.py` 核对。T 边界还覆盖 `bench.py` 中 10 万条目读取时查看任务、取消和切换目录。扩展测试按场景覆盖操作，每个入口的实体输入仍需单独核验。
- B102 在 `scripts/gui_engine25.py` 与 `scripts/engine_ui25.py` 分别通过菜单点击和 F11、F12 操作，核对界面变化、所处目录和保存的偏好。
- 对比脚本 `scripts/cross.py` 另查文件集合、空目录和内容哈希。`scripts/accept.ps1` 从新解开的便携目录执行。更多步骤见[复验手册](manual.md)。

## 载体差异

| 行为 | 桌面 | 终端 |
| --- | --- | --- |
| 打开与浏览 | 原生文件、文件夹选择器，系统窗口键盘操作 | 本机目录列表，打开时也列出可读包，盘符、上级、新建、位置与确认均在终端内 |
| 复制与粘贴 | 组件及系统剪贴板，密码禁复制 | Taba 会话内复制缓冲区，Ctrl+V 使用内部内容，宿主粘贴支持括号粘贴 |
| 捕获与标题栏 | 系统原生窗口控制 | Ctrl+G 控制鼠标捕获，宿主拦截右键时点“操作” |
| 退出 | 文件菜单或系统关闭 | 文件菜单、F10 或列表下 q |

业务命令共用同一份实现。载体特有的目录选择器、输入法、终端转发与剪贴板仍需各自核验，表格只说明入口与已编写的测试。""")
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    if ap.parse_args().check:
        if dest.read_text(encoding="utf8") != render():
            raise SystemExit("请重新生成 docs/parity.md")
    else:
        dest.parent.mkdir(exist_ok=True)
        dest.write_text(render(), encoding="utf8")
