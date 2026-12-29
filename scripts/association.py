"""可撤销的文件关联：把 Taba 登记为压缩包的候选打开方式，并可完整撤销。

只登记候选，不改默认打开方式，也不改用户已有的设置：
- Linux 只写自己的桌面条目，不读写 mimeapps.list。
- Windows 只写自己的 ProgID，并在扩展名的 OpenWithProgids 里追加一项，
  旧值原样记录，撤销时逐项还原。

撤销后与登记前一致：不存在的键、值和桌面条目都会消失。登记文件放在程序旁边，
与程序旁的设置文件一致。
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from datetime import datetime, timezone
from pathlib import Path

EXTENSIONS = (".zip", ".7z", ".rar", ".rar5")
DESKTOP_ID = "taba.desktop"
PROGID = "Taba.Archive"
STATE_NAME = "taba.association.json"
DEFAULT_HIVE = "HKCU\\Software\\Classes"


def now():
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat()


class AssociationError(RuntimeError):
    """关联登记或撤销失败。"""


# ---------------------------------------------------------------- Windows 后端
class WindowsRegistry:
    """HKCU 下的注册表读写，只处理扩展名键与自有 ProgID 键。"""

    def __init__(self, root=DEFAULT_HIVE):
        if not root.upper().startswith("HKCU"):
            raise AssociationError(f"只允许当前用户范围，收到 {root}")
        self.root = root

    def _split(self, path):
        parts = [p for p in path.split("\\") if p]
        if parts[0].upper() != "HKCU":
            raise AssociationError(f"只允许当前用户范围，收到 {path}")
        return parts[1:]

    def _open(self, path, create=False):
        import winreg

        parts = self._split(path)
        if create:
            return winreg.CreateKeyEx(
                winreg.HKEY_CURRENT_USER, "\\".join(parts), 0, winreg.KEY_ALL_ACCESS
            )
        return winreg.OpenKey(
            winreg.HKEY_CURRENT_USER, "\\".join(parts), 0, winreg.KEY_READ
        )

    def exists(self, path):
        try:
            with self._open(path):
                return True
        except FileNotFoundError:
            return False

    def read(self, path):
        """返回 (是否存在, 默认值, {值名: 值})。"""
        import winreg

        try:
            key = self._open(path)
        except FileNotFoundError:
            return False, None, {}
        with key:
            try:
                default, _ = winreg.QueryValueEx(key, "")
            except FileNotFoundError:
                default = None
            values = {}
            index = 0
            while True:
                try:
                    name, value, _ = winreg.EnumValue(key, index)
                except OSError:
                    break
                values[name] = value
                index += 1
        return True, default, values

    def write(self, path, default=None, values=None):
        import winreg

        with self._open(path, create=True) as key:
            if default is not None:
                winreg.SetValueEx(key, "", 0, winreg.REG_SZ, default)
            for name, value in (values or {}).items():
                winreg.SetValueEx(key, name, 0, winreg.REG_SZ, value)

    def delete_value(self, path, name):
        import winreg

        try:
            with self._open(path) as key:
                winreg.DeleteValue(key, name)
        except FileNotFoundError:
            pass

    def delete_key(self, path):
        """删除键及其子键，只用于本脚本自己创建的键。"""
        import winreg

        parts = self._split(path)

        def delete(prefix):
            try:
                with winreg.OpenKey(
                    winreg.HKEY_CURRENT_USER, "\\".join(prefix), 0, winreg.KEY_READ
                ) as key:
                    subkeys = []
                    index = 0
                    while True:
                        try:
                            subkeys.append(winreg.EnumKey(key, index))
                            index += 1
                        except OSError:
                            break
            except FileNotFoundError:
                return
            for name in subkeys:
                delete(prefix + [name])
            try:
                winreg.DeleteKey(winreg.HKEY_CURRENT_USER, "\\".join(prefix))
            except OSError:
                pass

        delete(parts)


# ------------------------------------------------------------------ Linux 后端
class XdgDesktop:
    """XDG 桌面条目的读写。不碰 mimeapps.list，也不改默认打开方式。"""

    def __init__(self, data_home):
        self.data_home = Path(data_home)
        self.desktop_path = self.data_home / "applications" / DESKTOP_ID

    def desktop_text(self, exe):
        return (
            "[Desktop Entry]\n"
            "Type=Application\n"
            "Name=Taba\n"
            "Comment=压缩包管理器\n"
            f"Exec={exe} --gui -- %f\n"
            "Icon=taba\n"
            "Terminal=false\n"
            "Categories=Utility;Archiving;FileManager;\n"
            "MimeType=application/zip;application/x-7z-compressed;"
            "application/vnd.rar;application/x-rar;\n"
        )


# ------------------------------------------------------------------ 关联登记
class Association:
    """登记候选打开方式，并保存足以还原的旧值。"""

    def __init__(self, platform, backend, exe=None, state=None):
        self.platform = platform
        self.backend = backend
        self.exe = Path(exe).resolve() if exe else None
        self.state_path = Path(state) if state else None

    def _state_file(self, exe=None):
        if self.state_path:
            return self.state_path
        target = exe or self.exe
        if not target:
            raise AssociationError("缺少可执行文件路径")
        return target.parent / STATE_NAME

    def _read_state(self, path):
        if not path.is_file():
            return None
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            raise AssociationError(f"无法读取登记文件 {path}：{error}") from error
        if data.get("version") != 1:
            raise AssociationError("登记文件版本不符，请人工检查")
        return data

    def _write_state(self, path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
        )

    # ------------------------------------------------------------------ 登记
    def install(self):
        if not self.exe:
            raise AssociationError("缺少可执行文件路径")
        if not self.exe.is_file():
            raise AssociationError(f"可执行文件不存在 {self.exe}")
        state_path = self._state_file()
        if state_path.is_file():
            raise AssociationError(f"已存在登记文件 {state_path}，请先撤销再重新登记")
        record = {
            "version": 1,
            "platform": self.platform,
            "exe": str(self.exe),
            "created": now(),
            "extensions": {},
            "progid": {},
        }
        if self.platform == "windows":
            self._install_windows(record)
        else:
            self._install_linux(record)
        self._write_state(state_path, record)
        return record

    def _install_windows(self, record):
        progid_path = f"{self.backend.root}\\{PROGID}"
        if self.backend.read(progid_path)[0]:
            raise AssociationError(f"{progid_path} 已存在，请先撤销或改用其他标识")
        record["progid"] = {"existed": False}
        command = f'"{self.exe}" --gui -- "%1"'
        self.backend.write(
            progid_path,
            default="Taba 压缩包管理器",
            values={"DefaultIcon": f"{self.exe},0"},
        )
        self.backend.write(f"{progid_path}\\shell\\open\\command", default=command)
        for extension in EXTENSIONS:
            path = f"{self.backend.root}\\{extension}"
            existed, _, values = self.backend.read(path)
            previous = values.get("OpenWithProgids")
            record["extensions"][extension] = {
                "existed": existed,
                "open_with": previous,
            }
            entries = [
                item
                for item in (previous or "").split(";")
                if item and item != PROGID
            ]
            entries.append(PROGID)
            self.backend.write(path, values={"OpenWithProgids": ";".join(entries)})

    def _install_linux(self, record):
        if self.backend.desktop_path.exists():
            raise AssociationError(
                f"{self.backend.desktop_path} 已存在，请先撤销或改名后再登记"
            )
        record["desktop"] = {"existed": False}
        self.backend.desktop_path.parent.mkdir(parents=True, exist_ok=True)
        self.backend.desktop_path.write_text(
            self.backend.desktop_text(self.exe), encoding="utf-8"
        )

    # ------------------------------------------------------------------ 撤销
    def uninstall(self, state_path=None):
        path = Path(state_path) if state_path else None
        if path is None and self.exe:
            path = self._state_file()
        if path is None:
            return None
        record = self._read_state(path)
        if not record:
            return None
        if record.get("platform") != self.platform:
            raise AssociationError("登记文件属于其他平台，请在本机检查")
        if self.platform == "windows":
            self._uninstall_windows(record)
        else:
            self._uninstall_linux(record)
        path.unlink()
        return record

    def _uninstall_windows(self, record):
        for extension, previous in record["extensions"].items():
            path = f"{self.backend.root}\\{extension}"
            if not previous.get("existed"):
                # 原来没有这个键，撤销时整个删除，不留下空壳。
                if self.backend.exists(path):
                    self.backend.delete_key(path)
                continue
            if previous.get("open_with") is None:
                self.backend.delete_value(path, "OpenWithProgids")
            else:
                self.backend.write(
                    path, values={"OpenWithProgids": previous["open_with"]}
                )
        progid_path = f"{self.backend.root}\\{PROGID}"
        if self.backend.exists(progid_path):
            self.backend.delete_key(progid_path)

    def _uninstall_linux(self, record):
        if self.backend.desktop_path.exists():
            self.backend.desktop_path.unlink()

    # ------------------------------------------------------------------ 状态
    def status(self, state_path=None):
        path = Path(state_path) if state_path else None
        if path is None and self.exe:
            path = self._state_file()
        record = self._read_state(path) if path and path.is_file() else None
        detail = {}
        if record and self.platform == "windows":
            for extension in EXTENSIONS:
                exists, default, values = self.backend.read(
                    f"{self.backend.root}\\{extension}"
                )
                detail[extension] = {
                    "exists": exists,
                    "default": default,
                    "open_with": values.get("OpenWithProgids"),
                }
        elif record:
            detail["desktop"] = str(self.backend.desktop_path)
            detail["desktop_exists"] = self.backend.desktop_path.is_file()
        return {
            "platform": self.platform,
            "installed": bool(record),
            "state_file": str(path) if path else None,
            "exe": record.get("exe") if record else None,
            "detail": detail,
        }


def build_backend(args):
    if sys.platform == "win32":
        return "windows", WindowsRegistry(args.root or DEFAULT_HIVE)
    data_home = args.root or os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share"
    return "linux", XdgDesktop(data_home)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("status", "install", "uninstall"))
    parser.add_argument("--exe", type=Path, help="taba 可执行文件路径")
    parser.add_argument("--root", help="Windows 注册表根或 Linux 数据目录")
    parser.add_argument("--state", type=Path, help="登记文件路径")
    args = parser.parse_args(argv)

    platform, backend = build_backend(args)
    if args.action == "install" and not args.exe:
        parser.error("install 需要 --exe")
    association = Association(platform, backend, exe=args.exe, state=args.state)
    if args.action == "install":
        record = association.install()
        print(
            json.dumps(
                {"action": "install", "exe": record["exe"], "platform": platform},
                ensure_ascii=False,
            )
        )
    elif args.action == "uninstall":
        record = association.uninstall()
        print(
            json.dumps(
                {"action": "uninstall", "restored": bool(record)}, ensure_ascii=False
            )
        )
    else:
        print(json.dumps(association.status(), ensure_ascii=False, indent=2))


if __name__ == "__main__":
    try:
        main()
    except AssociationError as error:
        print(f"关联操作失败：{error}", file=sys.stderr)
        raise SystemExit(1)
