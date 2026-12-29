"""核对文件关联可以登记为候选，也可以完整撤销。

在临时目录与临时注册表根里操作，不触碰用户的真实关联。撤销后必须与登记前
逐项一致：多余的键、值与桌面条目都要消失，用户已有的设置原样保留。
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from association import (
    DESKTOP_ID,
    EXTENSIONS,
    PROGID,
    Association,
    AssociationError,
    WindowsRegistry,
    XdgDesktop,
)

OTHER = "Other.Archive"


def require(ok, message):
    if not ok:
        raise AssertionError(message)


class FakeRegistry:
    """内存里的注册表。没有 Windows 时也能核对登记与还原的逻辑。"""

    def __init__(self, root="HKCU\\Software\\Classes"):
        self.root = root
        self.keys = {}

    def _key(self, path):
        return path.lower()

    def exists(self, path):
        return self._key(path) in self.keys

    def read(self, path):
        key = self._key(path)
        if key not in self.keys:
            return False, None, {}
        default, values = self.keys[key]
        return True, default, dict(values)

    def write(self, path, default=None, values=None):
        key = self._key(path)
        if path.endswith("\\OpenWithProgids"):
            self.keys.setdefault(self._key(path.rsplit("\\",1)[0]), (None, {}))
        old_default, old_values = self.keys.get(key, (None, {}))
        merged = dict(old_values)
        merged.update(values or {})
        self.keys[key] = (default if default is not None else old_default, merged)

    def delete_value(self, path, name):
        key = self._key(path)
        if key not in self.keys:
            return
        default, values = self.keys[key]
        if name == "":
            default = None
        else:
            values.pop(name, None)
        self.keys[key] = (default, values)

    def delete_empty(self, path):
        if self.read(path) == (True, None, {}):
            self.keys.pop(self._key(path), None)


def windows_snapshot(backend):
    state = {}
    for extension in EXTENSIONS:
        exists, default, values = backend.read(f"{backend.root}\\{extension}")
        state[extension] = (exists, default, values.get("OpenWithProgids"))
    state["progid"] = backend.read(f"{backend.root}\\{PROGID}")[0]
    return state


def windows_seed(backend):
    """先放入别人的关联，撤销后必须原样保留。"""
    backend.write(
        f"{backend.root}\\.zip",
        default="Other.App",
        values={"OpenWithProgids": OTHER},
    )
    backend.write(f"{backend.root}\\.7z", values={"OpenWithProgids": OTHER})


def windows_check_installed(backend):
    exists, default, _ = backend.read(f"{backend.root}\\{PROGID}")
    require(exists, "ProgID 键缺失")
    require(default and "Taba" in default, "ProgID 名称缺失")
    require(
        backend.read(f"{backend.root}\\{PROGID}\\shell\\open\\command")[1],
        "打开命令缺失",
    )
    for extension in EXTENSIONS:
        key_exists, key_default, values = backend.read(f"{backend.root}\\{extension}")
        require(key_exists, f"扩展名键缺失 {extension}")
        require(
            PROGID in backend.read(f"{backend.root}\\{extension}\\OpenWithProgids")[2],
            f"候选列表缺少登记 {extension}",
        )
        # 只登记候选，不改默认打开方式。
        if extension == ".zip":
            require(key_default == "Other.App", "默认打开方式被改动")


def windows_check_restored(backend, before):
    for extension in EXTENSIONS:
        exists, default, values = backend.read(f"{backend.root}\\{extension}")
        old_exists, old_default, old_open = before[extension]
        require(exists == old_exists, f"扩展名键状态不符 {extension}")
        require(default == old_default, f"默认打开方式被改动 {extension}")
        require(
            values.get("OpenWithProgids") == old_open,
            f"候选列表未还原 {extension}",
        )
    require(not backend.read(f"{backend.root}\\{PROGID}")[0], "ProgID 键没有删除")


def windows_scenario(backend, exe, state):
    windows_seed(backend)
    before = windows_snapshot(backend)
    association = Association("windows", backend, exe=exe, state=state)
    record = association.install()
    require(record["extensions"], "登记文件缺少旧值")
    windows_check_installed(backend)
    try:
        association.install()
    except AssociationError:
        pass
    else:
        raise AssertionError("重复登记没有被拒绝")
    association.uninstall()
    require(not Path(state).exists(), "登记文件没有删除")
    windows_check_restored(backend, before)


def linux_scenario(backend, exe, state):
    association = Association("linux", backend, exe=exe, state=state)
    association.install()
    require(backend.desktop_path.is_file(), "桌面条目缺失")
    text = backend.desktop_path.read_text(encoding="utf-8")
    require(f'Exec="{exe}" --gui -- %f' in text, "桌面条目没有使用统一入口")
    require("Type=Application" in text, "桌面条目格式不符")
    try:
        association.install()
    except AssociationError:
        pass
    else:
        raise AssertionError("重复登记没有被拒绝")
    by_state = Association("linux", backend, state=state)
    require(by_state.status()["exe"] == str(exe.resolve()), "按登记文件查询失败")
    by_state.uninstall()
    require(not Path(state).exists(), "登记文件没有删除")
    require(not backend.desktop_path.exists(), "桌面条目没有删除")


def linux_refuses_existing(backend, exe, state):
    """桌面条目已经存在时必须拒绝登记，不能覆盖用户的文件。"""
    backend.desktop_path.parent.mkdir(parents=True, exist_ok=True)
    backend.desktop_path.write_text("[Desktop Entry]\nName=别的程序\n", encoding="utf-8")
    try:
        Association("linux", backend, exe=exe, state=state).install()
    except AssociationError:
        pass
    else:
        raise AssertionError("覆盖已有桌面条目没有被拒绝")
    require(
        backend.desktop_path.read_text(encoding="utf-8") == "[Desktop Entry]\nName=别的程序\n",
        "已有桌面条目被改动",
    )
    backend.desktop_path.unlink()


def main():
    with tempfile.TemporaryDirectory(prefix="taba-assoc-") as temp:
        root = Path(temp)
        root = root / "中文 空格"
        root.mkdir()
        exe = root / ("taba.exe" if sys.platform == "win32" else "taba")
        exe.write_bytes(b"stub")
        state = root / "taba.association.json"
        if sys.platform == "win32":
            import uuid

            registry_root = f"HKCU\\Software\\TabaAssociationTest\\{uuid.uuid4().hex}"
            backend = WindowsRegistry(registry_root)
            try:
                windows_scenario(backend, exe, state)
            finally:
                _remove_tree(registry_root)
        else:
            backend = XdgDesktop(root / "share")
            linux_scenario(backend, exe, state)
            linux_refuses_existing(backend, exe, state)
        # 注册表逻辑在没有 Windows 时也要能核对。
        windows_scenario(FakeRegistry(), exe, state)
        print(
            json.dumps(
                {
                    "platform": sys.platform,
                    "install": "ok",
                    "uninstall": "restored",
                    "default_handler": "untouched",
                },
                ensure_ascii=False,
            )
        )


def _remove_tree(root):
    """删除测试用注册表根，只处理本脚本自己建的键。"""
    import winreg

    parts = [p for p in root.split("\\") if p][1:]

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


if __name__ == "__main__":
    main()
