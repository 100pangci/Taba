"""Check the embedded catalogs, palettes and the pinned subset of Fluent UI."""
import collections
import hashlib
import json
from pathlib import Path
import re
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
CLASSIC = ROOT / "crates/taba-classic"
DESKTOP = ROOT / "crates/taba-desktop"
LOCALES = ROOT / "crates/taba-core/resources/i18n"


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate resource key {key}")
        result[key] = value
    return result


def read(path):
    return json.loads(path.read_text(encoding="utf8"), object_pairs_hook=unique)


def placeholders(text):
    fields = re.findall(r"\{([a-z][a-z_0-9]*)\}", text)
    assert len(fields) == text.count("{") == text.count("}"), text
    return collections.Counter(fields)


def translation(reference, catalog):
    assert catalog.keys() == reference.keys(), reference.keys() ^ catalog.keys()
    for key, value in catalog.items():
        assert value.strip() and placeholders(value) == placeholders(reference[key]), key
        if key.endswith(".one"):
            assert key[:-4] + ".other" in catalog, key
        if key.endswith(".other"):
            assert key[:-6] + ".one" in catalog, key


def theme(roles, palette):
    assert roles == palette.keys(), roles ^ palette.keys()
    for role, color in palette.items():
        assert re.fullmatch(r"[a-f0-9]{8}" if role == "shade" else r"[a-f0-9]{6}", color), role


def contrast(palette):
    def luminance(key):
        def linear(value):
            c = value / 255
            return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
        r, g, b = map(linear, bytes.fromhex(palette[key]))
        return .2126 * r + .7152 * g + .0722 * b

    for ink, surfaces in {
        'text': 'window panel menu input cursor marked hover pressed button header',
        'secondary': 'window panel', 'disabled': 'panel', 'icon': 'panel menu',
        'folder': 'window', 'on_accent': 'accent selected title',
        'error': 'alert', 'warning': 'alert', 'success': 'progress fill',
    }.items():
        for surface in surfaces.split():
            low, high = sorted((luminance(ink), luminance(surface)))
            ratio = (high + .05) / (low + .05)
            assert ratio >= 4.5, (ink, surface, round(ratio, 2))


def reject_invalid_resources(roles):
    # Exercise the same validation paths as real resources, including the
    # duplicate check which would be lost after decoding into a dict.
    for check_bad in [
        lambda: unique([("x", "a"), ("x", "b")]),
        lambda: translation({"action": "Open"}, {}),
        lambda: translation({"scope": "Open {name}"}, {"scope": "Open {size}"}),
        lambda: translation({"a.one": "one"}, {"a.one": "one"}),
        lambda: translation({"a.other": "many"}, {"a.other": "many"}),
        lambda: theme(roles, {"text": "ffffff"}),
        lambda: contrast(dict.fromkeys(roles, "dddddd")),
    ]:
        try:
            check_bad()
        except (AssertionError, ValueError):
            continue
        raise AssertionError("invalid sample was accepted")


def check_legacy_labels(reference, catalog):
    legacy = {}
    for key, source in reference.items():
        if key.startswith(("cli.", "compact.")) or "{" in source:
            continue
        assert legacy.setdefault(source, catalog[key]) == catalog[key], key


# Independent of the generated command table and the Rust registry.
COMMANDS = frozenset("""
About Actions Add Address All Anchor Append
Back Clear CloseTab CopyFiles CopyToTab CutFiles CycleLanguage
CycleTheme Delete DetachTab DuplicateTab Edits Enter Exit
Extract Favorite Favorites Filter Find Help History
Info Integration Invert Layout Locate Mouse MoveToTab
NewTab Next NextTab Open OpenArchive OpenWith PasteFiles
PrevTab Preview Range Refresh Rename ReopenTab Repair
Reset RestoreSession Salvage SaveSession Select Settings TabLeft
TabRight Tasks Test Tree Unfilter Up
""".split())


def audit_registry(shared, documented):
    for source, commands in [('Rust', shared), ('parity.md', documented)]:
        if len(commands) != len(COMMANDS) or set(commands) != COMMANDS:
            raise ValueError(f'{source} 命令定义重复或不同 {sorted(set(commands) ^ COMMANDS)}')


def check_registry_failures():
    valid = sorted(COMMANDS)
    for name in valid:
        missing = [cmd for cmd in valid if cmd != name]
        for invalid in (missing, missing + [missing[0]], missing + ['Unregistered']):
            for pair in ((invalid, valid), (valid, invalid)):
                try:
                    audit_registry(*pair)
                except ValueError:
                    continue
                raise AssertionError(f'未检测到命令表错误 {name}')


def check():
    if not __debug__:
        raise RuntimeError("resource checks require assertions")
    labels = read(LOCALES / "zh-CN.json")
    registry = (LOCALES.parents[1] / "src/locale.rs").read_text(encoding="utf8")
    tags = re.findall(r'^    \w+ => \("([\w-]+)", "[^"]+"\),', registry, re.M)
    assert len(tags) == len(set(tags)) and {"en", "zh-TW", "ja"} <= set(tags)
    assert set(tags) | {"zh-CN"} == {p.stem for p in LOCALES.glob("*.json")}
    for locale in sorted(LOCALES.glob("*.json")):
        catalog = read(locale)
        translation(labels, catalog)
        check_legacy_labels(labels, catalog)
    commands = re.findall(r'^    (\w+),\d,"', (CLASSIC / "src/command.rs").read_text(encoding="utf8"), re.M)
    assert {"cmd." + cmd for cmd in commands} == {k for k in labels if k.startswith("cmd.")}
    check_registry_failures()
    documented = re.findall(r'^\| `([A-Za-z0-9_]+)` \|',
                            (ROOT / "docs/parity.md").read_text(encoding="utf8"), re.M)
    audit_registry(commands, documented)
    for path in (ROOT / "crates").glob("taba-*/src/**/*.rs"):
        rust = path.read_text(encoding="utf8")
        refs = re.findall(r'(?:\.(?:text|format)|Message::new|Argument::Text)\(\s*"([\w.]+)"', rust)
        refs.extend(re.findall(r'Dialog::named\(\s*Sheet::\w+(?:\([^\n]+?\)|\s*\{[^}]+\})?,\s*"([\w.]+)"', rust))
        refs.extend(re.findall(r'"(usage\.\w+)"', rust))
        for key in re.findall(r'(?:\.count|Argument::Count)\(\s*"([\w.]+)"', rust):
            refs.extend([key + ".one", key + ".other"])
        refs.extend(re.findall(r'(?:help_text|Message::(?:text|pair)|(?:Error|Self)::option|\.begin)\(\s*"([a-z][\w.]+)"', rust))
        refs.extend(re.findall(r'(?:Error|Self)::(?:msg|localized)\(\s*[\w:]+,\s*"([\w.]+)"', rust))
        refs.extend(re.findall(r'Field::(?:text|password|choice|check|line)\(\s*"[\w.]+",\s*"([\w.]+)"', rust))
        if path.name == "locale.rs":
            assert "fn legacy_template" not in rust and "fn help(" not in rust
        if "taba-console" in str(path):
            assert not re.search(r'(?:about|after_help|help)\s*=\s*"[^"]*[一-龥]', rust), path
        if path.name == "scene.rs":
            assert "lang.label(" not in rust and "lang.detail(" not in rust
            assert "localized_record(" not in rust
        if path.name not in {"queue_ui.rs", "form.rs", "locale.rs"}:
            assert not re.search(r'\.history_(?:label|diagnostic)\(', rust), path
        if path.name == "jobs.rs":
            assert "render(Language::Chinese)" not in rust
        if path.name in {"jobs.rs", "range.rs", "batch.rs", "stats.rs"} and "taba-classic" in path.parts:
            # These controllers retain labels and arguments across a language change.
            for line in rust.splitlines():
                assert not re.search(r'"[^"]*[一-龥]', line.partition("//")[0]), (path.name, line)
        assert not set(refs) - labels.keys(), (path.name, set(refs) - labels.keys())
    source = (CLASSIC / "src/palette.rs").read_text(encoding="utf8")
    roles = set(re.findall(r"\w+", re.search(r"palette!\((.*?)\);", source, re.S)[1]))
    registry = (CLASSIC / "src/appearance.rs").read_text(encoding="utf8")
    registered = re.findall(r'^    \w+ => \("([\w-]+)", "(theme\.\w+)", (?:true|false)\),', registry, re.M)
    themes = sorted((CLASSIC / "resources/themes").glob("*.json"))
    assert len(registered) == len(themes)
    assert {key for key, _ in registered} == {path.stem for path in themes}
    assert all(name in labels for _, name in registered)
    for path in themes:
        resource = read(path)
        theme(roles, resource)
        contrast(resource)
    reject_invalid_resources(roles)
    # Extra resource fixtures must pass without any command handlers.
    translation(labels, {k: "[" + v + "]" for k, v in labels.items()})
    theme(roles, {k: "001122ff" if k == "shade" else "112233" for k in roles})

    icons = DESKTOP / "resources/fluent"
    manifest = read(icons / "manifest.json")
    assert manifest["source"] == "https://github.com/microsoft/fluentui-system-icons"
    assert re.fullmatch("[a-f0-9]{40}", manifest["commit"])
    source = (DESKTOP / "src/icons.rs").read_text(encoding="utf8")
    refs = set(re.findall(r'fluent/([^"]+\.svg)', source))
    assert refs == {p.name for p in icons.glob("*.svg")}
    assert set(re.findall(r"Cmd::(\w+) =>", source)) == set(commands)
    toolbar = (CLASSIC / "src/command.rs").read_text(encoding="utf8").split("pub const TOOLBAR:")[1].split("];")[0]
    tools = source.split("const TOOL_IMAGES:")[1].split("];")[0]
    assert sorted(re.findall(r"Cmd::(\w+)", toolbar)) == sorted(re.findall(r"Cmd::(\w+)", tools))
    license_path = "third-party/FLUENT-ICONS.txt"
    assert "Microsoft Corporation" in (ROOT / license_path).read_text(encoding="utf8")
    for script in ["build-linux.sh", "package.ps1"]:
        assert Path(license_path).name in (ROOT / "scripts" / script).read_text(encoding="utf8")
    paths = {(icons / name).relative_to(ROOT).as_posix() for name in refs} | {license_path}
    assert paths == manifest["files"].keys(), paths ^ manifest["files"].keys()
    for name in sorted(paths):
        entry = manifest["files"][name]
        raw = (ROOT / name).read_bytes()
        assert hashlib.sha256(raw).hexdigest() == entry["sha256"], name
        if name == license_path:
            assert entry["path"] == "LICENSE"
            continue
        assert entry["path"].endswith("/SVG/" + Path(name).name), name
        svg = ET.fromstring(raw)
        assert svg.tag.endswith("}svg") and "viewBox" in svg.attrib
        assert b"href=" not in raw and b"<script" not in raw
        if name.endswith("_color.svg"):
            assert b"Gradient" in raw and b"url(#" in raw, name
    package = (ROOT / "scripts/package.ps1").read_text(encoding="utf-8")
    for manual in (ROOT / "docs").glob("*.md"):
        for link in re.findall(r"!\[[^\]]*\]\((assets/[^)]+)\)", manual.read_text(encoding="utf-8")):
            assert (manual.parent / link).is_file(), link
            assert f"'docs/{link}'='docs/{link}'" in package, link
    print(f"{len(commands)} commands, {len(labels)} messages, {len(roles)} colors, {len(refs)} Fluent icons")


if __name__ == "__main__":
    check()
