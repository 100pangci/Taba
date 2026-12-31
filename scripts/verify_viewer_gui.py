"""Run the packaged viewer against synthetic documents in private Linux desktops."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

from PIL import Image, ImageChops


def load_lab():
    spec = importlib.util.spec_from_file_location("desktop_linux", Path(__file__).with_name("desktop_linux.py"))
    lab = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(lab)
    return lab


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def colored_rectangles(path, colors):
    # Verify the independently decoded screenshot. Do not use the application
    # probe to infer which picture or rotation actually made it to the GPU.
    image = Image.open(path).convert("RGB")
    rects = []
    for color in colors:
        diff = ImageChops.difference(image, Image.new("RGB", image.size, color))
        r, g, b = diff.split()
        mask = ImageChops.lighter(r, ImageChops.lighter(g, b)).point(lambda p: 255 if p < 9 else 0)
        rect = mask.getbbox()
        assert rect and mask.histogram()[255] > 4000, ("missing region", color, rect)
        rects.append(rect)
    return rects


def run(exe, out, backend, xvfb=None):
    lab = load_lab()
    with lab.Desktop(str(exe), str(out), backend, xvfb_root=xvfb) as app:
        assert not any(out.iterdir())
        app.env["GDK_SCALE"] = "1"
        app.env["TMPDIR"] = str(app.home)
        work = app.work
        colors = [((227, 54, 72), (72, 186, 70)),
                  ((0, 166, 195), (160, 46, 193)),
                  ((241, 142, 5), (31, 60, 174))]
        for n, extension in enumerate(("png", "jpg", "webp")):
            sample = Image.new("RGB", (240, 128), colors[n][0])
            sample.paste(colors[n][1], (120, 0, 240, 128))
            sample.save(work / f"0{n + 1}.{extension}", lossless=True, quality=98)
        (work / "04.png").write_bytes(b"\x89PNG\r\n\x1a\n\x00")
        text = (b"[Printer]\r\n" + b"Source=driver.inf\r\n" * 4200
                + b"device=matchone\r\nCatalog=matchtwo.cat\r\n")
        (work / "05.inf").write_bytes(text)
        archive = work / "06.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as f:
            f.writestr("01.inf", text)
            f.write(work / "02.jpg", "02.jpg")
            for name in ("a", "b", "c"):
                f.writestr(f"{name}.txt", (name * (ord(name)-94)).encode())
        initial = {p.name: digest(p) for p in work.iterdir()}
        app.launch()
        layout = app.frame("rows=6 ", kind="layout")
        y_offset = 0
        if app.wayland:
            width = int(layout.split("viewport=")[1].split("x")[0])
            if width < 1500:
                app.click(width - 48, 18)
                layout = lab.wait(lambda: (s if (s := app.latest("layout")) and
                    int(s.split("viewport=")[1].split("x")[0]) >= 1500 else None), "maximize")
            y_offset = app.output.get_geometry().height - int(layout.split("viewport=")[1].split()[0].split("x")[1])
            assert 0 <= y_offset <= 120
        else:
            app.win.configure(x=0, y=0, width=1000, height=720)
            app.d.sync()
            app.frame("viewport=1000x720", kind="layout")

        def rect(token):
            layout = app.frame(token + "@", kind="layout")
            return tuple(map(int, layout.split(token + "@")[1].split("|")[0].split(",")))

        def click(token):
            x, y, w, h = rect(token)
            app.click(x + w // 2, y_offset + y + h // 2)

        def show(token, key=None, button=None, depth=1):
            offset = app.trace.stat().st_size
            if button:
                click(button)
            else:
                app.key(*key)
            app.frame("busy=false", f"depth={depth} ", offset=offset)
            return app.frame(token, kind="layout", offset=offset)

        def capture(name):
            layout = app.latest("layout")
            x, y, w, h = map(int, layout.split("modal=")[1].split()[0].split(","))
            assert x >= 0 and y >= 0 and w >= 128 and h >= 64
            return app.capture(name, f"{w}x{h}+{x}+{y+y_offset}")

        def dismiss():
            show("buttons= ", key=["Escape"], depth=0)

        app.key("Home", "Down")
        show("ZoomIn@", key=["F4"])
        left, right = colored_rectangles(capture("01-png"), colors[0])
        assert left[2] <= right[0] and abs(left[0]+120-right[0]) < 4
        show("ZoomIn@", button="ZoomIn")
        large, _ = colored_rectangles(capture("02-zoom"), colors[0])
        assert large[2]-large[0] > left[2]-left[0]+22
        show("Rotate@", key=["r"])
        top, bottom = colored_rectangles(capture("03-rotate"), colors[0])
        assert top[3] <= bottom[1] and abs(top[0]-bottom[0]) < 4
        show("Rotate@", button="ViewNext")
        colored_rectangles(capture("04-jpeg"), colors[1])
        show("Rotate@", key=["Control_L+Right"])
        colored_rectangles(capture("05-webp"), colors[2])
        show("Confirm@", button="ViewExternal", depth=2)
        show("Rotate@", key=["Escape"])
        colored_rectangles(capture("06-return"), colors[2])
        show("Rotate@", key=["Control_L+Left"])
        colored_rectangles(capture("07-previous"), colors[1])
        dismiss()
        app.frame("cursor=1 ", kind="layout")
        app.key("Down", "Down", "Down")
        layout = show("ViewHash@", key=["F4"])
        assert "ZoomIn@" not in layout and "ViewExternal@" not in layout
        capture("08-truncated")
        dismiss()
        app.key("Down")
        show("ViewFind@", key=["F4"])
        capture("09-text")
        show("ViewFind@", button="ViewNext")
        show("ViewHash@", key=["Control_L+f"], depth=2)
        app.frame("field=query ")
        app.key(*list("match"))
        show("ViewFind@", key=["Return"])
        capture("10-search")
        show("ViewFind@", key=["F3"])
        capture("11-next")
        show("Copy@", key=["F6"], depth=2)
        capture("12-hashes")
        show("ViewFind@", key=["Escape"])
        layout = show("ViewHex@", key=["h"])
        assert "ViewFind@" not in layout
        capture("13-hex")
        dismiss()
        app.key("Down", "Return")
        app.frame("rows=5 ", kind="layout")
        app.key("Home", "Down")
        show("ViewFind@", key=["F4"])
        capture("14-entry")
        dismiss()
        app.key("Down")
        show("ZoomIn@", key=["F4"])
        colored_rectangles(capture("15-entry-jpeg"), colors[1])
        dismiss()
        assert initial == {p.name: digest(p) for p in work.iterdir()}
        assert not list(app.home.rglob("doc-*"))
        assert not any(p.is_dir() and list(p.iterdir()) for p in app.home.glob("taba-layers-*"))
        # A separate checkout explicitly creates each copy. Use different
        # lengths so the subsequent sort changes the row order predictably.
        copies = []
        for name in ("a", "b", "c"):
            response = json.loads(app.run(exe, "edit", "checkout", archive,
                                          "--entry", name + ".txt", "--json"))
            path = Path(response["data"]["file"])
            assert path.is_relative_to(app.home) and path.read_bytes() == (name * (ord(name) - 94)).encode()
            copies.append(path)
        table = show("EditColumn(2)@", key=["Control_L+e"])
        rows = re.findall(r"EditMark\(\d+\)", table)
        assert len(rows) == 3
        click("EditColumn(2)")
        click(rows[0])
        app.key("Down", "space")
        scan = show("Clean@", button="Inspect")
        rows = re.findall(r"EditMark\(\d+\)", scan)
        assert len(rows) == 2
        click(rows[1])
        app.key("Up", "space")
        show("Clean@", button="Clean", depth=2)
        assert all(p.exists() for p in copies)
        copies[0].write_bytes(b"another editor save")
        app.key("Shift_L+Tab")
        app.frame("field=closed ")
        app.key("space")
        click("Clean")
        lab.wait(lambda: not copies[1].exists(), "only the still eligible copy is removed", timeout=15)
        assert copies[0].read_bytes() == b"another editor save" and copies[2].read_bytes() == b"ccccc"
        assert initial == {p.name: digest(p) for p in work.iterdir()}
        app.frame("busy=false", "depth=1 ")
        dismiss()
        app.quit()
        print(json.dumps({"backend": backend, "captures": 15, "input_sha256": digest(archive),
                          "originals_intact": True, "preview_created_no_checkouts": True,
                          "rechecked_at_cleanup": True}))


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    out = Path(sys.argv[2]).resolve()
    backend = sys.argv[3]
    if backend == "xvfb":
        with tempfile.TemporaryDirectory(prefix="taba-viewer-") as temp:
            run(exe, out, "x11", xvfb=temp)
        sys.exit(0)
    assert backend in ("x11", "wayland")
    if os.environ.get("TABA_VIRTUAL_KWIN") != "1":
        sys.exit(subprocess.call(["bash", Path(__file__).with_name("isolated-kde.sh"),
                                  sys.executable, "-I", Path(__file__).resolve(), exe, out, backend]))
    run(exe, out, backend)
