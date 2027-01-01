"""Unit check the walkthrough file checker with isolated artificial outputs only."""

import argparse
import secrets
import shutil
import subprocess
import tempfile
from pathlib import Path

from fixtures import BASE, DRIVER, large_files, make_zip, route
from manual import APP, check_case, require, run_command, source


def test_artifacts(exe):
    with tempfile.TemporaryDirectory(prefix="人工核对器自测-", dir=BASE) as tmp:
        root = Path(tmp)
        app = root / APP
        (app / "engine").mkdir(parents=True)
        shutil.copyfile(exe, app / "taba.exe")
        shutil.copyfile(exe.parent / "taba_explorer.dll", app / "taba_explorer.dll")
        shutil.copyfile(exe.parent / "engine/7z.dll", app / "engine/7z.dll")
        d = root / "自测"
        before = root / "打印机驱动.zip"
        large = root / "大型.zip"
        make_zip(before, DRIVER.items())
        make_zip(large, large_files(7))
        route(d, before, large, 17)
        original = source(d)

        def rejected(case, fragment):
            try:
                check_case(d, original, case)
            except ValueError as error:
                require(fragment in str(error), f"预期 {fragment}")
            else:
                raise ValueError("错误产物被接受")

        rejected(1, "缺少 2 项")
        out = d / "输出"
        run_command(
            root,
            "extract",
            before,
            "--base",
            "Drivers/x64",
            "--entry",
            "打印机.cat",
            "--entry",
            "打印机.inf",
            "--dest",
            out,
        )
        check_case(d, original, 1)
        (out / "打印机.inf").write_bytes(DRIVER["Drivers/arm64/打印机.inf"])
        rejected(1, "内容不同 1 项")
        (out / "打印机.inf").write_bytes(DRIVER["Drivers/x64/打印机.inf"])
        (out / "多余").mkdir()
        rejected(1, "额外 1 项")
        for ext in ("zip", "7z"):
            run_command(
                root,
                "create",
                d / ("自测." + ext),
                d / "素材",
                d / "说明.txt",
                "--format",
                ext,
            )
        check_case(d, original, 2)
        (d / "素材/空目录").rmdir()
        rejected(2, "缺少 1 项")
        run_command(
            root, "extract", large, "--base", "资料/日本語", "--dest", d / "定位提取"
        )
        check_case(d, original, 3)
        (d / "定位提取/目标说明.txt").write_text("other", encoding="utf-8")
        rejected(3, "内容不同 1 项")
        rejected(4, "删除后保留的条目不符")
        saved = root / "留存.zip"
        make_zip(
            saved, [(k, v) for k, v in DRIVER.items() if k != "Drivers/x64/打印机.inf"]
        )
        shutil.copyfile(saved, d / "删除副本.zip")
        output = d / "随机数据.7z"
        raw = d / "随机数据.bin"
        key = secrets.token_hex(20).encode()
        result = subprocess.run(
            [
                app / "taba.exe",
                "create",
                output,
                raw,
                "--dict-size",
                "1MiB",
                "--volume-size",
                "8MiB",
                "--password-stdin",
                "--encrypt-names",
                "--json",
            ],
            cwd=root,
            input=key,
            capture_output=True,
            timeout=80,
        )
        require(
            result.returncode == 0 and key not in result.stdout + result.stderr,
            "测试卷生成失败",
        )
        shutil.copyfile(raw, d / "随机数据 (1).bin")
        check_case(d, original, 4)
        (d / "随机数据.7z.002").rename(d / "临时移出")
        rejected(4, "分卷不足")
    print(
        "文件核对器自测通过。正确产物四组，拒绝缺件、ARM64 误选、多余目录、遗漏空目录、错内容、删除不符及缺卷。"
    )
    print("隔离 CLI 样本，仅验证核对器。未操纵窗口，未计作实机输入。")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    test_artifacts(parser.parse_args().exe.resolve())
