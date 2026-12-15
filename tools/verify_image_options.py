"""Pixel check of examples/output/image-options.pdf with MuPDF and PDFium
(development tool), or with a rendering of another engine:

    python -I tools/verify_image_options.py [<rendered page.png>]

The expected colours are computed here from the fixtures: values through
`Decode`, unmixed colours over the gray page, and linear or Display P3 samples as sRGB. The
entries that only concern printing are compared with pypdf.
"""
import sys

import fitz
import numpy as np
import pypdfium2
from PIL import Image
from pypdf import PdfReader

PATH = "examples/output/image-options.pdf"
FIXTURES = "tests/fixtures/images/"
W, H, S, HEIGHT, SCALE = 13, 9, 8, 420, 2
PAGE = np.array([178.5] * 3)


def fixture(name):
    return np.fromfile(f"{FIXTURES}{name}.rgba", np.uint8).reshape(H, W, 4).astype(float)


def encode(light):
    light = np.clip(light, 0, 1)
    return 255 * np.where(light <= 0.0031308, light * 12.92, 1.055 * light ** (1 / 2.4) - 0.055)


def decode(v):
    v = v / 255
    return np.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4)


def to_xyz(points, white=(0.3127, 0.3290)):
    xyz = lambda p: np.array([p[0] / p[1], 1, (1 - p[0] - p[1]) / p[1]])
    m = np.array([xyz(p) for p in points]).T
    return m * np.linalg.solve(m, xyz(white))


def expected():
    """The colours of every sample of the tiles that consist of 13 x 9."""
    gray8, palette, rgba = fixture("gray8"), fixture("palette2"), fixture("rgba8")
    colors = np.array([(255, 0, 0), (0, 160, 0), (0, 0, 255), (240, 200, 0)], float)
    index = np.array([[(x + y) % 4 for x in range(W)] for y in range(H)])
    assert (colors[index] == palette[..., :3]).all()
    alpha = rgba[..., 3:] / 255
    over = rgba[..., :3] * alpha + PAGE * (1 - alpha)
    srgb = to_xyz([(0.64, 0.33), (0.30, 0.60), (0.15, 0.06)])
    p3 = np.linalg.solve(srgb, to_xyz([(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)]))
    return {
        0: ("negative", 255 - gray8[..., :3], 2),
        1: ("indices", colors[3 - index], 2),
        4: ("black matte", over, 4),
        5: ("gray matte", over, 4),
        7: ("version for the screen", fixture("gray4")[..., :3], 2),
        8: ("sRGB", fixture("color_srgb")[..., :3], 4),
        9: ("linear", encode(fixture("color_linear")[..., 2::-1] / 255), 5),
        10: ("Display P3", encode(decode(fixture("color_p3")[..., :3]) @ p3.T), 6),
        11: ("linear gray", encode(fixture("gray_linear")[..., :3] / 255), 5),
    }


def renderings():
    if len(sys.argv) > 1:
        yield sys.argv[1], Image.open(sys.argv[1]).convert("RGB")
        return
    pix = fitz.open(PATH)[0].get_pixmap(matrix=fitz.Matrix(SCALE, SCALE), alpha=False)
    yield "MuPDF", Image.frombytes("RGB", (pix.width, pix.height), pix.samples)
    yield "PDFium", pypdfium2.PdfDocument(PATH)[0].render(scale=SCALE).to_pil().convert("RGB")


def check(engine, image):
    problems = []
    scale = image.height / HEIGHT
    color = lambda x, y: np.array(image.getpixel((int(x * scale), int((HEIGHT - y) * scale))), float)
    tile = lambda i: (20 + i % 4 * 130, HEIGHT - 100 - i // 4 * 100)

    def compare(name, got, want, tolerance):
        if abs(got - want).max() > tolerance:
            problems.append(f"{engine}, {name}: got {got}, want {np.round(want)}")

    for i, (name, samples, tolerance) in expected().items():
        if i >= 8 and len(sys.argv) > 1:
            # Other engines convert profiles approximately.
            tolerance = 90
        x0, y0 = tile(i)
        for y in range(H):
            for x in range(W):
                compare(f"{name} at {x}, {y}", color(x0 + (x + 0.5) * S, y0 + (H - y - 0.5) * S), samples[y, x], tolerance)

    # Two large samples; with transitions only if the engine honours the hint.
    edge = lambda i: color(tile(i)[0] + 46, tile(i)[1] + 36)
    compare("large samples", edge(2), np.zeros(3), 2)
    print(f"{engine}: {'smooth' if edge(3).max() > 5 else 'no'} transitions with Interpolate")

    jpeg = np.asarray(Image.open(FIXTURES + "rgb.jpg").convert("RGB"), float)
    x0, y0 = tile(6)
    for x in range(2, 38, 3):
        alpha = x / 39
        got = color(x0 + (x + 0.5) * 2.6, y0 + 72 - 12.5 * 3)
        compare(f"soft mask of a JPEG at {x}", got, jpeg[12, x] * alpha + PAGE * (1 - alpha), 14)

    cell = np.array([[(255, 0, 0), (0, 0, 255)], [(0, 128, 0), (255, 255, 0)]], float)
    x0, y0 = tile(12)
    for y in range(int(y0) + 8, int(y0) + 72, 8):
        for x in range(int(x0) + 8, int(x0) + 104, 8):
            # The pattern begins at the corner of the page.
            compare("pattern", color(x, y), cell[1 - y // 8 % 2, x // 8 % 2], 2)
    x0, y0 = tile(13)
    for y in range(2):
        for x in range(4):
            compare("glyph", color(x0 + 12 + 24 * x, y0 + 12 + 24 * y), 255 - cell[1 - y, x % 2], 2)
    return problems


def check_entries():
    page = PdfReader(PATH).pages[0]
    images = [o.get_object() for o in page["/Resources"]["/XObject"].values()]
    assert [i.get("/Interpolate") for i in images].count(True) == 1
    (base,) = [i for i in images if "/Alternates" in i]
    (version,) = base["/Alternates"]
    assert version["/DefaultForPrinting"] and version["/Image"]["/BitsPerComponent"] == 16
    assert base["/Intent"] == "/Perceptual"
    masks = [i["/SMask"].get_object() for i in images if "/SMask" in i]
    mattes = sorted([float(v) for v in m["/Matte"]] for m in masks if "/Matte" in m)
    assert mattes == [[0.0] * 3, [0.6] * 3], mattes
    for image in images:
        if "/DL" in image:
            assert image["/DL"] == len(image.get_data())


def main():
    check_entries()
    problems = [p for engine, image in renderings() for p in check(engine, image)]
    if problems:
        print("\n".join(problems[:20]))
    print("image options: ok" if not problems else f"image options: {len(problems)} differences")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
