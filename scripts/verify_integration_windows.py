"""Verify a portable Windows build using private HKCU test keys and local state.

Pass taba.exe as the only argument and keep its real taba_explorer.dll beside it.
Error responses are diagnosed from stdout JSON with null data for exits 2 and 3.
The legacy migration test needs association.py beside this script.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import uuid
import winreg
from pathlib import Path


TEST_BASE = r"Software\TabaIntegrationTest"
PROGID = "Taba.Archive"
EXTENSIONS = (
    ".zip",
    ".7z",
    ".rar",
    ".rar5",
    ".tar",
    ".gz",
    ".bz2",
    ".xz",
    ".zst",
    ".tgz",
    ".tbz2",
    ".txz",
    ".tzst",
    ".cab",
    ".iso",
    ".wim",
    ".lzh",
    ".arj",
    ".cpio",
    ".deb",
    ".rpm",
)
LEGACY_EXTENSIONS = (".zip", ".7z", ".rar", ".rar5")
ACTIONS = (
    "open",
    "extract-here",
    "extract-named",
    "extract",
    "add",
    "quick-add",
)
DIRECTORY_ACTIONS = ("open", "add", "quick-add")
CLASS_IDS = {
    "open": "{B749B42A-5E11-44E9-A2C1-E75AA4490D01}",
    "extract-here": "{B749B42A-5E11-44E9-A2C1-E75AA4490D02}",
    "extract-named": "{B749B42A-5E11-44E9-A2C1-E75AA4490D03}",
    "extract": "{B749B42A-5E11-44E9-A2C1-E75AA4490D04}",
    "add": "{B749B42A-5E11-44E9-A2C1-E75AA4490D05}",
    "quick-add": "{B749B42A-5E11-44E9-A2C1-E75AA4490D06}",
}


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def require_private_path(path: str) -> None:
    prefix = TEST_BASE + "\\"
    require(path.startswith(prefix), f"refusing a non-test registry path {path!r}")
    test_id = path[len(prefix):].split("\\", 1)[0]
    require(
        len(test_id) == 32 and all(character in "0123456789abcdef" for character in test_id),
        f"refusing an invalid private registry path {path!r}",
    )
    require(
        all(component and component not in (".", "..") for component in path.split("\\")),
        f"refusing a malformed registry path {path!r}",
    )


def normalize_path(value: object) -> str:
    text = os.path.normpath(str(value))
    if text.startswith("\\\\?\\"):
        text = text[4:]
    return os.path.normcase(text)


def same_path(left: object, right: object) -> bool:
    return normalize_path(left) == normalize_path(right)


def registry_value(path: str, name: str = "") -> tuple[object, int] | None:
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path, 0, winreg.KEY_QUERY_VALUE) as key:
            return winreg.QueryValueEx(key, name)
    except FileNotFoundError:
        return None


def registry_string(path: str, name: str, message: str) -> str:
    value = registry_value(path, name)
    require(value is not None, f"missing {message}")
    require(
        value[1] == winreg.REG_SZ and isinstance(value[0], str),
        f"wrong registry type for {message}",
    )
    return value[0]


def registry_key_exists(path: str) -> bool:
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path, 0, winreg.KEY_READ):
            return True
    except FileNotFoundError:
        return False


def set_registry_value(path: str, name: str, value: str, kind: int = winreg.REG_SZ) -> None:
    require_private_path(path)
    with winreg.CreateKeyEx(
        winreg.HKEY_CURRENT_USER,
        path,
        0,
        winreg.KEY_SET_VALUE | winreg.KEY_CREATE_SUB_KEY,
    ) as key:
        winreg.SetValueEx(key, name, 0, kind, value)


def delete_registry_value(path: str, name: str) -> None:
    require_private_path(path)
    try:
        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER, path, 0, winreg.KEY_SET_VALUE
        ) as key:
            winreg.DeleteValue(key, name)
    except FileNotFoundError:
        pass


def delete_tree(path: str) -> None:
    """Delete a private test subtree after closing every registry handle."""
    require_private_path(path)
    try:
        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            path,
            0,
            winreg.KEY_ENUMERATE_SUB_KEYS | winreg.KEY_QUERY_VALUE | winreg.KEY_SET_VALUE,
        ) as key:
            children: list[str] = []
            index = 0
            while True:
                try:
                    children.append(winreg.EnumKey(key, index))
                    index += 1
                except OSError:
                    break
            values: list[str] = []
            index = 0
            while True:
                try:
                    name, _, _ = winreg.EnumValue(key, index)
                    values.append(name)
                    index += 1
                except OSError:
                    break
            for name in values:
                try:
                    winreg.DeleteValue(key, name)
                except FileNotFoundError:
                    pass
    except FileNotFoundError:
        return
    for child in children:
        delete_tree(path + "\\" + child)
    try:
        winreg.DeleteKey(winreg.HKEY_CURRENT_USER, path)
    except FileNotFoundError:
        pass


def cli(
    exe: Path,
    environment: dict[str, str],
    arguments: list[str],
    expected_code: int = 0,
    allowed_errors: set[str] | None = None,
) -> dict[str, object]:
    completed = subprocess.run(
        [str(exe), "integration", *arguments, "--json"],
        env=environment,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="strict",
        check=False,
        timeout=30,
    )
    require(
        completed.returncode == expected_code,
        f"integration {' '.join(arguments)} returned {completed.returncode}, "
        f"expected {expected_code}; stdout={completed.stdout.strip()!r}; "
        f"stderr={completed.stderr.strip()!r}",
    )
    stdout = completed.stdout.strip()
    require(bool(stdout), "integration produced no stdout diagnostic")
    try:
        envelope = json.loads(stdout)
    except ValueError as error:
        raise AssertionError(
            f"integration returned invalid JSON: {error}; stdout={stdout!r}"
        ) from error
    require(isinstance(envelope, dict), "JSON output is not an object")
    require(envelope.get("schema_version") == 1, "unexpected JSON schema_version")
    require(envelope.get("command") == "integration", "unexpected JSON command")
    require("data" in envelope and "error" in envelope, "JSON output lacks data/error")
    status = envelope.get("status")
    data = envelope.get("data")
    error = envelope.get("error")
    if expected_code == 0:
        require(status == "ok", f"expected ok status, got {status!r}")
        require(isinstance(data, dict), "successful JSON output has no object data")
        require(error is None, f"successful JSON output has error: {error!r}")
        return data
    if expected_code == 4:
        require(status == "partial", f"expected partial status, got {status!r}")
        require(isinstance(data, dict), "partial JSON output has no object data")
        require(error is None, f"partial JSON output has error: {error!r}")
        return data
    require(status == "error", f"expected error status for exit {expected_code}, got {status!r}")
    require(data is None, f"exit {expected_code} must have null data, got {data!r}")
    require(isinstance(error, dict), "error JSON output has no error object")
    code = error.get("code")
    require(isinstance(code, str) and bool(code), "error JSON output has no error.code")
    if allowed_errors is not None:
        require(
            code in allowed_errors,
            f"expected error.code in {sorted(allowed_errors)}, got {code!r}",
        )
    elif expected_code == 2:
        require(code == "invalid_option", f"usage error code is {code!r}")
    elif expected_code == 3:
        require(code in ("changed", "conflict"), f"exit 3 error code is {code!r}")
    message = error.get("message")
    require(
        isinstance(message, str) and bool(message.strip()),
        "stdout error diagnostic has no message",
    )
    return error


def foreign_items(data: dict[str, object]) -> list[str]:
    value = data.get("foreign")
    require(isinstance(value, list), "JSON data has no foreign list")
    require(all(isinstance(item, str) for item in value), "foreign contains non-string item")
    return value


def new_test_id(roots: list[str]) -> str:
    test_id = uuid.uuid4().hex
    roots.append(f"{TEST_BASE}\\{test_id}")
    return test_id


def classes_root(test_id: str) -> str:
    return f"{TEST_BASE}\\{test_id}\\Classes"


def make_env(scratch: Path, test_id: str, label: str) -> dict[str, str]:
    home = scratch / f"隔离环境 {label}"
    local = home / "Local"
    roaming = home / "Roaming"
    profile = home / "用户目录"
    data = home / "data"
    config = home / "config"
    cache = home / "cache"
    runtime = home / "runtime"
    for directory in (local, roaming, profile, data, config, cache, runtime):
        directory.mkdir(parents=True, exist_ok=True)
    environment = os.environ.copy()
    environment.update(
        {
            "TABA_INTEGRATION_TEST_ID": test_id,
            "LOCALAPPDATA": str(local),
            "APPDATA": str(roaming),
            "USERPROFILE": str(profile),
            "HOME": str(profile),
            "XDG_DATA_HOME": str(data),
            "XDG_CONFIG_HOME": str(config),
            "XDG_CACHE_HOME": str(cache),
            "XDG_RUNTIME_DIR": str(runtime),
            "LC_ALL": "zh_CN.UTF-8",
            "LANG": "zh_CN.UTF-8",
        }
    )
    return environment


def copy_program(source_exe: Path, destination: Path) -> Path:
    destination.mkdir(parents=True, exist_ok=True)
    program = destination / "taba.exe"
    shutil.copy2(source_exe, program)
    shutil.copy2(source_exe.with_name("taba_explorer.dll"), destination / "taba_explorer.dll")
    return program


def verify_selection(
    data: dict[str, object], extensions: set[str], actions: set[str]
) -> None:
    selection = data.get("selection")
    require(isinstance(selection, dict), "JSON data has no selection object")
    actual_extensions = selection.get("extensions")
    actual_actions = selection.get("actions")
    require(
        isinstance(actual_extensions, list)
        and set(actual_extensions) == set(extensions),
        f"wrong selected extensions: {actual_extensions!r}",
    )
    require(
        isinstance(actual_actions, list) and set(actual_actions) == set(actions),
        f"wrong selected actions: {actual_actions!r}",
    )


def verify_progid(classes: str, exe: Path) -> None:
    progid = classes + "\\" + PROGID
    require(
        registry_string(progid, "", "ProgID label") == "Taba 压缩包管理器",
        "ProgID label differs from legacy behavior",
    )
    icon = registry_string(progid + r"\DefaultIcon", "", "DefaultIcon")
    require(icon.startswith('"') and icon.endswith('",0'), "DefaultIcon is not quoted")
    require(same_path(icon[1:-3], exe), "DefaultIcon points to the wrong executable")
    command = registry_string(progid + r"\shell\open\command", "", "open command")
    suffix = '" --gui -- "%1"'
    require(
        command.startswith('"') and command.endswith(suffix),
        "association open command differs from the expected form",
    )
    require(same_path(command[1:-len(suffix)], exe), "open command points to the wrong executable")
    require(
        registry_value(progid + r"\shell\open", "ExplorerCommandHandler") is None,
        "ProgID open unexpectedly contains an Explorer menu handler",
    )
    require(
        registry_value(progid + r"\shell\open", "MultiSelectModel") is None,
        "ProgID open unexpectedly contains a classic menu model",
    )


def verify_candidate(classes: str, extension: str, present: bool) -> None:
    value = registry_value(classes + "\\" + extension + r"\OpenWithProgids", PROGID)
    if present:
        require(
            value == ("", winreg.REG_SZ),
            f"missing OpenWithProgids candidate for {extension}",
        )
    else:
        require(value is None, f"unselected candidate retained for {extension}")


def verify_menu(
    classes: str,
    action: str,
    dll: Path,
    require_non_ascii: bool = False,
) -> None:
    scopes = ("*", "Directory") if action in DIRECTORY_ACTIONS else ("*",)
    for scope in scopes:
        verb = f"{classes}\\{scope}\\shell\\Taba.{action}"
        require(
            registry_value(verb, "ExplorerCommandHandler")
            == (CLASS_IDS[action], winreg.REG_SZ),
            f"wrong ExplorerCommandHandler for {scope} {action}",
        )
        require(
            registry_value(verb, "MultiSelectModel") == ("Player", winreg.REG_SZ),
            f"wrong MultiSelectModel for {scope} {action}",
        )
        label = registry_string(verb, "MUIVerb", f"{scope} {action} label")
        require(bool(label.strip()), f"empty menu label for {scope} {action}")
        if require_non_ascii:
            require(
                any(ord(character) > 127 for character in label),
                f"menu label is not localized for {scope} {action}",
            )
    if action not in DIRECTORY_ACTIONS:
        require(
            not registry_key_exists(f"{classes}\\Directory\\shell\\Taba.{action}"),
            f"Directory menu was registered for {action}",
        )
    class_key = f"{classes}\\CLSID\\{CLASS_IDS[action]}\\InprocServer32"
    dll_value = registry_value(class_key)
    require(
        dll_value is not None
        and dll_value[1] == winreg.REG_SZ
        and isinstance(dll_value[0], str),
        f"missing InprocServer32 for {action}",
    )
    require(same_path(dll_value[0], dll), f"wrong Explorer DLL for {action}")
    require(
        registry_value(class_key, "ThreadingModel") == ("Apartment", winreg.REG_SZ),
        f"wrong threading model for {action}",
    )
    require(
        registry_value(
            f"{classes}\\{PROGID}\\shell\\Taba.{action}", "ExplorerCommandHandler"
        )
        is None,
        f"menu was registered under the ProgID for {action}",
    )
    require(
        registry_value(f"{classes}\\{PROGID}\\shell\\{action}", "ExplorerCommandHandler")
        is None,
        f"ProgID shell\\{action} contains an Explorer handler",
    )


def verify_absent_menu(classes: str, action: str) -> None:
    for scope in ("*", "Directory"):
        require(
            registry_value(
                f"{classes}\\{scope}\\shell\\Taba.{action}", "ExplorerCommandHandler"
            )
            is None,
            f"unselected menu retained for {scope} {action}",
        )
    require(
        not registry_key_exists(f"{classes}\\CLSID\\{CLASS_IDS[action]}"),
        f"unselected CLSID retained for {action}",
    )


def verify_invalid_test_ids(source: Path, scratch: Path, roots: list[str]) -> None:
    invalid_ids = [
        "",
        "A" * 32,
        "a" * 31,
        "a" * 33,
        "g" * 32,
        "0" * 31 + "G",
        " " + "a" * 31,
    ]
    for index, invalid in enumerate(invalid_ids):
        environment = make_env(scratch, "invalid", f"invalid-{index}")
        environment["TABA_INTEGRATION_TEST_ID"] = invalid
        error = cli(source, environment, ["status"], 3, {"changed"})
        require(bool(str(error.get("message", "")).strip()), "invalid test id has no diagnostic")
        if invalid:
            require(
                not registry_key_exists(f"{TEST_BASE}\\{invalid}"),
                f"invalid test id created a registry key: {invalid!r}",
            )


def verify_all_selection(source: Path, scratch: Path, roots: list[str]) -> None:
    test_id = new_test_id(roots)
    environment = make_env(scratch, test_id, "all")
    program = copy_program(source, scratch / "全部动作 程序" / "Taba 中文")
    dll = program.with_name("taba_explorer.dll")
    classes = classes_root(test_id)

    data = cli(program, environment, ["install"])
    require(
        data.get("installed") is True
        and data.get("registered") is True
        and data.get("legacy") is False
        and data.get("moved") is False
        and data.get("outdated") is False,
        f"full installation did not report an installed state: {data!r}",
    )
    require(data.get("foreign") == [] and data.get("missing") == [], "unexpected full state lists")
    require(isinstance(data.get("changed"), int) and data["changed"] > 0, "full install made no changes")
    verify_selection(data, set(EXTENSIONS), set(ACTIONS))
    verify_progid(classes, program)
    for extension in EXTENSIONS:
        verify_candidate(classes, extension, True)
    for action in ACTIONS:
        verify_menu(classes, action, dll, require_non_ascii=True)
    for action in ("extract-here", "extract-named", "extract"):
        require(
            not registry_key_exists(f"{classes}\\Directory\\shell\\Taba.{action}"),
            f"Directory menu was created for {action}",
        )

    uninstall = cli(program, environment, ["uninstall"])
    require(
        uninstall.get("installed") is False
        and uninstall.get("registered") is False
        and uninstall.get("foreign") == [],
        f"full uninstall did not remove registration: {uninstall!r}",
    )
    require(
        isinstance(uninstall.get("changed"), int) and uninstall["changed"] > 0,
        "full uninstall made no changes",
    )
    for extension in EXTENSIONS:
        require(
            not registry_key_exists(f"{classes}\\{extension}"),
            f"uninstall left extension key {extension}",
        )
    for action in ACTIONS:
        verify_absent_menu(classes, action)
    require(not registry_key_exists(classes + "\\" + PROGID), "uninstall left the ProgID")
    require(not registry_key_exists(classes), "uninstall left the private Classes root")
    require(not registry_key_exists(f"{TEST_BASE}\\{test_id}"), "uninstall left the test anchor")

    again = cli(program, environment, ["uninstall"])
    require(again.get("changed") == 0 and again.get("installed") is False, "second uninstall changed state")


def verify_main_selection(source: Path, scratch: Path, roots: list[str]) -> None:
    test_id = new_test_id(roots)
    environment = make_env(scratch, test_id, "main")
    program = copy_program(source, scratch / "主场景 程序" / "Taba 中文")
    dll = program.with_name("taba_explorer.dll")
    classes = classes_root(test_id)

    initial = cli(program, environment, ["status"])
    require(
        initial.get("installed") is False
        and initial.get("registered") is False
        and initial.get("foreign") == []
        and initial.get("missing") == [],
        f"initial status is not empty: {initial!r}",
    )
    verify_selection(initial, set(), set())
    require(not registry_key_exists(classes), "status created the isolated registry root")

    for operation in ("install", "repair"):
        cli(
            program,
            environment,
            [operation, "--extensions", "none", "--menus", "none"],
            2,
            {"invalid_option"},
        )
    require(not registry_key_exists(classes), "empty selection changed the registry")

    set_registry_value(classes + r"\.zip", "", "Other.Archive")
    set_registry_value(classes + r"\.zip", "Content Type", "application/zip")
    set_registry_value(classes + r"\.zip\OpenWithProgids", "Other.Archive", "")
    set_registry_value(classes + r"\.7z", "", "Other.SevenZip")
    set_registry_value(classes + r"\*\shell\Other", "", "Other")
    set_registry_value(classes + r"\Directory\shell\Other", "", "Other")

    installed = cli(
        program,
        environment,
        ["install", "--extensions", ".zip,.7z", "--menus", "open,extract-here"],
    )
    require(
        installed.get("installed") is True
        and installed.get("registered") is True
        and installed.get("foreign") == []
        and installed.get("missing") == [],
        f"selection install failed: {installed!r}",
    )
    require(
        isinstance(installed.get("changed"), int) and installed["changed"] > 0,
        "selection install made no changes",
    )
    verify_selection(installed, {".zip", ".7z"}, {"open", "extract-here"})
    verify_progid(classes, program)
    verify_candidate(classes, ".zip", True)
    verify_candidate(classes, ".7z", True)
    verify_candidate(classes, ".rar", False)
    verify_candidate(classes, ".tar", False)
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "install changed an existing default handler",
    )
    require(
        registry_value(classes + r"\.zip", "Content Type")
        == ("application/zip", winreg.REG_SZ),
        "install changed an existing extension value",
    )
    require(
        registry_value(classes + r"\.zip\OpenWithProgids", "Other.Archive")
        == ("", winreg.REG_SZ),
        "install changed another program's candidate",
    )
    require(
        registry_value(classes + r"\.7z") == ("Other.SevenZip", winreg.REG_SZ),
        "install changed the .7z default handler",
    )
    require(
        registry_value(classes + r"\*\shell\Other") == ("Other", winreg.REG_SZ),
        "install changed another file menu",
    )
    require(
        registry_value(classes + r"\Directory\shell\Other") == ("Other", winreg.REG_SZ),
        "install changed another directory menu",
    )
    verify_menu(classes, "open", dll, require_non_ascii=True)
    verify_menu(classes, "extract-here", dll, require_non_ascii=True)
    for action in ("extract-named", "extract", "add", "quick-add"):
        verify_absent_menu(classes, action)

    status = cli(program, environment, ["status"])
    require(
        status.get("installed") is True
        and status.get("registered") is True
        and status.get("foreign") == []
        and status.get("missing") == []
        and status.get("changed") == 0,
        f"status after install is wrong: {status!r}",
    )
    same = cli(
        program,
        environment,
        ["install", "--extensions", ".zip,.7z", "--menus", "open,extract-here"],
    )
    require(same.get("changed") == 0 and same.get("installed") is True, "install is not idempotent")

    no_association = cli(
        program,
        environment,
        ["repair", "--extensions", "none", "--menus", "extract-named,quick-add"],
    )
    require(no_association.get("installed") is True, "menu-only repair failed")
    require(
        not registry_key_exists(classes + "\\" + PROGID),
        "empty association selection left the ProgID or open command",
    )
    verify_candidate(classes, ".zip", False)
    verify_candidate(classes, ".7z", False)
    require(
        registry_value(classes + r"\.zip\OpenWithProgids", "Other.Archive")
        == ("", winreg.REG_SZ),
        "empty association selection removed another candidate",
    )
    require(
        not registry_key_exists(classes + r"\.7z\OpenWithProgids"),
        "unused self-created .7z candidate key was not pruned",
    )
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "empty association selection changed the .zip default",
    )
    verify_menu(classes, "extract-named", dll, require_non_ascii=True)
    verify_menu(classes, "quick-add", dll, require_non_ascii=True)
    verify_absent_menu(classes, "open")
    verify_absent_menu(classes, "extract-here")
    require(
        registry_value(classes + r"\*\shell\Other") == ("Other", winreg.REG_SZ),
        "menu replacement removed another file menu",
    )
    require(
        registry_value(classes + r"\Directory\shell\Other") == ("Other", winreg.REG_SZ),
        "menu replacement removed another directory menu",
    )

    association_only = cli(
        program,
        environment,
        ["repair", "--extensions", ".zip", "--menus", "none"],
    )
    require(association_only.get("installed") is True, "association-only repair failed")
    verify_progid(classes, program)
    verify_candidate(classes, ".zip", True)
    verify_candidate(classes, ".7z", False)
    for action in ACTIONS:
        verify_absent_menu(classes, action)
    require(
        not registry_key_exists(classes + r"\CLSID"),
        "unused self-created CLSID parent was not pruned",
    )
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "association-only repair changed the .zip default",
    )

    selected = cli(
        program,
        environment,
        [
            "install",
            "--extensions",
            ".zip,.7z",
            "--menus",
            "open,extract-here,add,quick-add",
        ],
    )
    require(selected.get("installed") is True, "multi-action install failed")
    for action in ("open", "extract-here", "add", "quick-add"):
        verify_menu(classes, action, dll, require_non_ascii=True)
    verify_absent_menu(classes, "extract-named")
    verify_absent_menu(classes, "extract")

    delete_registry_value(classes + r"\*\shell\Taba.quick-add", "MultiSelectModel")
    missing_status = cli(program, environment, ["status"])
    missing_id = r"*\shell\Taba.quick-add\MultiSelectModel"
    require(
        missing_status.get("installed") is False
        and missing_status.get("foreign") == []
        and missing_id in missing_status.get("missing", []),
        f"missing item was not reported: {missing_status!r}",
    )
    repaired = cli(
        program,
        environment,
        [
            "repair",
            "--extensions",
            ".zip,.7z",
            "--menus",
            "open,extract-here,add,quick-add",
        ],
    )
    require(
        repaired.get("installed") is True
        and repaired.get("changed") == 1
        and repaired.get("missing") == []
        and repaired.get("foreign") == [],
        f"single-item repair was wrong: {repaired!r}",
    )
    require(
        registry_value(classes + r"\*\shell\Taba.quick-add", "MultiSelectModel")
        == ("Player", winreg.REG_SZ),
        "repair did not restore the missing owned value",
    )

    foreign_id = r"*\shell\Taba.quick-add\MUIVerb"
    foreign_label = "第三方接管菜单"
    set_registry_value(classes + r"\*\shell\Taba.quick-add", "MUIVerb", foreign_label)
    foreign_status = cli(program, environment, ["status"])
    require(
        foreign_status.get("installed") is False
        and foreign_id in foreign_items(foreign_status),
        f"foreign menu item was not reported: {foreign_status!r}",
    )
    conflict = cli(
        program,
        environment,
        [
            "repair",
            "--extensions",
            ".zip,.7z",
            "--menus",
            "open,extract-here,add,quick-add",
        ],
        3,
        {"conflict"},
    )
    require(bool(str(conflict.get("message", "")).strip()), "conflict has no stdout diagnostic")
    require(
        registry_value(classes + r"\*\shell\Taba.quick-add", "MUIVerb")
        == (foreign_label, winreg.REG_SZ),
        "repair overwrote a foreign menu value",
    )
    require(
        registry_value(classes + r"\*\shell\Taba.quick-add", "MultiSelectModel")
        == ("Player", winreg.REG_SZ),
        "repair changed other values while rejecting a conflict",
    )

    partial = cli(program, environment, ["uninstall"], 4)
    require(
        foreign_id in foreign_items(partial),
        f"partial uninstall omitted the retained foreign item: {partial!r}",
    )
    require(
        partial.get("installed") is False and partial.get("registered") is False,
        "partial uninstall retained a registration target",
    )
    require(
        registry_value(classes + r"\*\shell\Taba.quick-add", "MUIVerb")
        == (foreign_label, winreg.REG_SZ),
        "partial uninstall removed the foreign value",
    )
    require(
        not registry_key_exists(classes + "\\" + PROGID),
        "partial uninstall left the ProgID",
    )
    verify_candidate(classes, ".zip", False)
    verify_candidate(classes, ".7z", False)
    require(
        registry_value(classes + r"\.zip\OpenWithProgids", "Other.Archive")
        == ("", winreg.REG_SZ),
        "partial uninstall removed another candidate",
    )
    require(
        not registry_key_exists(classes + r"\.7z\OpenWithProgids"),
        "partial uninstall left an empty self-created candidate key",
    )
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "partial uninstall changed the .zip default",
    )
    require(
        registry_value(classes + r"\.zip", "Content Type")
        == ("application/zip", winreg.REG_SZ),
        "partial uninstall changed an existing extension value",
    )
    require(
        registry_value(classes + r"\.7z") == ("Other.SevenZip", winreg.REG_SZ),
        "partial uninstall changed the .7z default",
    )
    require(
        registry_value(classes + r"\*\shell\Other") == ("Other", winreg.REG_SZ),
        "partial uninstall removed another file menu",
    )
    require(
        registry_value(classes + r"\Directory\shell\Other") == ("Other", winreg.REG_SZ),
        "partial uninstall removed another directory menu",
    )
    for action in ACTIONS:
        verify_absent_menu(classes, action)
    require(
        not registry_key_exists(classes + r"\CLSID"),
        "partial uninstall left an empty self-created CLSID parent",
    )

    after = cli(program, environment, ["status"])
    require(
        after.get("foreign") == []
        and after.get("installed") is False
        and after.get("registered") is False,
        f"status still tracks an old foreign item: {after!r}",
    )
    require(
        registry_value(classes + r"\*\shell\Taba.quick-add", "MUIVerb")
        == (foreign_label, winreg.REG_SZ),
        "subsequent status removed the preserved foreign value",
    )
    second = cli(program, environment, ["uninstall"])
    require(second.get("changed") == 0, "second uninstall changed retained foreign items")


def verify_candidate_takeover(source: Path, scratch: Path, roots: list[str]) -> None:
    test_id = new_test_id(roots)
    environment = make_env(scratch, test_id, "candidate")
    program = copy_program(source, scratch / "候选 接管" / "Taba 中文")
    classes = classes_root(test_id)

    cli(program, environment, ["install", "--extensions", ".zip", "--menus", "none"])
    verify_progid(classes, program)
    verify_candidate(classes, ".zip", True)
    foreign_id = r".zip\OpenWithProgids\Taba.Archive"
    set_registry_value(classes + r"\.zip\OpenWithProgids", PROGID, "Other.Candidate")
    status = cli(program, environment, ["status"])
    require(
        foreign_id in foreign_items(status) and status.get("installed") is False,
        f"candidate takeover was not reported: {status!r}",
    )
    for operation in ("install", "repair"):
        cli(
            program,
            environment,
            [operation, "--extensions", ".zip", "--menus", "none"],
            3,
            {"conflict"},
        )
        require(
            registry_value(classes + r"\.zip\OpenWithProgids", PROGID)
            == ("Other.Candidate", winreg.REG_SZ),
            f"{operation} overwrote a foreign candidate",
        )
    partial = cli(program, environment, ["uninstall"], 4)
    require(
        foreign_id in foreign_items(partial),
        f"partial uninstall omitted the foreign candidate: {partial!r}",
    )
    require(
        registry_value(classes + r"\.zip\OpenWithProgids", PROGID)
        == ("Other.Candidate", winreg.REG_SZ),
        "partial uninstall removed the foreign candidate",
    )
    require(not registry_key_exists(classes + "\\" + PROGID), "uninstall left the ProgID")
    after = cli(program, environment, ["status"])
    require(after.get("foreign") == [] and after.get("installed") is False, "status retained old foreign item")


def verify_move(source: Path, scratch: Path, roots: list[str]) -> None:
    test_id = new_test_id(roots)
    environment = make_env(scratch, test_id, "move")
    classes = classes_root(test_id)
    first = copy_program(source, scratch / "移动 前 程序" / "Taba 中文")
    first_dll = first.with_name("taba_explorer.dll")
    set_registry_value(classes + r"\.zip", "", "Other.Archive")
    set_registry_value(classes + r"\.zip\OpenWithProgids", "Other.Archive", "")

    installed = cli(
        first,
        environment,
        [
            "install",
            "--extensions",
            ".zip,.7z",
            "--menus",
            "open,add,quick-add",
        ],
    )
    require(installed.get("installed") is True, "install before move failed")
    verify_menu(classes, "open", first_dll, require_non_ascii=True)
    verify_menu(classes, "add", first_dll, require_non_ascii=True)
    verify_menu(classes, "quick-add", first_dll, require_non_ascii=True)

    second = copy_program(source, scratch / "移动 后 100%" / "新 Taba 目录")
    second_dll = second.with_name("taba_explorer.dll")
    moved = cli(second, environment, ["status"])
    require(
        moved.get("moved") is True
        and moved.get("outdated") is True
        and moved.get("installed") is False
        and moved.get("registered") is True
        and moved.get("foreign") == []
        and moved.get("missing") == [],
        f"moved status is wrong: {moved!r}",
    )
    verify_selection(moved, {".zip", ".7z"}, {"open", "add", "quick-add"})
    repaired = cli(second, environment, ["repair"])
    require(
        repaired.get("moved") is False
        and repaired.get("outdated") is False
        and repaired.get("installed") is True
        and repaired.get("foreign") == [],
        f"repair after move failed: {repaired!r}",
    )
    require(
        isinstance(repaired.get("changed"), int) and repaired["changed"] > 0,
        "repair after move made no changes",
    )
    verify_progid(classes, second)
    for action in ("open", "add", "quick-add"):
        verify_menu(classes, action, second_dll, require_non_ascii=True)
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "move repair changed an existing default handler",
    )
    require(
        registry_value(classes + r"\.zip\OpenWithProgids", "Other.Archive")
        == ("", winreg.REG_SZ),
        "move repair changed another candidate",
    )


def verify_legacy_migration(source: Path, scratch: Path, roots: list[str]) -> None:
    test_id = new_test_id(roots)
    environment = make_env(scratch, test_id, "legacy")
    classes = classes_root(test_id)
    legacy_dir = scratch / "旧版 程序 目录"
    legacy_program = copy_program(source, legacy_dir)
    legacy_state = legacy_program.with_name("taba.association.json")
    v2_state = Path(environment["LOCALAPPDATA"]) / "taba" / "integration.json"

    set_registry_value(classes + r"\.zip", "", "Other.Archive")
    set_registry_value(classes + r"\.7z\OpenWithProgids", "Other.SevenZip", "")

    script = Path(__file__).with_name("association.py").resolve()
    require(script.is_file(), "legacy association.py is missing beside this verifier")
    legacy_root = "HKCU\\" + classes
    completed = subprocess.run(
        [
            sys.executable,
            str(script),
            "install",
            "--exe",
            str(legacy_program),
            "--root",
            legacy_root,
            "--state",
            str(legacy_state),
        ],
        env=environment,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
        timeout=30,
    )
    require(
        completed.returncode == 0,
        f"legacy install failed: stdout={completed.stdout.strip()!r}; "
        f"stderr={completed.stderr.strip()!r}",
    )
    legacy_output = json.loads(completed.stdout)
    require(legacy_output.get("platform") == "windows", "legacy install reported another platform")
    require(same_path(legacy_output.get("exe"), legacy_program), "legacy install reported wrong exe")
    require(legacy_state.is_file(), "legacy state was not written beside the synthetic exe")
    record = json.loads(legacy_state.read_text(encoding="utf-8"))
    require(
        record.get("version") == 1 and record.get("platform") == "windows",
        "legacy state is not version 1 for Windows",
    )
    require(same_path(record.get("exe"), legacy_program), "legacy state points to the wrong exe")
    expected_flags = {
        ".zip": (True, False),
        ".7z": (True, True),
        ".rar": (False, False),
        ".rar5": (False, False),
    }
    for extension, (existed, candidates) in expected_flags.items():
        item = record.get("extensions", {}).get(extension)
        require(isinstance(item, dict), f"legacy state omitted {extension}")
        require(
            item.get("existed") is existed and item.get("candidates") is candidates,
            f"legacy state flags differ for {extension}: {item!r}",
        )

    verify_progid(classes, legacy_program)
    for extension in LEGACY_EXTENSIONS:
        verify_candidate(classes, extension, True)
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "legacy install changed the .zip default",
    )
    require(
        registry_value(classes + r"\.7z\OpenWithProgids", "Other.SevenZip")
        == ("", winreg.REG_SZ),
        "legacy install removed another candidate",
    )
    for action in ACTIONS:
        verify_absent_menu(classes, action)

    legacy_status_run = subprocess.run(
        [
            sys.executable,
            str(script),
            "status",
            "--exe",
            str(legacy_program),
            "--root",
            legacy_root,
            "--state",
            str(legacy_state),
        ],
        env=environment,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
        timeout=30,
    )
    require(
        legacy_status_run.returncode == 0,
        f"legacy status failed: {legacy_status_run.stdout.strip()!r} "
        f"{legacy_status_run.stderr.strip()!r}",
    )
    legacy_status = json.loads(legacy_status_run.stdout)
    require(legacy_status.get("installed") is True, "legacy status did not report installed")
    require(
        legacy_status.get("detail", {}).get(".zip", {}).get("default") == "Other.Archive",
        "legacy status saw the wrong .zip default",
    )
    require(
        legacy_status.get("detail", {}).get(".7z", {}).get("open_with") is True,
        "legacy status did not see its own .7z candidate",
    )

    command_path = classes + r"\Taba.Archive\shell\open\command"
    original_command = f'"{legacy_program}" --gui -- "%1"'
    require(
        registry_value(command_path) == (original_command, winreg.REG_SZ),
        "legacy open command differs from scripts/association.py",
    )
    set_registry_value(command_path, "", original_command + " # changed")
    error = cli(legacy_program, environment, ["status"], 3, {"changed"})
    require(bool(str(error.get("message", "")).strip()), "legacy change has no stdout diagnostic")
    require(not v2_state.exists(), "failed legacy detection wrote a v2 state")
    require(
        registry_value(command_path) == (original_command + " # changed", winreg.REG_SZ),
        "legacy detection overwrote a changed value",
    )
    set_registry_value(command_path, "", original_command)

    moved_dir = scratch / "迁移 后 100% 目录" / "Taba 新版"
    moved_program = copy_program(source, moved_dir)
    moved_state = moved_dir / "taba.association.json"
    shutil.copy2(legacy_state, moved_state)
    moved_dll = moved_program.with_name("taba_explorer.dll")

    status = cli(moved_program, environment, ["status"])
    require(
        status.get("legacy") is True
        and status.get("moved") is True
        and status.get("registered") is True
        and status.get("installed") is False
        and status.get("foreign") == []
        and status.get("missing") == [],
        f"moved legacy status is wrong: {status!r}",
    )
    verify_selection(status, set(LEGACY_EXTENSIONS), set())
    require(not v2_state.exists(), "legacy status wrote a v2 state before repair")

    repaired = cli(moved_program, environment, ["repair"])
    require(
        repaired.get("legacy") is False
        and repaired.get("moved") is False
        and repaired.get("installed") is True
        and repaired.get("registered") is True
        and repaired.get("foreign") == []
        and repaired.get("missing") == [],
        f"legacy migration repair failed: {repaired!r}",
    )
    require(
        isinstance(repaired.get("changed"), int) and repaired["changed"] > 0,
        "legacy migration repair made no changes",
    )
    verify_progid(classes, moved_program)
    for extension in LEGACY_EXTENSIONS:
        verify_candidate(classes, extension, True)
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "legacy migration changed the .zip default",
    )
    require(
        registry_value(classes + r"\.7z\OpenWithProgids", "Other.SevenZip")
        == ("", winreg.REG_SZ),
        "legacy migration removed another candidate",
    )
    require(v2_state.is_file(), "legacy repair did not create the v2 state")
    require(
        moved_state.is_file()
        and json.loads(moved_state.read_text(encoding="utf-8")).get("version") == 1,
        "legacy migration damaged the v1 state",
    )
    for action in ACTIONS:
        verify_absent_menu(classes, action)

    upgraded = cli(
        moved_program,
        environment,
        [
            "install",
            "--extensions",
            ".zip,.7z,.tar",
            "--menus",
            "open,add,quick-add",
        ],
    )
    require(
        upgraded.get("installed") is True
        and upgraded.get("legacy") is False
        and upgraded.get("foreign") == [],
        f"upgrade after migration failed: {upgraded!r}",
    )
    verify_progid(classes, moved_program)
    verify_candidate(classes, ".zip", True)
    verify_candidate(classes, ".7z", True)
    verify_candidate(classes, ".tar", True)
    verify_candidate(classes, ".rar", False)
    verify_candidate(classes, ".rar5", False)
    require(not registry_key_exists(classes + r"\.rar"), "retired .rar key was not pruned")
    require(not registry_key_exists(classes + r"\.rar5"), "retired .rar5 key was not pruned")
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "upgrade changed the pre-existing .zip default",
    )
    require(
        registry_value(classes + r"\.7z\OpenWithProgids", "Other.SevenZip")
        == ("", winreg.REG_SZ),
        "upgrade removed the pre-existing .7z candidate",
    )
    for action in ("open", "add", "quick-add"):
        verify_menu(classes, action, moved_dll, require_non_ascii=True)
    for action in ("extract-here", "extract-named", "extract"):
        verify_absent_menu(classes, action)

    uninstall = cli(moved_program, environment, ["uninstall"])
    require(
        uninstall.get("installed") is False
        and uninstall.get("registered") is False
        and uninstall.get("foreign") == [],
        f"legacy upgrade uninstall failed: {uninstall!r}",
    )
    require(not registry_key_exists(classes + "\\" + PROGID), "uninstall left the ProgID")
    require(
        not registry_key_exists(classes + r"\.zip\OpenWithProgids"),
        "uninstall did not prune the v1-created .zip candidate key",
    )
    require(
        registry_value(classes + r"\.zip") == ("Other.Archive", winreg.REG_SZ),
        "uninstall removed a pre-existing .zip key or default",
    )
    require(
        registry_value(classes + r"\.7z\OpenWithProgids", "Other.SevenZip")
        == ("", winreg.REG_SZ),
        "uninstall removed a pre-existing .7z candidate key",
    )
    require(not registry_key_exists(classes + r"\.tar"), "uninstall left the .tar key")
    require(not registry_key_exists(classes + r"\.rar"), "uninstall left the .rar key")
    require(not registry_key_exists(classes + r"\.rar5"), "uninstall left the .rar5 key")
    for action in ACTIONS:
        verify_absent_menu(classes, action)
    require(not registry_key_exists(classes + r"\CLSID"), "uninstall left the CLSID parent")

    after = cli(moved_program, environment, ["status"])
    require(
        after.get("legacy") is False
        and after.get("installed") is False
        and after.get("registered") is False
        and after.get("foreign") == []
        and after.get("missing") == [],
        f"status re-adopted the legacy record after uninstall: {after!r}",
    )


def main() -> None:
    require(sys.platform == "win32", "this verifier must run on Windows")
    require(len(sys.argv) == 2, "usage: verify_integration_windows.py <taba.exe>")
    source = Path(sys.argv[1]).resolve()
    require(source.is_file(), f"executable does not exist: {source}")
    require(
        source.with_name("taba_explorer.dll").is_file(),
        "taba_explorer.dll is missing beside the executable",
    )
    roots: list[str] = []
    with tempfile.TemporaryDirectory(prefix="taba-integration-") as temporary:
        scratch = Path(temporary).resolve()
        try:
            verify_invalid_test_ids(source, scratch, roots)
            verify_all_selection(source, scratch, roots)
            verify_main_selection(source, scratch, roots)
            verify_candidate_takeover(source, scratch, roots)
            verify_move(source, scratch, roots)
            verify_legacy_migration(source, scratch, roots)
            print("Windows integration registry verification passed")
        finally:
            for root in reversed(roots):
                delete_tree(root)


if __name__ == "__main__":
    main()
