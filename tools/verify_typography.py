"""Checks examples/output/typography.pdf with independent readers
(development tool).

Run from the repository root after
`cargo run -p telchar --example typography`:

    python -I tools/verify_typography.py

Text as MuPDF, PDFium and pypdf extract it, pixels of MuPDF and PDFium, the
widths of the instances of the variable font, and what the embedded font
programs contain (fontTools).
"""
import io
import sys
import unicodedata

import fitz
import numpy as np
import pypdf
import pypdfium2
from fontTools.cffLib import CFFFontSet
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

PDF = "examples/output/typography.pdf"
INTER = "tests/fixtures/fonts/Inter-Regular.ttf"
WEIGHTS = [100, 250, 400, 650, 900]
LINES = [f"Weight {w}: Hamburgefonstiv" for w in WEIGHTS] + [
    "11:07 -> 14:30 (a) 3x4", "11:07 -> 14:30 (a) 3x4", "Illegal 0O1l 1/2 17/25", "1111 1234 tabular",
    "H2O with é and ä", "Words that are far apart, with Ω and Ж", "ÉIEIO", "affi baba"]
# Readers begin a new word or line at marks that are raised, whatever the file
# says, so this is compared without white space.
MARKS = "x\u0301q\u0323M\u0302\u0301T\u0308o"
ARABIC = "بببلا با"
failed = False


def check(what, ok, detail=""):
    global failed
    failed |= not ok
    print("ok  " if ok else "FAIL", what, "" if ok else detail)


def texts():
    with fitz.open(PDF) as doc:
        yield "MuPDF", doc[0].get_text()
    yield "PDFium", pypdfium2.PdfDocument(PDF)[0].get_textpage().get_text_range()
    yield "pypdf", pypdf.PdfReader(PDF).pages[0].extract_text()


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    for name, text in texts():
        # Wide spaces can count as more than one.
        text = unicodedata.normalize("NFC", text)
        lines = [" ".join(line.split()) for line in text.splitlines()]
        missing = [line for line in LINES if lines.count(line) < LINES.count(line)]
        check(f"text in {name}", not missing, f"{missing} {lines}")
        close = unicodedata.normalize("NFD", "".join(text.split()))
        check(f"marks in {name}", MARKS in close, ascii(close[-60:]))
        # pypdf does not know ReversedChars, but has the words in order.
        joined = " ".join(text.split())
        check(f"text from right to left in {name}", any(a in joined for a in ARABIC) or name == "pypdf", ascii(joined[-40:]))

    with fitz.open(PDF) as doc:
        pixels = doc[0].get_pixmap(dpi=288, colorspace=fitz.csGRAY)
        a = np.frombuffer(pixels.samples, np.uint8).reshape(pixels.h, pixels.stride)[:, :pixels.w].astype(int)
    b = np.asarray(pypdfium2.PdfDocument(PDF)[0].render(scale=4, grayscale=True).to_numpy()).astype(int)
    b = b.reshape(b.shape[0], b.shape[1])
    h, w = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
    # Areas of 24 by 24 pixels: the edges of glyphs may differ.
    h, w = h // 24, w // 24
    mean = [v[:h * 24, :w * 24].reshape(h, 24, w, 24).mean((1, 3)) for v in (a, b)]
    difference = np.abs(mean[0] - mean[1]).max()
    check("MuPDF and PDFium show the same", difference < 20 and mean[0].min() < 150, f"{difference}")

    reader = pypdf.PdfReader(PDF)
    fonts = reader.pages[0]["/Resources"]["/Font"]
    simple, stems = [], []
    for font in (fonts[k].get_object() for k in sorted(fonts, key=lambda k: (len(k), k))):
        descriptor = font.get("/FontDescriptor") or font["/DescendantFonts"][0].get_object()["/FontDescriptor"]
        descriptor = descriptor.get_object()
        if "/FontFile3" in descriptor:
            cff = CFFFontSet()
            cff.decompile(io.BytesIO(descriptor["/FontFile3"].get_object().get_data()), None)
            names = set(cff[0].CharStrings.keys())
            wanted = {str(n)[1:] for n in font["/Encoding"].get("/Differences", []) if isinstance(n, str)} \
                if not isinstance(font.get("/Encoding"), str) else set()
            check("glyphs of the CFF program", wanted <= names and ".notdef" in names, f"{wanted} {names}")
            continue
        program = TTFont(io.BytesIO(descriptor["/FontFile2"].get_object().get_data()))
        check(f"{font['/BaseFont']} is static", not {"fvar", "gvar", "HVAR", "avar"} & set(program.keys()))
        if font["/Subtype"] == "/TrueType":
            simple.append(font)
            stems.append(descriptor["/StemV"])
    inter = [instantiateVariableFont(TTFont(INTER), {"wght": w, "opsz": 32.0}) for w in WEIGHTS]
    for weight, instance in zip(WEIGHTS, inter):
        cmap, metrics = instance.getBestCmap(), instance["hmtx"]
        found = False
        for font in simple:
            first, widths = font["/FirstChar"], font["/Widths"]
            wrong = [c for c in "Weight:Hamburfonstiv"
                     if abs(float(widths[ord(c) - first]) - metrics[cmap[ord(c)]][0] * 1000 / 2048) > 0.6]
            found |= not wrong
        check(f"widths of weight {weight}", found)
    check("StemV grows with the weight", len(set(stems[:5])) == 5 and sorted(stems[:5]) == stems[:5], f"{stems}")
    sys.exit(failed)


main()
