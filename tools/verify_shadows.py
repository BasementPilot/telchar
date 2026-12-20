"""Pixel check of examples/output/shadows.pdf (development tool).

Edge or Chrome draws the same page with the filters of CSS, and MuPDF, PDFium and Telchar
draw the PDF file. Then every text has to be found as text.

usage: python -I tools/verify_shadows.py [--show <folder>]
"""
import base64
import io
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import fitz
from PIL import Image, ImageChops, ImageStat

PDF = "examples/output/shadows.pdf"
SCALE = 2
LIMIT = 2.5
BROWSERS = ["C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
            "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
            "C:/Program Files/Google/Chrome/Application/chrome.exe"]


def url(data, kind):
    return f"data:{kind};base64,{base64.b64encode(data).decode()}"


def png(image):
    out = io.BytesIO()
    image.save(out, "png")
    return url(out.getvalue(), "image/png")


def page():
    ring, squares = Image.new("RGBA", (100, 100)), Image.new("RGB", (100, 100))
    for y in range(100):
        for x in range(100):
            distance = ((x - 49.5) ** 2 + (y - 49.5) ** 2) ** 0.5
            ring.putpixel((x, y), (230, 60 + x, 40, int(min(max(14 - abs(distance - 34), 0), 1) * 255)))
            squares.putpixel((x, y), (x // 20 * 51, y // 20 * 51, 40 if (x // 20 + y // 20) % 2 == 0 else 220))
    font = url(Path("tests/fixtures/fonts/Inter-Regular.ttf").read_bytes(), "font/ttf")
    wave = "M225 160C255 80 275 200 305 120"
    # The radii of CSS are like the softness; those of SVG are half of it.
    return f"""<!DOCTYPE html><style>
@font-face{{font-family:I;src:url({font})}} body{{margin:0;background:#edf2fa;overflow:hidden}}
div,svg,img{{position:absolute}} .t{{font:48px/1 I;font-optical-sizing:none;color:#1a4080;white-space:nowrap}}</style>
<svg width=400 height=500><text x=30 y=60 class=t fill="#1a4080" style="text-shadow:3px 3px 5px #0008">Soft shadows</text></svg>
<div style="left:30px;top:100px;width:150px;height:80px;background:#fff;box-shadow:0 4px 12px #0006"></div>
<div style="left:210px;top:90px;width:170px;height:100px;background:#1a1a1a"></div>
<svg width=400 height=500><g style="filter:drop-shadow(0 0 7px rgb(51,255,128))"><path d="{wave}" fill=none
 stroke=#fff stroke-width=3 /><circle cx=345 cy=140 r=18 fill=#fff /></g></svg>
<div style="left:30px;top:210px;width:150px;height:90px;background:#ffcc4d;box-shadow:inset 4px 4px 10px #0008"></div>
<div style="left:225px;top:210px;width:140px;height:90px;border-radius:50%;background:#991a33;
 box-shadow:inset 0 0 16px #fff"></div>
<img src="{png(ring)}" style="left:30px;top:340px;filter:drop-shadow(5px 5px 4px #0008)">
<div style="left:270px;top:340px;width:100px;height:100px;overflow:hidden"><img src="{png(squares)}"
 style="left:0;top:0;filter:blur(4px)"></div>"""


def browser(folder):
    program = next((b for b in BROWSERS if os.path.exists(b)), None) or shutil.which("chrome")
    if not program:
        sys.exit("needs Edge or Chrome")
    html, out = folder / "page.html", folder / "browser.png"
    html.write_text(page(), encoding="utf-8")
    subprocess.run([program, "--headless=new", "--disable-gpu", f"--screenshot={out}", "--hide-scrollbars",
                    f"--force-device-scale-factor={SCALE}", "--window-size=400,500", f"--user-data-dir={folder / 'p'}",
                    html.as_uri()], check=True, capture_output=True, timeout=60)
    return Image.open(out).convert("RGB")


def renderings(folder):
    with fitz.open(PDF) as doc:
        pixels = doc[0].get_pixmap(matrix=fitz.Matrix(SCALE, SCALE))
        yield "MuPDF", Image.frombytes("RGB", (pixels.width, pixels.height), pixels.samples)
        assert "Soft shadows" in doc[0].get_text(), "the text is missing"
    try:
        import pypdfium2
        yield "PDFium", pypdfium2.PdfDocument(PDF)[0].render(scale=SCALE).to_pil().convert("RGB")
    except ImportError:
        print("  without PDFium")
    program = next((p for p in ("target/release/telchar.exe", "target/release/telchar", "target/debug/telchar.exe",
                                "target/debug/telchar") if os.path.exists(p)), None)
    out = folder / "telchar"
    out.mkdir()
    subprocess.run([os.path.abspath(program), "render", PDF, "--output", str(out / "p.png"), "--dpi", str(72 * SCALE)], check=True,
                   capture_output=True)
    yield "Telchar", Image.open(next(out.iterdir())).convert("RGB")


# What the pictures show, in units from the upper left. The soft edges have no filter of CSS, and
# blurred pictures of CSS have transparent edges.
PARTS = {"text": (20, 0, 400, 80), "card": (10, 85, 200, 205), "glow": (210, 90, 380, 190), "inside": (20, 205, 190, 305),
         "light": (220, 205, 370, 305), "ring": (20, 330, 145, 460), "blurred": (284, 354, 356, 426)}


def main():
    show = Path(sys.argv[2]) if sys.argv[1:2] == ["--show"] else None
    failed = False
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        folder = Path(folder)
        expected = browser(folder)
        if show:
            show.mkdir(exist_ok=True)
            expected.save(show / "browser.png")
        for name, image in renderings(folder):
            if show:
                image.save(show / f"{name}.png")
            values = {}
            for part, box in PARTS.items():
                box = [v * SCALE for v in box]
                difference = ImageChops.difference(expected.crop(box), image.crop(box))
                values[part] = sum(ImageStat.Stat(difference).mean) / 3
            bad = [part for part, value in values.items() if value > LIMIT]
            print(f"  {name}: " + " ".join(f"{part}={value:.2f}" for part, value in values.items()),
                  f"DIFFERENT: {bad}" if bad else "")
            failed |= bool(bad)
    print("FAILED" if failed else "ok")
    sys.exit(failed)


main()
