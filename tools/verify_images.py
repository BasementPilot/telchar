"""Pixel check of examples/output/images.pdf (development tool).

Renders the page with MuPDF at 72 dpi, or reads a rendering of another engine,
and compares the centre of every image pixel block with the expected RGBA
(tests/fixtures/images/<name>.rgba) composited over the checkerboard background.
Images with the test profile, which exchanges red and blue, have to show
exchanged colours. JPEGs are compared with what Pillow decodes; masks with
their definition in the example.

Inline images are also read with pdfminer (pypdf 4 fails on palettes), and MuPDF writes the page
anew, which Telchar has to read (needs `cargo build -p telchar-cli`).

usage: python -I tools/verify_images.py [<rendered page.png>]
"""
import os
import subprocess
import sys
import tempfile

import fitz
from PIL import Image

PNGS = ["gray1", "gray2", "gray4", "gray8", "gray16", "rgb8", "rgb16", "rgba8", "rgba16", "graya8", "graya16",
        "palette2", "palette8", "palette_trns", "rgb_trns", "rgba8_interlaced", "gray1_interlaced",
        "rgb_icc", "palette_icc"]
JPEGS = ["gray.jpg", "rgb.jpg", "cmyk.jpg", "progressive.jpg", "icc.jpg", "plain_rgb.jpg"]
W, H, S = 13, 9, 8
HEIGHT = 920
INLINE = ["gray1.png", "rgb8.png", "rgb16.png", "palette2.png", "gray4.png", "rgb.jpg", "progressive.jpg"]
FIXTURES = "tests/fixtures/images/"


def tile(i):
    return 20 + i % 4 * 130, HEIGHT - 100 - i // 4 * 100


def background(x, y):
    return round(255 * (0.6 if (int(x // 4) + int(y // 4)) % 2 == 0 else 0.8))


def rendering():
    """A function from PDF coordinates to the colour there."""
    if len(sys.argv) > 1:
        image = Image.open(sys.argv[1]).convert("RGB")
        scale = image.height / HEIGHT
        return lambda x, y: image.getpixel((int(x * scale), int((HEIGHT - y) * scale)))
    pix = fitz.open("examples/output/images.pdf")[0].get_pixmap(dpi=72, alpha=False)
    return lambda x, y: pix.pixel(int(x), int(HEIGHT - y))


def swap(color):
    return color[2], color[1], color[0]


def read_inline():
    """Other programs find the inline images, and Telchar those of MuPDF."""
    from pdfminer.high_level import extract_pages
    from pdfminer.layout import LTImage

    path = "examples/output/images.pdf"

    def images(item):
        return [item] if isinstance(item, LTImage) else [i for k in getattr(item, "_objs", []) for i in images(k)]

    found = [i for page in extract_pages(path) for i in images(page)]
    sizes = [i.srcsize for i in found][-len(INLINE):]
    assert sizes == [(40, 24) if n.endswith("jpg") else (W, H) for n in INLINE], sizes
    for image, name in list(zip(found[-len(INLINE):], INLINE)):
        if name.endswith("jpg"):
            assert image.stream.get_rawdata().rstrip(b"\n") == open(FIXTURES + name, "rb").read(), name
    cli = os.path.abspath("target/debug/telchar" + (".exe" if os.name == "nt" else ""))
    with tempfile.TemporaryDirectory() as folder:
        rewritten = os.path.join(folder, "mupdf.pdf")
        doc = fitz.open(path)
        doc[0].clean_contents(sanitize=True)
        doc.save(rewritten)
        content = fitz.open(rewritten)[0].read_contents()
        assert content.count(b"BI /W") == len(INLINE), "MuPDF did not write inline images"
        result = subprocess.run([cli, "check", rewritten], capture_output=True, text=True, encoding="utf-8")
        problems = [line for line in result.stdout.splitlines() if line and "no problems" not in line]
        # MuPDF does not write the key Length of PDF 2.0.
        others = [line for line in problems if "Length (L) is required" not in line]
        # It loses the palette ("/CS/"), which it cannot read itself afterwards.
        assert len(others) == 1 and "inline image 4: the colour space  is not" in others[0], others
        print(f"Telchar reads the {len(INLINE)} inline images that MuPDF wrote")


def main():
    if len(sys.argv) == 1:
        read_inline()
    color = rendering()
    counts = {}
    # MuPDF converts colours exactly, other engines approximately.
    other = len(sys.argv) > 1

    def compare(name, x, y, want, tolerance):
        got = color(x, y)
        if any(abs(a - b) > tolerance for a, b in zip(got, want)):
            counts[name] = counts.get(name, 0) + 1
            if counts[name] <= 3:
                print(f"DIFF {name} at ({x}, {y}): got {got}, want {tuple(want)}")

    def blocks(i):
        """Places well inside of a square of the checkerboard."""
        x0, y0 = tile(i)
        for py in range(H):
            for px in range(W):
                # Image row 0 is at the top of the unit square (8.9.4).
                yield px, py, x0 + px * S + 2.5, y0 + (H - 1 - py) * S + 2.5

    inline = len(PNGS) + len(JPEGS) + 3
    pngs = list(enumerate(PNGS)) + [(inline + k, "inline " + n[:-4]) for k, n in enumerate(INLINE) if k and n.endswith("png")]
    jpegs = list(enumerate(JPEGS, len(PNGS))) + [(inline + k, n) for k, n in enumerate(INLINE) if n.endswith("jpg")]
    for i, name in pngs:
        exp = open(f"{FIXTURES}{name.split()[-1]}.rgba", "rb").read()
        profile = name.endswith("_icc") or name == "inline rgb8"
        for px, py, x, y in blocks(i):
            *rgb, a = exp[(py * W + px) * 4:(py * W + px) * 4 + 4]
            if name.endswith("_icc"):
                rgb = swap(rgb)
            compare(name, x, y, [round((c * a + background(x, y) * (255 - a)) / 255) for c in rgb],
                    (50 if other else 4) if profile else 2)
    for i, name in jpegs:
        # Readers convert CMYK in different ways.
        if name == "cmyk.jpg":
            continue
        image = Image.open(FIXTURES + name).convert("RGB")
        x0, y0 = tile(i)
        for py in range(1, 24, 2):
            for px in range(1, 40, 2):
                rgb = image.getpixel((px, py))
                compare(name, x0 + (px + 0.5) * 2.5, y0 + (24 - py - 0.5) * 2.5, swap(rgb) if name == "icc.jpg" else rgb,
                        30 if other and name == "icc.jpg" else 14)

    first = len(PNGS) + len(JPEGS)
    blue = (0, 0, 255)
    gray1, rgb8 = (open(f"{FIXTURES}{n}.rgba", "rb").read() for n in ("gray1", "rgb8"))
    for k, name in enumerate(["stencil mask", "inverse stencil mask", "explicit mask"]):
        x0, y0 = tile(first + k)
        for px, py, x, y in blocks(first + k):
            bg = [background(x, y)] * 3
            # The disc, in points from the upper left corner; not at its edge.
            dx, dy = x - x0 - 52, (y0 + 72 - y) - 36
            distance = (dx * dx + dy * dy) ** 0.5
            if k and abs(distance - 35) < 3:
                continue
            at = 4 * (py * W + px)
            want = [blue if gray1[at] == 0 else bg, bg if distance < 35 else blue, rgb8[at:at + 3] if distance < 35 else bg][k]
            compare(name, x, y, want, 2)
    for px, py, x, y in blocks(inline):
        compare("inline stencil mask", x, y, blue if gray1[4 * (py * W + px)] == 0 else [background(x, y)] * 3, 2)
    print("pixel mismatches:", counts or 0)
    return 1 if counts else 0


if __name__ == "__main__":
    sys.exit(main())
