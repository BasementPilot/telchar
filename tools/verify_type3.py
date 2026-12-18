"""Independent check of the Type 3 font example (development tool only): text
with MuPDF, pypdf and pdfminer; colours, shapes and positions in the page
rendered by MuPDF or another engine.

usage: python -I tools/verify_type3.py [<page rendered by another engine>]
"""
import io
import sys

import fitz
from PIL import Image
from pdfminer.high_level import extract_text
from pypdf import PdfReader

PATH = "examples/output/type3.pdf"
HEIGHT = 419.53
LETTERS = {
    "T": "1F 04 04 04 04 04 04", "E": "1F 10 10 1E 10 10 1F", "L": "10 10 10 10 10 10 1F",
    "C": "0E 11 10 10 10 11 0E", "H": "11 11 11 1F 11 11 11", "A": "0E 11 11 1F 11 11 11",
    "R": "1E 11 11 1E 14 12 11",
}


def main():
    doc = fitz.open(PATH)
    page = doc[0]
    if len(sys.argv) > 1:
        image = Image.open(sys.argv[1]).convert("RGB")
    else:
        pixmap = page.get_pixmap(matrix=fitz.Matrix(3, 3))
        image = Image.open(io.BytesIO(pixmap.tobytes("png"))).convert("RGB")
    scale = image.width / page.rect.width

    def expect(x, y, color, what, tolerance=12):
        found = image.getpixel((int(x * scale), int((HEIGHT - y) * scale)))
        assert all(abs(f - 255 * c) <= tolerance for f, c in zip(found, color)), (what, x, y, found, color)

    # The example of the standard: squares in the colours of the text.
    for i, color in enumerate([(0.2, 0.8, 0), (0.8, 0.2, 0), (0.8, 0.8, 0.2)]):
        expect(40 + 80 * i + 15, 315, color, "square")
        expect(80 + 80 * i + 15, 310, (0.2, 0.6, 0.8), "triangle")
        expect(80 + 80 * i + 2, 325, (1, 1, 1), "beside the triangle")
    # Every pixel of the bitmap font, 6 units each.
    for i, letter in enumerate("TELCHAR"):
        for row, bits in enumerate(bytes.fromhex(LETTERS[letter])):
            for column in range(5):
                on = bits >> (4 - column) & 1
                expect(40 + 36 * i + 6 * column + 3, 225 + 6 * (6 - row) + 3, (0, 0, 0) if on else (1, 1, 1), letter)
    # A key with text, a photo, a key.
    for x in (40, 172):
        expect(x + 3, 98, (0.15, 0.2, 0.3), "key")
        box = [int(v * scale) for v in (x + 5, HEIGHT - 140, x + 55, HEIGHT - 110)]
        light = sum(min(p) > 200 for p in image.crop(box).getdata()) / ((box[2] - box[0]) * (box[3] - box[1]))
        assert 0.1 < light < 0.5, ("label of the key", light)
    expect(106 + 1, 154, (0, 0, 0), "photo")
    expect(106 + 58, 96, (1, 1, 1), "photo")

    expected = ["ababab", "TELCHAR", "HÜTTE ACHT", "⎋🖼⎋"]
    texts = {"MuPDF": page.get_text(), "pypdf": PdfReader(PATH).pages[0].extract_text(), "pdfminer": extract_text(PATH)}
    for reader, text in texts.items():
        for word in expected:
            assert word in text, (reader, word, text)
    # Advances and word spacing: 6 pixels a letter, 4 for the space, 16/8 units each.
    spans = [s for b in page.get_text("rawdict")["blocks"] for l in b["lines"] for s in l["spans"]]
    chars = [c for s in spans for c in s["chars"] if s["origin"][0] >= 239 and abs(s["origin"][1] - (HEIGHT - 190)) < 1]
    found = {c["origin"][0] for c in chars if c["c"] in "HA"}
    for x in (240, 240 + 5 * 12 + 8 + 40):
        assert any(abs(x - f) < 0.1 for f in found), (x, found)
    print("ok: colours, 245 pixels of the bitmap font, text in 3 programs")


if __name__ == "__main__":
    main()
