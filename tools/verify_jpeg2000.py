"""Pixel check of examples/output/jpeg2000.pdf with MuPDF and PDFium (development
tool), or with a rendering of another engine:

    python -I tools/verify_jpeg2000.py [<rendered page.png>]

The expected pixels are the fixtures. CMYK is not compared, as each engine
converts it in its own way. Neither is premultiplied opacity in the files: PDFium
and Windows ignore it, MuPDF multiplies again; but the redacted image has
it in a form that they know. PDFium applies other opacity in the files twice.
"""
import sys

import fitz
import numpy as np
import pypdfium2
from PIL import Image
from pypdf import PdfReader

PATH = "examples/output/jpeg2000.pdf"
WIDTH, HEIGHT, PIXEL, SCALE = 580, 400, 2, 2
BACKGROUND = np.array([204, 229.5, 255])
failed = []


def check(name, ok):
    print("ok  " if ok else "FAIL", name)
    if not ok:
        failed.append(name)


def fixture(name):
    return np.fromfile(f"tests/fixtures/jpx/{name}.bin", "<i2").reshape(-1, 47, 61).transpose(1, 2, 0).astype(float)


def expected():
    gray = fixture("region")
    ycc = fixture("sycc") - (0, 128, 128)
    matrix = np.array([(1, 0, 1.402), (1, -0.344136, -0.714136), (1, 1.772, 0)])
    plain, mixed = fixture("opacity"), fixture("premultiplied")
    over = lambda image: image[..., :3] + BACKGROUND * (1 - image[..., 3:] / 255)
    # The mark is black.
    redacted, redacted_mixed = fixture("changes"), over(mixed)
    for image in (redacted, redacted_mixed):
        image[10:30, 10:30] = 0
    return [
        ("lossless", fixture("openjpeg-lossless")),
        ("lossy", fixture("openjpeg-lossy")),
        ("gray", gray.repeat(3, 2)),
        ("sYCC", (ycc @ matrix.T).clip(0, 255)),
        None,
        ("opacity", over(np.dstack([plain[..., :3] * plain[..., 3:] / 255, plain[..., 3]]))),
        ("premultiplied opacity", over(mixed)),
        ("palette of the document", np.dstack([gray, gray, 128 - gray // 2])),
        ("redacted", redacted),
        ("redacted, premultiplied", redacted_mixed),
    ]


def compare(engine, page, scale=SCALE):
    """`page`: an array with `scale` pixels for each point."""
    step = int(PIXEL * scale)
    for i, item in enumerate(expected()):
        if item is None:
            continue
        name, image = item
        if name == "premultiplied opacity" or engine == "PDFium" and name == "opacity":
            continue
        left, top = int((20 + i % 4 * 140) * scale), int((40 + i // 4 * 120) * scale)
        h, w = image.shape[:2]
        seen = page[top + step // 2:top + h * step:step, left + step // 2:left + w * step:step, :3].astype(float)
        difference = abs(seen - image).max(axis=2)
        wrong = int((difference > 6).sum())
        check(f"{engine}: {name} ({wrong} of {h * w} pixels differ, at most by {difference.max():.0f})", wrong == 0)


def main():
    if len(sys.argv) > 1:
        image = Image.open(sys.argv[1]).convert("RGB")
        size = (WIDTH * SCALE, HEIGHT * SCALE)
        compare(sys.argv[1], np.array(image if image.size == size else image.resize(size, Image.BOX)))
    else:
        # It smooths enlarged JPEG 2000 images. So one pixel is one of the page here.
        page = fitz.open(PATH)[0].get_pixmap(matrix=fitz.Matrix(1 / PIXEL, 1 / PIXEL), alpha=False)
        compare("MuPDF", np.frombuffer(page.samples, np.uint8).reshape(page.height, page.width, 3), 1 / PIXEL)
        page = pypdfium2.PdfDocument(PATH)[0].render(scale=SCALE, rev_byteorder=True)
        compare("PDFium", page.to_numpy())
        images = [x.get_object() for x in PdfReader(PATH).pages[0]["/Resources"]["/XObject"].values()]
        count = sum(i.get("/Filter") == "/JPXDecode" for i in images)
        check("eight JPEG 2000 files, and two images that are none any more", (count, len(images)) == (8, 10))
    sys.exit(bool(failed))


main()
