"""Pixel check of examples/output/color.pdf (development tool).

Without arguments the pages are rendered with MuPDF. With a directory, the
PNG files color-p1.png ... written there by tools/render_windows.ps1 are
checked instead, without the features that engine does not implement.

Expected colours are computed here, independently of the library.
"""
import sys


def encode(v):
    """Linear light to an 8-bit sRGB value."""
    v = min(max(v, 0.0), 1.0)
    return round(255 * (12.92 * v if v <= 0.0031308 else 1.055 * v ** (1 / 2.4) - 0.055))


def lab(l, a, b):
    """CIE L*a*b* with white D50 to sRGB (Bradford-adapted matrix)."""
    m = (l + 16) / 116
    g = lambda t: t ** 3 if t >= 6 / 29 else 108 / 841 * (t - 4 / 29)
    x, y, z = 0.9642 * g(m + a / 500), g(m), 0.8249 * g(m - b / 200)
    return (
        encode(3.1338561 * x - 1.6168667 * y - 0.4906146 * z),
        encode(-0.9787684 * x + 1.9161415 * y + 0.0334540 * z),
        encode(0.0719453 * x - 0.2289914 * y + 1.4052427 * z),
    )


def rgb(*v):
    return tuple(round(255 * c) for c in v)


def mix(*parts):
    """Weighted mean of (weight, colour) pairs."""
    return tuple(round(sum(w * c[i] for w, c in parts)) for i in range(3))


WHITE, RED, GREEN, BLUE = (255, 255, 255), (255, 0, 0), (0, 255, 0), (0, 0, 255)
# Checks left out for the Windows engine (Windows 11 build 26300), which
# - leaves shading types 1, 4 and 5 blank (also in files not written by this
#   library) and interpolates the colours of Coons patches only roughly,
# - ignores isolation, knockout, soft-mask transfer functions and DefaultRGB,
# - converts images with ICC profiles other than sRGB and images in a
#   Separation space inexactly.
W = "Windows"

CHECKS = [
    (1, "ICCBased sRGB", (50, 50), rgb(0.2, 0.6, 0.9), ""),
    (1, "CalRGB gamma 2.2", (150, 50), tuple(encode(v ** 2.2) for v in (0.2, 0.6, 0.9)), ""),
    (1, "Lab", (250, 50), lab(60, 40, -30), ""),
    (1, "CalGray gamma 2.2", (350, 50), (encode(0.5 ** 2.2),) * 3, ""),
    (1, "Indexed over ICCBased", (50, 150), (0xB5, 0x73, 0x42), ""),
    (1, "Separation, full tint", (150, 150), lab(55, 35, 35), ""),
    (1, "Separation, half tint", (250, 150), lab(77.5, 17.5, 17.5), ""),
    (1, "DeviceN duotone", (350, 150), rgb(0.75, 0.375, 0), ""),
    (1, "image, exchanged primaries", (30, 250), BLUE, W),
    (1, "image, green sample", (70, 250), GREEN, W),
    (1, "palette image, exchanged primaries", (130, 250), RED, ""),
    (1, "tint image, full", (230, 250), lab(55, 35, 35), W),
    (1, "tint image, none", (270, 250), WHITE, W),
    (1, "DefaultRGB for rg", (350, 250), BLUE, W),
    (2, "coloured tiling, red square", (35, 35), RED, ""),
    (2, "coloured tiling, green square", (45, 45), rgb(0, 0.6, 0), ""),
    (2, "coloured tiling, gap", (45, 35), WHITE, ""),
    (2, "uncoloured tiling, first colour", (140, 40), rgb(0.8, 0, 0.4), ""),
    (2, "uncoloured tiling, second colour", (160, 40), rgb(0, 0.4, 0.8), ""),
    (2, "uncoloured tiling, gap", (150, 50), WHITE, ""),
    (2, "Type 1, calculator function", (230, 70), rgb(0.25, 0.75, 0.75), W),
    (2, "Type 1, sampled function", (370, 50), rgb(*[0.75 * 0.5] * 3), W),
    (2, "Type 4, lower triangle", (30, 130), mix((0.5, RED), (0.25, GREEN), (0.25, BLUE)), W),
    (2, "Type 4, diagonal", (50, 150), mix((0.5, GREEN), (0.5, BLUE)), W),
    (2, "Type 4, connected triangle", (70, 170), mix((0.5, WHITE), (0.25, GREEN), (0.25, BLUE)), W),
    (2, "Type 5 with function, t = 0.125", (120, 150), mix((0.5, RED), (0.5, WHITE)), W),
    (2, "Type 5 with function, t = 0.5", (150, 130), mix((0.5, WHITE), (0.5, BLUE)), W),
    (2, "Type 5 with function, t = 0.875", (180, 170), mix((0.5, BLUE), (0.5, GREEN)), W),
    (2, "Type 6, first patch", (220, 120), mix((0.5625, RED), (0.1875, GREEN), (0.0625, BLUE), (0.1875, WHITE)), W),
    (2, "Type 6, flag 1 patch", (220, 180), mix((0.0625, BLUE), (0.1875, GREEN), (0.1875, RED), (0.5625, WHITE)), W),
    (2, "Type 6, second flag 1 patch", (280, 180), mix((0.5625, GREEN), (0.1875, RED), (0.1875, RED), (0.0625, BLUE)), W),
    (2, "Type 6, flag 3 patch", (280, 120), mix((0.5625, GREEN), (0.1875, RED), (0.1875, WHITE), (0.0625, BLUE)), W),
    (2, "Type 7, quarter", (335, 150), mix((0.75, RED), (0.25, BLUE)), ""),
    (2, "Type 7, three quarters", (365, 135), mix((0.25, RED), (0.75, BLUE)), ""),
    (2, "axial in Lab, start", (12, 250), lab(50.2, 0, -39.5), ""),
    (2, "axial in Lab, middle", (200, 250), lab(70, 0, 10), ""),
    (2, "axial in Lab, end", (388, 250), lab(89.8, 0, 59.5), ""),
    (2, "background of an axial pattern", (15, 350), rgb(0, 0.5, 0), ""),
    (2, "axial pattern, middle", (50, 350), mix((0.5, RED), (0.5, BLUE)), ""),
    (3, "no group: red shows through", (50, 50), mix((0.25, WHITE), (0.25, RED), (0.5, BLUE)), ""),
    (3, "group at half opacity", (150, 50), mix((0.5, WHITE), (0.5, BLUE)), ""),
    (3, "knockout group", (250, 50), mix((0.5, WHITE), (0.5, BLUE)), W),
    (3, "group without knockout", (350, 50), mix((0.25, WHITE), (0.25, RED), (0.5, BLUE)), ""),
    (3, "Multiply in a non-isolated group", (50, 150), GREEN, ""),
    (3, "Multiply in an isolated group", (150, 150), (0, 255, 255), W),
    (3, "luminosity mask, quarter", (255, 172), (191,) * 3, ""),
    (3, "luminosity mask, three quarters", (345, 172), (64,) * 3, ""),
    (3, "inverse transfer function, quarter", (255, 128), (64,) * 3, W),
    (3, "inverse transfer function, three quarters", (345, 128), (191,) * 3, W),
    (3, "alpha mask, opaque", (30, 250), rgb(0, 0.5, 0), ""),
    (3, "alpha mask, half", (60, 250), mix((0.5, WHITE), (0.5, rgb(0, 0.5, 0))), ""),
    (3, "alpha mask, outside", (80, 250), WHITE, ""),
]


def main():
    windows = sys.argv[1] if len(sys.argv) > 1 else None
    if windows:
        from PIL import Image

        pages = [Image.open(f"{windows}/color-p{i}.png").convert("RGB") for i in (1, 2, 3)]
        at = lambda p, x, y: pages[p - 1].getpixel((x, 400 - y))
        # Windows treats ICC colours slightly differently from MuPDF.
        tolerance = 8
    else:
        import fitz

        pages = [p.get_pixmap(dpi=72, alpha=False) for p in fitz.open("examples/output/color.pdf")]
        at = lambda p, x, y: pages[p - 1].pixel(x, 400 - y)
        tolerance = 6
    bad = skipped = 0
    for page, name, (x, y), want, unsupported in CHECKS:
        if windows and unsupported:
            skipped += 1
            continue
        got = at(page, x, y)
        ok = all(abs(a - b) <= tolerance for a, b in zip(got, want))
        bad += not ok
        print("ok  " if ok else "FAIL", f"p{page} {name}: got {got}, want {want}")
    print(f"{len(CHECKS) - skipped - bad} ok, {bad} failed, {skipped} skipped")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
