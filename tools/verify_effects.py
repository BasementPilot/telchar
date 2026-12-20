"""Pixel check of examples/output/effects.pdf (development tool).

Edge or Chrome draws the same page with SVG and CSS: outlines of text, text filled with a gradient
or a picture, text along a path, and the filters grayscale, brightness, contrast and saturate of
CSS. MuPDF, PDFium and Telchar draw the PDF file. Bevels have no counterpart in browsers: their
light has to be at the upper left and their shade at the lower right, inside of the shapes. Then
every text has to be found as text.

usage: python -I tools/verify_effects.py [--show <folder>]
Before: cargo run -p telchar --example effects, and cargo build --release -p telchar-cli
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
import pypdf
from PIL import Image, ImageChops, ImageStat

PDF = "examples/output/effects.pdf"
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


def squares():
    image = Image.new("RGB", (100, 100))
    for y in range(100):
        for x in range(100):
            image.putpixel((x, y), (x // 20 * 51, y // 20 * 51, 40 if (x // 20 + y // 20) % 2 == 0 else 220))
    return image


def photo():
    image = Image.new("RGB", (90, 90))
    for y in range(90):
        for x in range(90):
            image.putpixel((x, y), (x * 255 // 89, y * 255 // 89, 255 - (x + y) * 255 // 178))
    return image


def page():
    font = url(Path("tests/fixtures/fonts/Inter-Regular.ttf").read_bytes(), "font/ttf")
    tile = png(squares())
    picture = png(photo())
    # Two colours: grey from the weights of grayscale(), then from the dark to the light colour.
    duotone = """<filter id="two" color-interpolation-filters="sRGB">
<feColorMatrix values=".2126 .7152 .0722 0 0 .2126 .7152 .0722 0 0 .2126 .7152 .0722 0 0 0 0 0 1 0"/>
<feComponentTransfer><feFuncR type="table" tableValues=".1 1"/><feFuncG type="table" tableValues=".05 .85"/>
<feFuncB type="table" tableValues=".3 .5"/></feComponentTransfer></filter>"""
    return f"""<!DOCTYPE html><style>
@font-face{{font-family:I;src:url({font})}} body{{margin:0;background:#f7f5eb;overflow:hidden}}
svg,img{{position:absolute;left:0;top:0}} text{{font-family:I;font-optical-sizing:none}}</style>
<svg width=400 height=500><defs>
<linearGradient id="g" gradientUnits="userSpaceOnUse" x1="210" x2="390"><stop offset="0" stop-color="rgb(10%,30%,90%)"/>
<stop offset="1" stop-color="rgb(90%,10%,20%)"/></linearGradient>
<pattern id="p" patternUnits="userSpaceOnUse" x="20" y="50" width="100" height="100">
<image href="{tile}" width="100" height="100"/></pattern>
<path id="curve" d="M30 250C120 160 280 160 370 250"/>{duotone}</defs>
<text x="20" y="70" font-size="44" fill="none" stroke="rgb(67%,7%,7%)" stroke-width="1.5" stroke-linejoin="round">Outline</text>
<text x="230" y="140" font-size="52" fill="rgb(100%,85%,30%)" stroke="rgb(10%,10%,30%)" stroke-width="2"
 stroke-linejoin="round">Both</text>
<text x="210" y="70" font-size="44" fill="url(#g)">Gradient</text>
<text x="20" y="140" font-size="52" fill="url(#p)">Picture</text>
<use href="#curve" fill="none" stroke="#b3b3b3" stroke-width=".5"/>
<text font-size="22" fill="rgb(10%,30%,20%)"><textPath href="#curve" startOffset="20">Text that follows a curve</textPath></text>
<image href="{picture}" x="200" y="395" width="90" height="90" filter="url(#two)"/></svg>
<img src="{picture}" style="left:10px;top:395px;width:90px">
<img src="{picture}" style="left:105px;top:395px;width:90px;filter:grayscale(1)">
<img src="{picture}" style="left:295px;top:395px;width:90px;filter:brightness(1.1) contrast(1.4) saturate(1.6)">"""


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
    try:
        import pypdfium2
        yield "PDFium", pypdfium2.PdfDocument(PDF)[0].render(scale=SCALE).to_pil().convert("RGB")
    except ImportError:
        print("  without PDFium")
    program = next((p for p in ("target/release/telchar.exe", "target/release/telchar", "target/debug/telchar.exe",
                                "target/debug/telchar") if os.path.exists(p)), None)
    out = folder / "telchar"
    out.mkdir()
    subprocess.run([os.path.abspath(program), "render", PDF, "--output", str(out / "p.png"), "--dpi", str(72 * SCALE)],
                   check=True, capture_output=True)
    yield "Telchar", Image.open(next(out.iterdir())).convert("RGB")


# What the browser shows the same way, in units from the upper left.
PARTS = {"outline": (15, 25, 200, 82), "gradient": (205, 25, 395, 82), "picture": (15, 92, 200, 152),
         "both": (225, 92, 370, 152), "curve": (25, 155, 375, 255), "photo": (12, 397, 98, 483),
         "grey": (107, 397, 193, 483), "two colours": (202, 397, 288, 483), "stronger": (297, 397, 383, 483)}

# What other programs do differently, and why: MuPDF draws thin outlines of glyphs darker.
LIMITS = {("MuPDF", "outline"): 4.0, ("MuPDF", "both"): 4.5}


def texts():
    """Every text, found by two readers."""
    problems = []
    wanted = ["Outline", "Both", "Gradient", "Picture", "Bevel", "Invisible text"]
    with fitz.open(PDF) as doc:
        found = doc[0].get_text()
        # Turned glyphs may come one by one.
        letters = "".join(found.split())
    reader = pypdf.PdfReader(PDF).pages[0].extract_text()
    for name, text in (("MuPDF", found), ("pypdf", reader)):
        for word in wanted:
            if word not in text:
                problems.append(f"{name} does not find {word!r}")
    if "Textthatfollowsacurve" not in letters:
        problems.append("MuPDF does not find the text along the curve")
    return problems


def bevels(image):
    """Light at the upper left and shade at the lower right of the plate, inside of it."""
    problems = []
    color = lambda x, y: image.getpixel((x * SCALE, y * SCALE))
    plate = (0.2 * 255, 0.4 * 255, 0.7 * 255)
    brightness = lambda c: sum(c) / 3
    middle, left, top = color(100, 330), color(22, 330), color(100, 292)
    right, bottom, outside = color(178, 330), color(100, 368), color(100, 380)
    if any(abs(a - b) > 6 for a, b in zip(middle, plate)):
        problems.append(f"the middle of the plate is {middle}")
    if not (brightness(left) > brightness(middle) + 30 and brightness(top) > brightness(middle) + 30):
        problems.append(f"no light at the upper left: {left} {top} {middle}")
    if not (brightness(right) < brightness(middle) - 30 and brightness(bottom) < brightness(middle) - 30):
        problems.append(f"no shade at the lower right: {right} {bottom} {middle}")
    if brightness(outside) < 240:
        problems.append(f"the bevel is outside of the plate: {outside}")
    return problems


def main():
    show = Path(sys.argv[2]) if sys.argv[1:2] == ["--show"] else None
    problems = texts()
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
            bad = [part for part, value in values.items() if value > LIMITS.get((name, part), LIMIT)]
            print(f"  {name}: " + " ".join(f"{part}={value:.2f}" for part, value in values.items()),
                  f"DIFFERENT: {bad}" if bad else "")
            problems += [f"{name}: {part} is different" for part in bad]
            problems += [f"{name}: {problem}" for problem in bevels(image)]
    for problem in problems:
        print(" ", problem)
    print("FAILED" if problems else "effects ok")
    sys.exit(bool(problems))


main()
