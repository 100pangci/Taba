"""Check the PE headers and imported library names of the packaged files."""

import argparse
import json
import struct
import sys
from pathlib import Path

from fixtures import digest

# 统一入口只有一个 taba.exe，桌面与命令行共用，因此 Windows 上仍是控制台子系统。
CONSOLE_SUBSYSTEM = 3
GRAPHICS = {
    "d3d11.dll",
    "dxgi.dll",
    "opengl32.dll",
    "dwrite.dll",
    "d2d1.dll",
    "vulkan-1.dll",
}
# 完整包同时提供桌面和终端入口。
VARIANTS = ("full",)


def inspect(p, graphics_allowed):
    data = p.read_bytes()

    def get(fmt, offset):
        return struct.unpack_from("<" + fmt, data, offset)

    assert data[:2] == b"MZ"
    (origin,) = get("I", 60)
    assert data[origin : origin + 4] == b"PE\0\0"
    machine, number, _, _, _, extent, characteristics = get("HHIIIHH", origin + 4)
    opt = origin + 24
    (magic,) = get("H", opt)
    assert machine == 0x8664 and magic == 0x20B, "Windows x64 required"
    (subsystem,) = get("H", opt + 68)
    section = opt + extent
    ranges = [get("IIII", section + i * 40 + 8) for i in range(number)]

    def file_offset(rva):
        for size, virtual, raw_size, raw in ranges:
            if virtual <= rva < virtual + min(size, raw_size):
                return raw + rva - virtual
        raise ValueError("missing section")

    libraries = []
    for slot, desc_len, name_offset in [(1, 20, 12), (13, 32, 4)]:
        # Normal imports and optional delay-load descriptors.
        start, size = get("II", opt + 112 + slot * 8)
        if start == 0:
            continue
        begin = file_offset(start)
        for loc in range(begin, begin + size, desc_len):
            (name_rva,) = get("I", loc + name_offset)
            if not name_rva:
                break
            pos = file_offset(name_rva)
            libraries.append(data[pos : data.index(0, pos)].decode("ascii").lower())
    assert not any(
        s.startswith(("msvcp1", "vcruntime", "concrt1")) for s in libraries
    ), libraries
    assert bool(characteristics & 0x2000) == (p.suffix.lower() == ".dll"), p
    exports = []
    if p.name == "taba_explorer.dll":
        assert not set(libraries).intersection(GRAPHICS | {"7z.dll", "taba.exe"}), libraries
        start, size = get("II", opt + 112)
        assert start and size >= 40
        address = file_offset(start)
        functions, names, table, strings, ordinals = get("IIIII", address + 20)
        assert functions == names == 2, "unexpected COM entry points"
        for i in range(names):
            ordinal, = get("H", file_offset(ordinals) + 2 * i)
            assert ordinal < functions
            entry, = get("I", file_offset(table) + 4 * ordinal)
            assert entry and not (start <= entry < start + size), "forwarded entry point"
            file_offset(entry)
            name_rva, = get("I", file_offset(strings) + 4 * i)
            pos = file_offset(name_rva)
            exports.append(data[pos:data.index(0, pos)].decode("ascii"))
        assert sorted(exports) == ["DllCanUnloadNow", "DllGetClassObject"], exports
    if p.name == "taba.exe":
        assert subsystem == CONSOLE_SUBSYSTEM, subsystem
        if not graphics_allowed:
            assert not set(libraries).intersection(GRAPHICS), libraries
    return dict(
        name=p.name,
        sha256=digest(p),
        bytes=len(data),
        machine="x86_64",
        subsystem=subsystem,
        graphics=sorted(set(libraries).intersection(GRAPHICS)),
        imports=sorted(set(libraries)),
        exports=sorted(exports),
    )


def audit(root, variant="full"):
    assert variant in VARIANTS, variant
    graphics_allowed = variant == "full"
    names = ["taba.exe", "taba_explorer.dll", "engine/7z.dll"]
    results = [inspect(root / name, graphics_allowed) for name in names]
    assert (
        results[-1]["sha256"]
        == "500db9eb17f3c21b729ba41dd02ecfe1823da05028c7e4ba129084cc74cc364e"
    )
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--variant", choices=VARIANTS, default="full")
    args = parser.parse_args()
    result = audit(args.root, args.variant)
    print(json.dumps(result, indent=2))
