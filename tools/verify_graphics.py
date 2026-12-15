"""Pixel check of examples/output/graphics.pdf (development tool)."""
import sys
import fitz

def main():
    page = fitz.open("examples/output/graphics.pdf")[0]
    pix = page.get_pixmap(dpi=72, alpha=False)
    h = pix.height
    at = lambda x, y: pix.pixel(int(x), int(h - y))
    checks = [
        ("axial start (red)", at(52, 325), (250, 0, 5)),
        ("axial middle", at(150, 325), (127, 0, 128)),
        ("axial end (blue)", at(248, 325), (5, 0, 250)),
        ("radial centre (white)", at(325, 325), (255, 255, 255)),
        ("radial half radius", at(350, 325), (51, 204, 51)),
        ("alpha 0.5 blue over white", at(100, 200), (127, 127, 255)),
        ("yellow alone", at(225, 200), (255, 255, 0)),
        ("multiply cyan x yellow = green", at(275, 200), (0, 255, 0)),
        ("cyan alone", at(325, 200), (0, 255, 255)),
        ("form copy 1 centre", at(70, 60), (255, 128, 0)),
        ("form copy 2 centre", at(180, 70), (255, 128, 0)),
        ("form copy 3 centre", at(290, 80), (255, 128, 0)),
        ("dash on", at(55, 20), (128, 0, 128)),
        ("dash gap", at(62, 20), (255, 255, 255)),
    ]
    bad = 0
    for name, got, want in checks:
        ok = all(abs(a - b) <= 6 for a, b in zip(got, want))
        bad += not ok
        print(("ok  " if ok else "FAIL"), f"{name}: got {got}, want {want}")
    return 1 if bad else 0

if __name__ == "__main__":
    sys.exit(main())
