"""Compares SVG images in PDF files of Telchar with the same images in a browser
(development tool).

Usage: python -I tools/verify_svg.py [--show <folder>] [<image.svg>...]

Before: cargo build --release -p telchar-cli -p telchar-document --example svg_images --bin telchar
(or both in the debug profile). Requires Edge or Chrome (the variable BROWSER
names another program), PyMuPDF, pypdfium2 and Pillow. Without images, it takes
those in tests/fixtures/svg. For other images, the fonts of Windows are used.
"""
import base64
import gzip
import os
import pathlib
import re
import subprocess
import sys
import tempfile

import fitz
import pypdfium2
from PIL import Image, ImageChops, ImageFilter, ImageStat

ROOT = pathlib.Path(__file__).resolve().parent.parent
INTER = ROOT / "tests/fixtures/fonts/Inter-Regular.ttf"
SCALE = 2
CELL = 200
PLACES = ["C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
          "C:/Program Files/Google/Chrome/Application/chrome.exe", "/usr/bin/chromium", "/usr/bin/google-chrome",
          "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"]
# The mean difference of a cell, of 255, that is still only another smoothing.
LIMIT = 2.5
WINDOWS = [("*", 400, "normal", "times.ttf"), ("sans-serif", 400, "normal", "arial.ttf"), ("sans-serif", 700, "normal", "arialbd.ttf"),
           ("arial", 400, "normal", "arial.ttf"), ("arial", 700, "normal", "arialbd.ttf"), ("helvetica", 400, "normal", "arial.ttf"),
           ("helvetica", 700, "normal", "arialbd.ttf"), ("verdana", 400, "normal", "verdana.ttf"), ("monospace", 400, "normal", "consola.ttf"),
           ("segoe ui", 400, "normal", "segoeui.ttf"), ("segoe ui", 700, "normal", "segoeuib.ttf"),
           ("courier new", 400, "normal", "cour.ttf"), ("times new roman", 400, "normal", "times.ttf"),
           ("times new roman", 700, "normal", "timesbd.ttf"), ("times new roman", 400, "italic", "timesi.ttf"),
           ("serif", 400, "normal", "times.ttf"), ("arial", 400, "italic", "ariali.ttf")]


def program(name):
    for profile in ("release", "debug"):
        for folder in (ROOT / "target" / profile, ROOT / "target" / profile / "examples"):
            for path in (folder / name, folder / (name + ".exe")):
                if path.exists():
                    return str(path)
    sys.exit(f"{name} is missing; see the first lines of this program")


def with_font(data):
    """The image with the font Inter in it, which browsers need."""
    font = base64.b64encode(INTER.read_bytes()).decode()
    style = f"<style>@font-face{{font-family:Inter;src:url(data:font/ttf;base64,{font})}}text{{font-optical-sizing:none}}</style>".encode()
    return re.sub(rb"(<svg\b[^>]*[^/]>)", lambda found: found[1] + style, data, count=1)


def by_browser(exe, images, size, folder, own):
    cells = []
    for i, image in enumerate(images):
        data = image.read_bytes()
        if data[:2] == b"\x1f\x8b":
            data = gzip.decompress(data)
        if own and b"Inter" in data:
            data = with_font(data)
        (folder / f"{i}.svg").write_bytes(data)
        style = f"left:{i % 5 * CELL}px;top:{i // 5 * CELL}px"
        cells.append(f'<img src="{i}.svg" style="{style}" onload="f(this)">')
    (folder / "page.html").write_text(
        "<!doctype html><style>body{margin:0}img{position:absolute}</style><script>function f(i){"
        f"const w=i.naturalWidth,h=i.naturalHeight,s={CELL}/Math.max(w,h);i.style.width=w*s+'px';i.style.height=h*s+'px'}}"
        "</script>" + "".join(cells), encoding="utf-8")
    picture = folder / "page.png"
    subprocess.run([exe, "--headless=new", "--disable-gpu", "--no-first-run", "--disable-background-networking",
                    "--allow-file-access-from-files", f"--user-data-dir={folder / 'profile'}", "--hide-scrollbars",
                    f"--force-device-scale-factor={SCALE}", f"--window-size={size[0]},{max(size[1], 400)}",
                    "--virtual-time-budget=5000", f"--screenshot={picture}", (folder / "page.html").as_uri()],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120, check=False)
    if not picture.exists():
        sys.exit("the browser drew nothing")
    return Image.open(picture).convert("RGB").crop((0, 0, size[0] * SCALE, size[1] * SCALE))


def compare(images, own, show, limits):
    size = (5 * CELL, CELL * ((len(images) + 4) // 5))
    good = True
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as name:
        folder = pathlib.Path(name)
        windows = pathlib.Path(os.environ.get("WINDIR", "C:/Windows")) / "Fonts"
        fonts = [("*", 400, "normal", INTER)] if own else [(*f[:3], windows / f[3]) for f in WINDOWS]
        (folder / "fonts").write_text("".join("\t".join(map(str, font)) + "\n" for font in fonts), encoding="utf-8")
        pdf = folder / "images.pdf"
        made = subprocess.run([program("svg_images"), str(pdf), str(folder / "fonts"), *map(str, images)],
                              capture_output=True, text=True, encoding="utf-8", check=False)
        if made.returncode:
            sys.exit(made.stderr)
        errors = {int(line.split("\t")[0]): line.split("\t")[1] for line in made.stdout.splitlines() if "\t" in line}
        for i, error in errors.items():
            print(f"  {images[i].name}: {error}")
            good &= not own
        exe = os.environ.get("BROWSER") or next((place for place in PLACES if os.path.exists(place)), None)
        if not exe:
            sys.exit("there is no browser")
        expected = by_browser(exe, images, size, folder, own)
        subprocess.run([program("telchar"), "render", str(pdf), "--dpi", str(72 * SCALE), "--output",
                        str(folder / "telchar.png")], check=True, stdout=subprocess.DEVNULL)
        with fitz.open(pdf) as doc:
            pixels = doc[0].get_pixmap(matrix=fitz.Matrix(SCALE, SCALE))
            mupdf = Image.frombytes("RGB", (pixels.width, pixels.height), pixels.samples)
        doc = pypdfium2.PdfDocument(str(pdf))
        pictures = {"Telchar": Image.open(folder / "telchar.png").convert("RGB"), "MuPDF": mupdf,
                    "PDFium": doc[0].render(scale=SCALE).to_pil().convert("RGB")}
        doc.close()
        for name, picture in pictures.items():
            values, bad = [], []
            a, b = (p.filter(ImageFilter.BoxBlur(1)) for p in (expected, picture))
            for i, image in enumerate(images):
                if i in errors:
                    continue
                box = [v * SCALE for v in (i % 5 * CELL, i // 5 * CELL, i % 5 * CELL + CELL, i // 5 * CELL + CELL)]
                value = sum(ImageStat.Stat(ImageChops.difference(a.crop(box), b.crop(box))).mean) / 3
                values.append(value)
                if value > limits.get((name, image.stem), LIMIT):
                    bad.append(f"{image.name}={value:.1f}")
            good &= not bad
            if values:
                print(f"  browser and {name}: mean {sum(values) / len(values):.2f}, worst {max(values):.2f}"
                      + (f"; different: {' '.join(bad)}" if bad else ""))
        if show:
            os.makedirs(show, exist_ok=True)
            for name, picture in {"browser": expected, **pictures}.items():
                picture.save(pathlib.Path(show) / f"svg-{name}.png")
            (pathlib.Path(show) / "svg.pdf").write_bytes(pdf.read_bytes())
    return good


# What other programs do differently, and why.
LIMITS = {
    # Lines under and over text are drawn with whole pixels by the browser.
    **{(name, "text"): 4.0 for name in ("Telchar", "MuPDF", "PDFium")},
    # Coarser steps of colour, and no smooth edges where a gradient begins again.
    ("MuPDF", "gradients"): 3.5, ("PDFium", "gradients"): 4.2,
}


def main(args):
    sys.stdout.reconfigure(encoding="utf-8")
    show = None
    if args[:1] == ["--show"]:
        show, args = args[1], args[2:]
    if args:
        return compare([pathlib.Path(arg) for arg in args], False, show, {})
    return compare(sorted((ROOT / "tests/fixtures/svg").glob("*.svg*")), True, show, LIMITS)


if __name__ == "__main__":
    sys.exit(0 if main(sys.argv[1:]) else 1)
