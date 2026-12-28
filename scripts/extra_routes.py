"""Two extra release ConPTY routes. No shell, client clipboard or desktop."""

import argparse
import json
import os
import secrets
import shutil
import subprocess
import tempfile
from pathlib import Path

from check_files import tree
from fixtures import BASE, DRIVER, declared_zip, digest, make_zip, warning_zip
from interactive import (
    ALT_ENTER,
    DEL,
    DOWN,
    ENTER,
    ESC,
    F2,
    F4,
    F6,
    F7,
    F8,
    TAB,
    Session,
)
from pty_test import ROOT


def command(exe, folder, *args):
    env = dict(
        os.environ,
        PATH=str(Path(os.environ["WINDIR"]) / "System32"),
        TEMP=str(folder),
        TMP=str(folder),
    )
    p = subprocess.run(
        [exe, *args, "--json"],
        cwd=folder,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=15,
    )
    j = json.loads(p.stdout)
    assert p.returncode == 0 and not p.stderr and j["status"] == "ok", j["error"]
    return j["data"]


RAR = (
    (
        "rar_windows",
        "传统资料.rar",
        "testdir/test.txt",
        "2d45c5f87d1b6cef59a1d67a0ddeea9c75a7df81e5b64d30ecff39199b411bd9",
    ),
    (
        "rar5_compressed",
        "新版资料.rar",
        "test.bin",
        "588870a2dade35c2650fbb7898c9a9c7f21fce7c281198604e8d0c9737f2c375",
    ),
)


def make_case(exe, d):
    d.mkdir()
    for name, content in DRIVER.items():
        path = d / name
        if name.endswith("/"):
            path.mkdir(parents=True)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
    folder = d / "Drivers" / "复核"
    folder.mkdir()
    for i in range(8):
        (folder / f"清单{i}.txt").write_bytes(bytes([i]))
    command(exe, d, "create", "保留.7z", "Drivers", "--format", "7z")
    (d / "附件.txt").write_text("随包说明 • 请保留\n原始内容", encoding="utf-8")
    (d / "读回").mkdir()
    make_zip(
        d / "冲突副本.zip",
        [
            (name.rsplit("/", 1)[1], data)
            for name, data in DRIVER.items()
            if name.startswith("Drivers/x64/") and not name.endswith(".txt")
        ],
    )
    warning_zip(d / "日期待核对.zip")
    declared_zip(d / "容量上限.zip", (1 << 40) + 1)
    if shutil.disk_usage(d).free < 1 << 40:
        declared_zip(d / "空间核对.zip", 1 << 40)
    make_zip(
        d / "目录回退.zip",
        [
            ("保留层/父级/子目录/仅此.txt", b"implicit"),
            ("保留层/显式/", b""),
            ("保留层/显式/移除.txt", b"explicit"),
            ("保留.txt", b"saved"),
        ],
    )
    for tag, name, _, _ in RAR:
        source = (
            ROOT
            / "crates/taba-core/tests/data/libarchive"
            / f"test_read_format_{tag}.rar"
        )
        (d / name).write_bytes(source.read_bytes())


def header_warning(c):
    filename = "日期待核对.zip"
    before = digest(c.directory / filename)
    c.enter(filename)
    c.wait("»")
    c.wait("包头警告 0x2")
    c.toolbar("信息", ALT_ENTER)
    c.wait("压缩包信息")
    c.wait("包头警告 0x2")
    c.dismiss()
    c.toolbar("测试", F7)
    c.wait("测试 · 部分完成")
    c.wait("包头警告 0x2")
    c.dismiss()
    c.mark("核对.txt")
    if c.mouse:
        c.label("·删除·")
    else:
        c.send(DEL)
    c.wait("无法保证保留内容")
    c.toolbar("解压到", F6)
    c.wait("已选条目")
    c.wait("包头警告 0x2")
    c.set_field("目的地", "核对")
    c.ok()
    c.wait("解压到 · 部分完成")
    c.wait("包头警告 0x2")
    c.dismiss()
    if c.mouse:
        c.label("任务 F8")
    else:
        c.send(F8)
    c.wait("任务列表")
    c.button("测试 · 部分完成", (DOWN, ENTER))
    c.wait("任务记录")
    c.wait("包头警告 0x2")
    c.button("复制", (TAB, ENTER))
    c.button("关闭", (ESC,))
    c.wait("任务列表")
    c.wait("2/2")
    c.button("关闭", (ESC,))
    c.step("F8 任务列表中选择前一个已完成的测试，查看详情、复制、关闭后保持所选记录")
    assert (c.directory / "核对/核对.txt").read_bytes() == b"Taba text"
    assert digest(c.directory / filename) == before
    c.up()
    c.wait(filename)
    c.step("日期缺失的 ZIP 在信息、测试、提取中显示警告 0x2，禁用删除，正文读回一致")


def check_size_limits(c):
    for stem, message in [("容量上限", "单次展开上限"), ("空间核对", "空间不足")]:
        archive = c.directory / f"{stem}.zip"
        if stem == "空间核对" and not archive.exists():
            continue
        old = digest(archive)
        c.enter(archive.name)
        c.wait("one.txt")
        c.mark("one.txt")
        c.toolbar("解压到", F6)
        c.wait("已选条目")
        c.ok()
        c.wait("解压到 · 失败")
        c.wait(message)
        assert ".taba-" not in c.text
        c.dismiss()
        assert digest(archive) == old and not (c.directory / stem).exists()
        assert not list(c.directory.glob(".taba-*"))
        c.up()
        c.wait(archive.name)
        c.step(f"ZIP64 {message}，来源未变，无文件或暂存残留")


def rar_read_only(c):
    d = c.directory
    for tag, name, entry, sha in RAR:
        source = d / name
        before = digest(source)
        c.enter(name)
        c.wait("»")
        c.toolbar("信息", ALT_ENTER)
        c.wait("压缩包信息")
        c.wait("RAR5" if "rar5" in tag else "RAR")
        c.dismiss()
        c.toolbar("测试", F7)
        c.wait("完整性测试通过")
        c.dismiss()
        path = Path(entry)
        for component in path.parts[:-1]:
            c.enter(component)
            c.wait("\\" + component)
        with c.guard:
            heading = c.screen.display[0]
        assert heading.startswith(" Taba  │") and name + " » " in heading
        c.mark(path.name)
        c.wait("已选 1 项")
        if c.mouse:
            c.label("·删除·")
        else:
            c.send(DEL)
        c.wait("只读")
        assert "从压缩包移除" not in c.text
        c.toolbar("解压到", F6)
        c.wait("已选条目")
        c.set_field("目的地", tag)
        c.ok()
        c.wait("解压到 · 完成")
        c.dismiss()
        assert tree(d / tag) == {path.name: sha}
        assert digest(source) == before
        for _ in path.parts:
            c.up()
        c.wait(name)
        c.step(f"{tag} 浏览、信息、测试、只读删除保护、选择提取 {entry} SHA-256 {sha}")


def fallback_after_removal(c):
    def remove(name):
        c.wait(name)
        c.mark(name)
        c.toolbar("删除", DEL)
        c.wait("从压缩包移除")
        c.button("确认删除", (TAB, ENTER))
        c.wait("再次确认删除")
        c.button("确认删除", (TAB, ENTER))
        c.wait("删除 · 完成")
        c.dismiss()

    def back():
        if c.mouse:
            c.click(1, 3)
        else:
            c.send(ESC + "[1;3D")

    for name in ("目录回退.zip", "保留层", "父级", "子目录"):
        c.wait(name)
        c.enter(name)
    remove("仅此.txt")
    c.wait("+ 显式")
    assert "父级" not in c.text and "仅此.txt" not in c.text
    c.enter("显式")
    remove("移除.txt")
    c.wait("0 文件夹   0 文件")
    assert c.text.splitlines()[0].rstrip().endswith(r"\保留层\显式")
    back()
    c.wait("+ 显式")
    back()
    c.wait("保留.txt")
    assert "父级" not in c.text
    back()
    c.wait("目录回退.zip")
    c.wait("保留.7z")
    after = command(c.exe, c.directory, "list", "目录回退.zip")
    assert {e["path"] for e in after["entries"]} == {"保留.txt", "保留层/显式"}
    c.step("删除最后一项后跨越多层隐式父目录，显式空目录仍可访问，后退跳过失效历史。")


def target_changed(c):
    d = c.directory
    target = d / "读回"
    cat = target / "打印机.cat"
    inf = target / "打印机.inf"
    cat.write_bytes(b"version A")
    inf.write_bytes(b"sentinel")
    initial = cat.stat()
    c.wait("冲突副本.zip")
    c.enter("冲突副本.zip")
    for name in ("打印机.cat", "打印机.inf"):
        c.wait(name)
        c.mark(name)
    c.wait("已选 2 项")
    for change in (False, True):
        c.toolbar("解压到", F6)
        c.wait("已选条目")
        c.set_field("目的地", "读回")
        c.ok()
        c.wait("文件冲突")
        c.wait("/打印机.cat")
        if not change:
            c.button("跳过", (TAB, ENTER))
            c.wait("/打印机.inf")
            c.button("取消")
            c.wait("解压到 · 已取消")
            c.wait("跳过  打印机.cat")
            assert cat.read_bytes() == b"version A"
            c.step("在第二次冲突时取消，清单保留先前跳过的 CAT，两个目标原样保留")
        else:
            with cat.open("r+b") as out:
                out.write(b"version B")
            os.utime(cat, ns=(initial.st_atime_ns, initial.st_mtime_ns))
            updated = cat.stat()
            assert (
                updated.st_size == initial.st_size
                and updated.st_mtime_ns == initial.st_mtime_ns
                and updated.st_ino == initial.st_ino
            )
            c.button("[覆盖]", (TAB, TAB, TAB, ENTER))
            c.wait("解压到 · 失败")
            c.wait("已变化")
            assert cat.read_bytes() == b"version B"
            c.step("冲突决策期间原地等长改写并恢复修改时间，拒绝覆盖新版本，INF 未触及")
        c.dismiss()
        assert inf.read_bytes() == b"sentinel"
        assert not list(target.glob(".taba-*"))
    c.up()
    c.wait("保留.7z")


def seven_delete(c):
    d = c.directory
    file = d / "保留.7z"
    before = digest(file)
    expected = tree(d / "Drivers")
    c.enter(file.name)
    c.wait("+ Drivers")
    c.enter("Drivers")
    c.wait("+ x64")
    c.mark("复核")
    c.toolbar("删除", DEL)
    c.wait("默认显示前 5 项")
    c.button("展开清单", (TAB, TAB, ENTER))
    c.wait("收起清单")
    for i in range(8):
        assert f"清单{i}.txt" in c.text
    c.button("收起清单")
    c.wait("展开清单")
    c.button("取消", (ESC,))
    assert digest(file) == before
    c.mark("复核")
    c.step("目录删除预检包含所有后代，展开及收起清单，取消后原包哈希不变")
    c.enter("x64")
    c.wait("打印机.inf")
    c.mark("打印机.inf")
    c.toolbar("删除", DEL)
    c.wait("从压缩包移除")
    c.button("确认删除", (TAB, ENTER))
    c.wait("再次确认删除")
    c.button("取消")
    c.button("取消", (ESC,))
    assert digest(file) == before
    c.toolbar("删除", DEL)
    c.wait("从压缩包移除")
    for _ in range(2):
        c.button("确认删除", (TAB, ENTER))
    c.wait("删除 · 完成")
    c.dismiss()
    assert "打印机.inf" not in c.text and "打印机.cat" in c.text
    for _ in range(3):
        c.up()
    c.wait(file.name)
    assert tree(d / "Drivers") == expected and digest(file) != before
    assert command(c.exe, d, "test", file)["verified"]
    out = d.parent / (d.name + "-check")
    command(c.exe, d, "extract", file, "--dest", out)
    del expected["x64/打印机.inf"]
    assert tree(out / "Drivers") == expected
    c.step(
        "普通 7z 删除二次确认默认取消，提交删除 x64 INF，保留 ARM64 同名文件、全部其他内容与空目录"
    )


def zip_aes(c):
    d = c.directory
    src = d / "附件.txt"
    original = digest(src)
    pw = secrets.token_hex(12)
    other = secrets.token_hex(12)
    c.menu(2, "取消全选", 3)
    c.mark(src.name)
    c.toolbar("添加", F2)
    c.wait("附件.zip")
    sentinel = d / "同名.zip"
    sentinel.write_bytes(b"keep this")
    c.set_field("文件名", sentinel.name)
    c.button("字典、分卷与密码", (TAB, TAB, TAB, TAB, TAB, ENTER))
    c.wait("设置密码")
    if c.mouse:
        c.label("设置密码", last=True)
    c.password(pw)
    c.button("确认密码", (TAB,))
    c.password(other)
    c.ok()
    c.wait("两次密码输入不一致")
    if c.mouse:
        x, y = c.at("确认密码", last=True)
        c.click(c.at("清空", last=True)[0], y)
    else:
        c.send("\x01")
    c.password(pw)
    c.ok()
    c.wait("内容加密")
    c.ok()
    c.wait("修改文件名")
    assert sentinel.read_bytes() == b"keep this"
    c.set_field("文件名", "附件.zip")
    c.ok()
    c.wait("添加 · 完成")
    assert sentinel.read_bytes() == b"keep this"
    c.step("同名建包提示与改名重试，保留 AES 参数，既有同名文件未改写")
    c.wait("AES-256")
    c.dismiss()
    c.current("附件.zip")
    c.toolbar("测试", F7)
    c.wait("请输入密码")
    c.password(other)
    c.ok()
    c.wait("请重试密码")
    c.password(pw)
    c.ok()
    c.wait("完整性测试通过")
    c.dismiss()
    c.enter("附件.zip")
    c.wait("»")
    c.wait(src.name)
    c.mark(src.name)
    c.toolbar("查看", F4)
    c.wait("请输入密码")
    c.password(pw)
    c.ok()
    c.wait("随包说明")
    c.dismiss()
    c.toolbar("解压到", F6)
    c.wait("已选条目")
    c.set_field("目的地", "读回")
    c.ok()
    c.wait("请输入密码")
    c.password(pw)
    c.ok()
    c.wait("解压到 · 完成")
    c.dismiss()
    assert digest(d / "读回" / src.name) == digest(src) == original
    assert command(c.exe, d, "list", "附件.zip")["entries"][0]["encrypted"]
    c.step(
        "ZIP AES 双输不一致、修正、错密重试、测试、预览和相对路径提取，原件与读回 SHA-256 相同"
    )
    return [pw, other]


def verify(exe, record):
    with tempfile.TemporaryDirectory(dir=BASE, prefix="进阶-") as tmp:
        for mouse in (True, False):
            name = "extra-mouse" if mouse else "extra-keys"
            d = Path(tmp) / name
            make_case(exe, d)
            c = Session(exe, d, mouse)
            try:
                c.wait("保留.7z")
                header_warning(c)
                check_size_limits(c)
                rar_read_only(c)
                fallback_after_removal(c)
                target_changed(c)
                seven_delete(c)
                protected = zip_aes(c)
                c.quit()
                if record:
                    c.record_redacted(
                        ROOT / "evidence/conpty" / (name + ".cast"), protected
                    )
            finally:
                c.stop()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    verify(args.exe.resolve(), args.record)
