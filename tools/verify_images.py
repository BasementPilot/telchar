"""Pixel check of examples/output/images.pdf (development tool).

Renders the page with MuPDF at 72 dpi, or reads a rendering of another engine,
and compares the centre of every image pixel block with the expected RGBA
(tests/fixtures/images/<name>.rgba) composited over the checkerboard background.
Images with the test profile, which exchanges red and blue, have to show
exchanged colours. JPEGs are compared with what Pillow decodes; masks with
their definition in the example.

usage: python -I tools/verify_images.py [<rendered page.png>]
"""
import sys
import fitz
from PIL import Image

PNGS = ["gray1", "gray2", "gray4", "gray8", "gray16", "rgb8", "rgb16", "rgba8", "rgba16", "graya8", "graya16",
        "palette2", "palette8", "palette_trns", "rgb_trns", "rgba8_interlaced", "gray1_interlaced",
        "rgb_icc", "palette_icc"]
JPEGS = ["gray.jpg", "rgb.jpg", "cmyk.jpg", "progressive.jpg", "icc.jpg", "plain_rgb.jpg"]
W, H, S = 13, 9, 8
HEIGHT = 720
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


def main():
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

    for i, name in enumerate(PNGS):
        exp = open(f"{FIXTURES}{name}.rgba", "rb").read()
        for px, py, x, y in blocks(i):
            *rgb, a = exp[(py * W + px) * 4:(py * W + px) * 4 + 4]
            if name.endswith("_icc"):
                rgb = swap(rgb)
            compare(name, x, y, [round((c * a + background(x, y) * (255 - a)) / 255) for c in rgb],
                    (50 if other else 4) if name.endswith("_icc") else 2)
    for i, name in enumerate(JPEGS, len(PNGS)):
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
    print("pixel mismatches:", counts or 0)
    return 1 if counts else 0


if __name__ == "__main__":
    sys.exit(main())
