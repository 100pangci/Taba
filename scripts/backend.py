"""Prepare pinned 7-Zip inputs before Cargo runs (Python 3.11+)."""
import argparse
import hashlib
from http.client import IncompleteRead
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
URL = "https://github.com/ip7z/7zip/releases/download/26.06/"
HASHES = {ROOT / path: sha for sha, path in (
    row.split() for row in (ROOT / ".github/engine.sha256").read_text().splitlines()
)}


def valid(path, expected):
    if not path.is_file():
        return False
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest() == expected


def fetch(path):
    expected = HASHES[path]
    if valid(path, expected):
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        part = Path(tmp) / path.name
        for attempt in range(3):
            try:
                with urllib.request.urlopen(URL + path.name, timeout=60) as response:
                    with part.open("wb") as out:
                        shutil.copyfileobj(response, out)
                break
            except (OSError, IncompleteRead) as error:
                if attempt == 2:
                    raise
                print(f"Retrying {path.name}: {error}")
                time.sleep(2 ** attempt)
        if not valid(part, expected):
            raise ValueError(f"SHA-256 mismatch: {path.name}")
        os.replace(part, path)


def prepare(windows):
    engine = ROOT / "engine"
    for name in ("License.txt", "COPYING.txt", "unRarLicense.txt"):
        if not valid(engine / name, HASHES[engine / name]):
            raise ValueError(f"Restore engine/{name} from Git")
    fetch(engine / "7z2606-src.tar.xz")
    if windows:
        installer = ROOT / ".work/download/7z2606-x64.exe"
        fetch(installer)
        dll = engine / "7z.dll"
        if not valid(dll, HASHES[dll]):
            with tempfile.TemporaryDirectory(dir=engine) as tmp:
                if os.name == "nt":
                    command = ["tar.exe", "-xf", installer, "-C", tmp, dll.name]
                else:
                    command = ["7z", "e", installer, f"-o{tmp}", dll.name]
                subprocess.run(command, check=True)
                part = Path(tmp) / dll.name
                if not valid(part, HASHES[dll]):
                    raise ValueError("SHA-256 mismatch: 7z.dll")
                os.replace(part, dll)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--windows", action="store_true", default=os.name == "nt")
    prepare(parser.parse_args().windows)
