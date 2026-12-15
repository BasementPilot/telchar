"""Pixel check of examples/output/scans.pdf with MuPDF and PDFium (development
tool), or with a rendering of another engine:

    python -I tools/verify_scans.py [<rendered page.png>]

The expected pixels are the fixtures. The data of the facsimile images are also
decoded with libtiff (Pillow), which does not know PDF.
"""
import io
import sys

import fitz
import numpy as np
import pypdfium2
from PIL import Image
from pypdf import PdfReader

PATH = "examples/output/scans.pdf"
HEIGHT, PIXEL, SCALE = 440, 0.75, 4
failed = []


def check(name, ok):
    print("ok  " if ok else "FAIL", name)
    if not ok:
        failed.append(name)


def fixture(name, width):
    data = np.fromfile(f"tests/fixtures/jbig2/{name}.bin", np.uint8)
    return np.unpackbits(data.reshape(-1, (width + 7) // 8), axis=1)[:, :width]


def expected():
    pages = fixture("pages", 360)
    first, second, white = pages[:80], pages[80:], np.array([255, 255, 255])
    gray = lambda image: image[..., None] * white
    two = lambda image, black, other: np.where(image[..., None] == 0, black, other)
    return [
        ("JBIG2, page 1", gray(first)),
        ("JBIG2, page 2", gray(second)),
        ("Group 4", gray(first)),
        ("Group 3", gray(first)),
        ("two colours", two(second, (0, 0, 160), (255, 240, 190))),
        ("stencil mask", two(first, (178.5, 0, 0), (216.75, 242.25, 216.75))),
        ("halftone", gray(fixture("waves", 360))),
        ("inline image", gray(first)),
    ]


def compare(engine, page):
    """`page`: an array with SCALE pixels for each point. A pixel of the images has 3 x 3 of these."""
    step = int(PIXEL * SCALE)
    for i, (name, image) in enumerate(expected()):
        left, top = int((20 + i % 2 * 290) * SCALE), int((40 + i // 2 * 100) * SCALE)
        h, w = image.shape[:2]
        seen = page[top + step // 2:top + h * step:step, left + step // 2:left + w * step:step, :3].astype(float)
        wrong = int((abs(seen - image).max(axis=2) > 6).sum())
        check(f"{engine}: {name} ({wrong} of {h * w} pixels differ)", wrong == 0)


def tiff(data, params, width, height):
    """A TIFF file with facsimile data."""
    k = params.get("/K", 0)
    entries = [(256, width), (257, height), (258, 1), (259, 4 if k < 0 else 3), (262, 0), (273, 8), (277, 1),
               (278, height), (279, len(data)), (292 if k >= 0 else 293, int(k > 0))]
    start = 8 + len(data) + len(data) % 2
    out = b"II*\0" + start.to_bytes(4, "little") + data + bytes(len(data) % 2) + len(entries).to_bytes(2, "little")
    for tag, value in sorted(entries):
        out += tag.to_bytes(2, "little") + (4).to_bytes(2, "little") + (1).to_bytes(4, "little") + value.to_bytes(4, "little")
    with Image.open(io.BytesIO(out + bytes(4))) as image:
        return np.array(image.convert("L")) // 255


def main():
    if len(sys.argv) > 1:
        image = Image.open(sys.argv[1]).convert("RGB")
        size = (600 * SCALE, HEIGHT * SCALE)
        compare(sys.argv[1], np.array(image if image.size == size else image.resize(size, Image.BOX)))
    else:
        page = fitz.open(PATH)[0].get_pixmap(matrix=fitz.Matrix(SCALE, SCALE), alpha=False)
        compare("MuPDF", np.frombuffer(page.samples, np.uint8).reshape(page.height, page.width, 3))
        page = pypdfium2.PdfDocument(PATH)[0].render(scale=SCALE, rev_byteorder=True)
        compare("PDFium", page.to_numpy())
        first, count, globals_ = fixture("pages", 360)[:80], 0, set()
        for name, item in PdfReader(PATH).pages[0]["/Resources"]["/XObject"].items():
            image, params = item.get_object(), item.get_object().get("/DecodeParms", {})
            if image["/Filter"] == "/CCITTFaxDecode":
                count += 1
                seen = tiff(image._data, params, image["/Width"], image["/Height"])
                check(f"libtiff: {name}", (seen == first).all())
            elif "/JBIG2Globals" in params:
                globals_.add(params.raw_get("/JBIG2Globals").idnum)
        check("two facsimile images", count == 2)
        check("one stream of global segments", len(globals_) == 1)
    sys.exit(bool(failed))


main()
