"""Compares glyphs with colours in PDF files of Telchar with the same glyphs
drawn from the font by others (development tool).

Usage: python -I tools/verify_color_glyphs.py [--show <folder>] [<font> <text>...]

Before: cargo build --release -p telchar-cli -p telchar-document --example color_glyphs --bin telchar
(or both in the debug profile). Requires PyMuPDF, pypdfium2, fontTools and Pillow; the
fonts are drawn by FreeType (through Pillow: COLR version 0, CBDT, sbix) and by
Edge or Chrome, if there is one (all formats, SVG as images; the variable BROWSER names the
program). With a font, each text is one cell.
"""
import base64
import html
import os
import pathlib
import subprocess
import sys
import tempfile

import fitz
import pypdfium2
from fontTools.ttLib import TTFont
from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont, ImageStat

ROOT = pathlib.Path(__file__).resolve().parent.parent
FONTS = ROOT / "tests/fixtures/fonts"
SCALE = 3
PLACES = ["C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
          "C:/Program Files/Google/Chrome/Application/chrome.exe", "/usr/bin/chromium", "/usr/bin/google-chrome",
          "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"]
# The mean difference of a cell, of 255, that is still only another smoothing.
LIMIT = 5.0


def program(name):
    for profile in ("release", "debug"):
        for folder in (ROOT / "target" / profile, ROOT / "target" / profile / "examples"):
            for path in (folder / name, folder / (name + ".exe")):
                if path.exists():
                    return str(path)
    sys.exit(f"{name} is missing; see the first lines of this program")


def browser():
    named = os.environ.get("BROWSER")
    return named or next((place for place in PLACES if os.path.exists(place)), None)


def from_svg(font, texts):
    """Cells with the images of the table `SVG `, which browsers do not show as text."""
    loaded = TTFont(str(font))
    characters, order = loaded.getBestCmap(), loaded.getReverseGlyphMap()
    colors = loaded["CPAL"].palettes[0] if "CPAL" in loaded else []
    style = "".join(f"--color{i}:rgba({c.red},{c.green},{c.blue},{c.alpha / 255});" for i, c in enumerate(colors))
    units = loaded["head"].unitsPerEm
    for i, text in enumerate(texts):
        glyph = order[characters[ord(text)]]
        data = next((d.data for d in loaded["SVG "].docList if d.startGlyphID <= glyph <= d.endGlyphID), "")
        root = data[data.index("<svg"):]
        attributes = f'<svg width="{units}" height="{units}" overflow="visible"'
        # Others are only hidden; text is never shown.
        hidden = f"[id^=glyph]:not(#glyph{glyph}){{display:none}}text{{display:none}}"
        whole = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{-units / 10} {-units} {1.2 * units} {1.2 * units}" '
                 f'style="{style}color:rgb(0,51,204);fill:currentColor"><style>{hidden}</style>{attributes}{root[4:]}</svg>')
        address = "data:image/svg+xml;base64," + base64.b64encode(whole.encode()).decode()
        yield f'<image x="{i % 10 * 60}" y="{i // 10 * 60}" width="60" height="60" href="{address}"/>'


def by_browser(exe, font, weight, texts, size, folder):
    style = f"font-variation-settings:'wght' {weight};" if weight else ""
    cells = "".join(
        f'<text x="{i % 10 * 60 + 5}" y="{i // 10 * 60 + 50}">{html.escape(text)}</text>' for i, text in enumerate(texts))
    if "SVG " in TTFont(str(font), lazy=True):
        cells = "".join(from_svg(font, texts))
    (folder / "page.html").write_text(
        f"<!doctype html><meta charset=utf-8><style>@font-face{{font-family:T;src:url('{pathlib.Path(font).as_uri()}')}}"
        f"body{{margin:0;background:#fff}}svg{{display:block}}text{{font:50px T;fill:rgb(0,51,204);{style}}}</style>"
        f'<svg width="{size[0]}" height="{size[1]}">{cells}</svg>', encoding="utf-8")
    picture = folder / "page.png"
    subprocess.run([exe, "--headless=new", "--disable-gpu", "--no-first-run", "--disable-background-networking",
                    "--allow-file-access-from-files", f"--user-data-dir={folder / 'profile'}", "--hide-scrollbars",
                    f"--force-device-scale-factor={SCALE}", f"--window-size={size[0]},{max(size[1], 400)}",
                    "--virtual-time-budget=3000", f"--screenshot={picture}", (folder / "page.html").as_uri()],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=90, check=False)
    if not picture.exists():
        return None
    return Image.open(picture).convert("RGB").crop((0, 0, size[0] * SCALE, size[1] * SCALE))


def by_freetype(font, texts, size, ppem):
    """Draws with the size that the font has pictures for."""
    out = Image.new("RGB", (size[0] * SCALE, size[1] * SCALE), "white")
    loaded = ImageFont.truetype(str(font), ppem or 50 * SCALE, layout_engine=ImageFont.Layout.BASIC)
    factor = 50 * SCALE / (ppem or 50 * SCALE)
    for i, text in enumerate(texts):
        cell = Image.new("RGB", (round(60 * SCALE / factor), round(60 * SCALE / factor)), "white")
        at = (5 * SCALE / factor, 50 * SCALE / factor)
        ImageDraw.Draw(cell).text(at, text, font=loaded, fill=(0, 51, 204), anchor="ls", embedded_color=True)
        out.paste(cell.resize((60 * SCALE, 60 * SCALE), Image.Resampling.BOX), (i % 10 * 60 * SCALE, i // 10 * 60 * SCALE))
    return out


def compare(font, texts, weight, limits, show, freetype=None, with_browser=True):
    """Whether all cells are the same; `limits` has other limits for texts."""
    good = True
    size = (620, 60 * ((len(texts) + 9) // 10))
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as name:
        folder = pathlib.Path(name)
        pdf = folder / "glyphs.pdf"
        made = subprocess.run([program("color_glyphs"), str(font), str(pdf), str(weight), *texts], capture_output=True, text=True,
                              encoding="utf-8")
        if made.returncode:
            print(f"{font}: {made.stderr.strip()}")
            return False
        subprocess.run([program("telchar"), "render", str(pdf), "--dpi", str(72 * SCALE), "--output",
                        str(folder / "telchar.png")], check=True, stdout=subprocess.DEVNULL)
        with fitz.open(pdf) as doc:
            pixels = doc[0].get_pixmap(matrix=fitz.Matrix(SCALE, SCALE))
            found = [word for line in doc[0].get_text().splitlines() for word in line.split()]
            mupdf = Image.frombytes("RGB", (pixels.width, pixels.height), pixels.samples)
        wanted = [word for text in texts for word in text.split()]
        if sorted("".join(found)) != sorted("".join(wanted)):
            print(f"  other text: {found}")
            good = False
        doc = pypdfium2.PdfDocument(str(pdf))
        pictures = {"Telchar": Image.open(folder / "telchar.png").convert("RGB"), "MuPDF": mupdf,
                    "PDFium": doc[0].render(scale=SCALE).to_pil().convert("RGB")}
        doc.close()
        references = {}
        exe = browser()
        if exe and with_browser:
            references["browser"] = by_browser(exe, font, weight, texts, size, folder)
        if freetype is not None:
            references["FreeType"] = by_freetype(font, texts, size, freetype)
        for reference, expected in references.items():
            if expected is None:
                print(f"  the {reference} drew nothing")
                good = False
                continue
            for name, picture in pictures.items():
                worst, sum_of_all, bad = 0.0, 0.0, []
                a, b = (p.filter(ImageFilter.BoxBlur(1)) for p in (expected, picture))
                for i, text in enumerate(texts):
                    box = [v * SCALE for v in (i % 10 * 60, i // 10 * 60, i % 10 * 60 + 60, i // 10 * 60 + 60)]
                    value = sum(ImageStat.Stat(ImageChops.difference(a.crop(box), b.crop(box))).mean) / 3
                    worst, sum_of_all = max(worst, value), sum_of_all + value
                    if value > limits.get((name, text), LIMIT):
                        bad.append(f"{hex(ord(text[0])) if 0xE000 <= ord(text[0]) <= 0xF8FF else text}={value:.1f}")
                good &= not bad
                print(f"  {reference} and {name}: mean {sum_of_all / len(texts):.2f}, worst {worst:.2f}"
                      + (f"; different: {' '.join(bad)}" if bad else ""))
        if show:
            os.makedirs(show, exist_ok=True)
            for name, picture in {**references, **pictures}.items():
                if picture:
                    picture.save(pathlib.Path(show) / f"{pathlib.Path(font).stem}-{weight}-{len(texts)}-{name}.png")
    return good


def main(args):
    sys.stdout.reconfigure(encoding="utf-8")
    show = None
    if args[:1] == ["--show"]:
        show, args = args[1], args[2:]
    if args:
        return compare(args[0], args[1:], 0, {}, show)
    good = True
    color = FONTS / "TelcharTestColor.ttf"
    # Without Y, which PDF cannot express.
    letters = [chr(c) for c in range(0x41, 0x5B) if chr(c) != "Y"]
    modes = [chr(0xE000 + i) for i in range(28) if i != 12]
    # MuPDF gives a glyph of a Type 3 font black instead of the colour of the text.
    black = {("MuPDF", "A"): 20.0}
    for weight in (0, 900):
        print(f"COLR, weight {weight or 400}")
        good &= compare(color, letters + modes, weight, black, show)
    print("COLR version 0")
    good &= compare(color, ["A"], 0, black, show, freetype=0, with_browser=False)
    for name in ("Sbix", "Strikes"):
        print(name)
        good &= compare(FONTS / f"TelcharTest{name}.ttf", ["A", "B"], 0, {}, show, freetype=20, with_browser=False)
        # Browsers do not know that a picture can be that of another glyph.
        good &= compare(FONTS / f"TelcharTest{name}.ttf", ["A"], 0, {}, show)
    print("SVG")
    good &= compare(FONTS / "TelcharTestSvg.ttf", list("ABCDEF"), 0, {}, show)
    return good


if __name__ == "__main__":
    sys.exit(0 if main(sys.argv[1:]) else 1)
