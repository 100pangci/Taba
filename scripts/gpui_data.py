"""Generate the 100000-entry data set once. Never replace an existing unknown file."""

from fixtures import BASE, digest, large_files, make_zip

folder = BASE / "gpui"
folder.mkdir(parents=True, exist_ok=True)
p = folder / "大型.zip"
if not p.exists():
    make_zip(p, large_files(100000))
import zipfile

with zipfile.ZipFile(p) as f:
    assert len(f.infolist()) == 100000
    assert f.read("文書 099998.txt") == b"99998"
    assert (
        f.read("资料/日本語/目标说明.txt")
        == ("安全なテキスト • Taba 说明\n" * 200).encode()
    )
print("100000 entries, SHA256", digest(p))
