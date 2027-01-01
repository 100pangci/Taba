"""Create the redistributable Windows inventory from the actual locked dependency graph."""

import hashlib
import json
import os
import shutil
import subprocess
import tomllib
from pathlib import Path

BASE = Path(__file__).resolve().parents[1]
LINUX = os.environ.get("TABA_LINUX_NOTICES")
OUT = Path(LINUX) if LINUX else BASE / "third-party"
OUT.mkdir(exist_ok=True)


def cargo(*args):
    env = os.environ.copy()
    if (BASE / ".work/rustup").is_dir():
        env["RUSTUP_HOME"] = str(BASE / ".work/rustup")
    return subprocess.check_output(["cargo", *args], cwd=BASE, env=env).decode("utf8")


def collect():
    sysroot = Path(subprocess.check_output(
        ["rustc", "--print", "sysroot"], cwd=BASE, text=True
    ).strip())
    rust = OUT / "rust"
    rust.mkdir(exist_ok=True)
    for license_file in (BASE / "third-party/rust").glob("*.txt"):
        if LINUX:
            shutil.copyfile(license_file, rust / license_file.name)
    shutil.copyfile(sysroot / "share/doc/rust/COPYRIGHT-library.html",
                    rust / "COPYRIGHT-library.html")
    data = json.loads(
        cargo(
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            "x86_64-unknown-linux-gnu" if LINUX else "x86_64-pc-windows-msvc",
        )
    )
    deps = {}
    # 统一入口由 taba-console 的 gui 特性引入 taba-desktop。
    shipped = ["taba-console", "taba-desktop"]
    if not LINUX:
        shipped.append("taba-explorer")
    for pkg in shipped:
        for row in cargo(
            "tree",
            "--locked",
            "-p",
            pkg,
            *(["--features", "gui"] if pkg == "taba-console" else ()),
            "-e",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ).splitlines():
            name, version = row.split(" ")[:2]
            deps.setdefault((name, version[1:]), set()).add(pkg)
    packages = {(p["name"], p["version"]): p for p in data["packages"] if p["source"]}
    assert all(key in packages or key[0].startswith("taba-") for key in deps)
    checksums = {
        (v["name"], v["version"]): v["checksum"]
        for v in tomllib.loads((BASE / "Cargo.lock").read_text(encoding="utf-8"))[
            "package"
        ]
        if "checksum" in v
    }
    roots = {p["name"]: Path(p["manifest_path"]).parent for p in packages.values()}
    apache = next(roots["serde"].glob("LICENSE-APACHE*"))
    longbridge = roots["rust-i18n"] / "LICENSE"
    # seahash declares MIT in Cargo.toml and supplies no separate license file.
    # Preserve the crate's author attribution, include the standard MIT grant.
    grant = (
        (OUT / "TAFFY.txt")
        .read_text(encoding="utf8")
        .split("Permission is hereby granted", 1)[1]
    )
    texts = {}
    rows = [
        "crate\tversion\tSPDX (as declared)\tused by (incl. build scripts)\tupstream\tversioned source\tSHA-256 (crate)\ttext ids"
    ]
    for key, p in sorted(packages.items()):
        name, version = key
        assert p["license"], key
        folder = Path(p["manifest_path"]).parent
        files = [
            f
            for f in sorted(folder.iterdir())
            if f.is_file()
            and f.name.upper().startswith(
                (
                    "UNLICENSE",
                    "LICENSE",
                    "LICENCE",
                    "COPYING",
                    "NOTICE",
                    "COPYRIGHT",
                    "AUTHORS",
                )
            )
        ]
        if name in ("rust-i18n-macro", "rust-i18n-support"):
            files.append(longbridge)
        if name == "harfrust" and version == "0.5.2":
            files.append(BASE / "third-party" / "HARFRUST.txt")
        # 三个 0.3.0 包均来自 xim-rs 同一提交，共用仓库 MIT 许可。
        if name in ("zed-xim-parser", "zed-xim-ctext") and version == "0.3.0":
            files.append(Path(packages[("zed-xim", version)]["manifest_path"]).parent / "LICENSE")
        if name == "taffy":
            files.append(OUT / "TAFFY.txt")
        if (
            name in ("gpui-kit", "gpui-kit-assets")
            or not files
            and "Apache-2.0" in p["license"]
        ):
            files.append(apache)
        supplied = [
            f.read_text(encoding="utf-8-sig", errors="replace").strip() for f in files
        ]
        if name == "seahash":
            supplied.append(
                "seahash — MIT (Cargo.toml)\nAuthors: "
                + ", ".join(p["authors"])
                + "\n\nPermission is hereby granted"
                + grant
            )
        if not supplied and key in deps:
            raise RuntimeError(f"No license text for {key}")
        ids = []
        for text in supplied:
            if not text:
                continue
            ref = hashlib.sha256(text.encode()).hexdigest()[:16]
            assert texts.get(ref, text) == text
            texts[ref] = text
            ids.append(ref)
        if p["license"] == "MPL-2.0":
            # Include the complete unmodified source distributed by crates.io.
            cached = (
                folder.parents[2]
                / "cache"
                / folder.parent.name
                / (folder.name + ".crate")
            )
            if hashlib.sha256(cached.read_bytes()).hexdigest() != checksums[key]:
                raise ValueError(f"Invalid crate checksum: {cached}")
            shutil.copyfile(cached, OUT / cached.name)
        url = f"https://crates.io/api/v1/crates/{name}/{version}/download"
        rows.append(
            "\t".join(
                [
                    name,
                    version,
                    p["license"],
                    ",".join(sorted(deps.get(key, {"metadata / tests only"}))),
                    p["repository"] or "",
                    url,
                    checksums[key],
                    ",".join(ids),
                ]
            )
        )
    (OUT / "cargo-licenses.tsv").write_text("\n".join(rows) + "\n", encoding="utf8")
    with (OUT / "cargo-notices.txt").open("w", encoding="utf8") as out:
        out.write(
            "Taba • third-party notices\nSee cargo-licenses.tsv for the crate/version to text-id mapping.\n"
        )
        for ref, text in sorted(texts.items()):
            out.write(f"\n---------------- [{ref}] ----------------\n{text}\n")
    print(
        "Linux release/build packages:" if LINUX else "Windows release/build packages:",
        len(set(packages) & set(deps)),
        "metadata total:",
        len(packages),
        "unique notices:",
        len(texts),
    )


if __name__ == "__main__":
    collect()
