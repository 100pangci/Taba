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

    def delete_empty(self, path):
        import winreg
        try:
            with self._open(path) as key:
                if winreg.QueryInfoKey(key)[:2] != (0, 0):
                    return
            winreg.DeleteKey(winreg.HKEY_CURRENT_USER, "\\".join(self._split(path)))
        except FileNotFoundError:
            pass


# ------------------------------------------------------------------ Linux 后端
class XdgDesktop:
    """XDG 桌面条目的读写。不碰 mimeapps.list，也不改默认打开方式。"""

    def __init__(self, data_home):
        self.data_home = Path(data_home)
        self.desktop_path = self.data_home / "applications" / DESKTOP_ID

    def desktop_text(self, exe):
        if any(c in str(exe) for c in '\n\r\t'):
            raise AssociationError("桌面启动路径不能包含换行或制表符")
        # Exec 的参数引号转义在桌面条目的反斜线转义之后解析。
        quoted = ''.join(('\\' + c if c in '\\"`$' else c) for c in str(exe))
        quoted = quoted.replace('\\', '\\\\').replace('%', '%%')
        return (
            "[Desktop Entry]\n"
            "Type=Application\n"
            "Name=Taba\n"
            "Comment=压缩包管理器\n"
            f'Exec="{quoted}" --gui -- %f\n'
            "Icon=taba\n"
            "Terminal=false\n"
            "Categories=Utility;Archiving;\n"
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
        with path.open("x", encoding="utf-8") as stream:
            json.dump(data, stream, ensure_ascii=True, indent=2)

    # ------------------------------------------------------------------ 登记
    def install(self):
        if not self.exe:
            raise AssociationError("缺少可执行文件路径")
        if not self.exe.is_file():
            raise AssociationError(f"可执行文件不存在 {self.exe}")
        state_path = self._state_file()
        if os.path.lexists(state_path):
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
        for extension in EXTENSIONS:
            path = f"{self.backend.root}\\{extension}"
            candidates = path + "\\OpenWithProgids"
            existed, _, values = self.backend.read(candidates)
            if any(k.lower() == PROGID.lower() for k in values):
                raise AssociationError(f"已存在候选 {extension}，请先核对")
            record["extensions"][extension] = {
                "existed": self.backend.exists(path), "candidates": existed,
            }
        command = f'"{self.exe}" --gui -- "%1"'
        self.backend.write(progid_path, default="Taba 压缩包管理器")
        self.backend.write(progid_path + "\\DefaultIcon", default=f'"{self.exe}",0')
        self.backend.write(progid_path + "\\shell\\open\\command", default=command)
        for extension in EXTENSIONS:
            self.backend.write(f"{self.backend.root}\\{extension}\\OpenWithProgids", values={PROGID: ""})

    def _install_linux(self, record):
        if self.backend.desktop_path.exists():
            raise AssociationError(
                f"{self.backend.desktop_path} 已存在，请先撤销或改名后再登记"
            )
        record["desktop"] = {"existed": False}
        self.backend.desktop_path.parent.mkdir(parents=True, exist_ok=True)
        text = self.backend.desktop_text(self.exe)
        with self.backend.desktop_path.open("x", encoding="utf-8") as stream:
            stream.write(text)

    # ------------------------------------------------------------------ 撤销
    def uninstall(self, state_path=None):
        path = Path(state_path) if state_path else self.state_path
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
        root = self.backend.root
        progid = f"{root}\\{PROGID}"
        command = progid + "\\shell\\open\\command"
        if self.backend.read(command)[1] != f'"{record["exe"]}" --gui -- "%1"':
            raise AssociationError("启动命令已有变化，未撤销")
        for ext in EXTENSIONS:
            previous = record["extensions"][ext]
            path = f"{root}\\{ext}"
            candidates = path + "\\OpenWithProgids"
            if self.backend.read(candidates)[2].get(PROGID) == "":
                self.backend.delete_value(candidates, PROGID)
            if not previous["candidates"]:
                self.backend.delete_empty(candidates)
            if not previous["existed"]:
                self.backend.delete_empty(path)
        icon = progid + "\\DefaultIcon"
        for key, expected in [(command, f'"{record["exe"]}" --gui -- "%1"'),
                              (icon, f'"{record["exe"]}",0'), (progid, "Taba 压缩包管理器")]:
            if self.backend.read(key)[1] == expected:
                self.backend.delete_value(key, "")
        for key in [command, progid + "\\shell\\open", progid + "\\shell", icon, progid]:
            self.backend.delete_empty(key)

    def _uninstall_linux(self, record):
        path = self.backend.desktop_path
        if path.exists():
            if path.is_symlink() or path.read_text(encoding="utf-8") != self.backend.desktop_text(record["exe"]):
                raise AssociationError("桌面条目已被修改，未撤销")
            path.unlink()

    # ------------------------------------------------------------------ 状态
    def status(self, state_path=None):
        path = Path(state_path) if state_path else self.state_path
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
                    "open_with": PROGID in self.backend.read(f"{self.backend.root}\\{extension}\\OpenWithProgids")[2],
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
                ensure_ascii=True,
            )
        )
    elif args.action == "uninstall":
        record = association.uninstall()
        print(
            json.dumps(
                {"action": "uninstall", "restored": bool(record)}, ensure_ascii=True
            )
        )
    else:
        print(json.dumps(association.status(), ensure_ascii=True, indent=2))


if __name__ == "__main__":
    try:
        main()
    except AssociationError as error:
        print(f"关联操作失败：{error}", file=sys.stderr)
        raise SystemExit(1)
