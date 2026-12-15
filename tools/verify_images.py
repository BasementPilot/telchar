"""Pixel check of examples/output/images.pdf (development tool).

Renders the page with MuPDF at 72 dpi and compares the centre of every image
pixel block with the expected RGBA (tests/fixtures/images/<name>.rgba)
composited over the checkerboard background. Tolerance 2 per channel.
"""
import sys
import fitz

PNGS = ["gray1", "gray2", "gray4", "gray8", "gray16", "rgb8", "rgb16", "rgba8", "rgba16", "graya8", "graya16",
        "palette2", "palette8", "palette_trns", "rgb_trns", "rgba8_interlaced", "gray1_interlaced"]
W, H, S = 13, 9, 8

def main():
    page = fitz.open("examples/output/images.pdf")[0]
    pix = page.get_pixmap(dpi=72, alpha=False)
    height = pix.height
    bad = 0
    for i, name in enumerate(PNGS):
        exp = open(f"tests/fixtures/images/{name}.rgba", "rb").read()
        col, row = i % 4, i // 4
        x0, y0 = 20 + col * 130, 620 - 100 - row * 100  # PDF coordinates of the image's lower-left
        for py in range(H):
            for px in range(W):
                # Image row 0 is at the top of the unit square (8.9.4).
                # Sample well inside a 4 pt checkerboard square, not on an edge.
                X = x0 + px * S + 2.5
                Y = y0 + (H - 1 - py) * S + 2.5
                got = pix.pixel(int(X), int(height - Y))
                r, g, b, a = exp[(py * W + px) * 4:(py * W + px) * 4 + 4]
                bg = round(255 * (0.6 if (int(X // 4) + int(Y // 4)) % 2 == 0 else 0.8))
                want = [round((c * a + bg * (255 - a)) / 255) for c in (r, g, b)]
                if any(abs(x - y) > 2 for x, y in zip(got, want)):
                    bad += 1
                    if bad <= 10:
                        print(f"DIFF {name} ({px},{py}): got {got}, want {want}")
        print(f"checked {name}")
    print("pixel mismatches:", bad)
    return 1 if bad else 0

if __name__ == "__main__":
    sys.exit(main())
