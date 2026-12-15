"""Generates tests/fixtures/fonts/TelcharTestCFF.otf (development tool).

A tiny OpenType font with CFF outlines, created from scratch for Telchar's
tests (no third-party font data). Requires fontTools. Glyphs: .notdef, space,
A (triangle), B (two boxes), O (diamond), period; distinct advance widths.
"""
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.t2CharStringPen import T2CharStringPen

def charstring(width, contours):
    pen = T2CharStringPen(width, None)
    for contour in contours:
        pen.moveTo(contour[0])
        for p in contour[1:]:
            pen.lineTo(p)
        pen.closePath()
    return pen.getCharString()

glyphs = {
    ".notdef": (500, [[(50, 0), (450, 0), (450, 700), (50, 700)]]),
    "space": (250, []),
    "A": (640, [[(20, 0), (320, 700), (620, 0)]]),
    "B": (600, [[(60, 0), (540, 0), (540, 330), (60, 330)], [(60, 370), (500, 370), (500, 700), (60, 700)]]),
    "O": (720, [[(360, -10), (700, 350), (360, 710), (20, 350)]]),
    "period": (260, [[(80, 0), (180, 0), (180, 100), (80, 100)]]),
}
order = list(glyphs)
fb = FontBuilder(1000, isTTF=False)
fb.setupGlyphOrder(order)
# GREEK CAPITAL ALPHA shares the glyph of A.
fb.setupCharacterMap({0x20: "space", 0x41: "A", 0x391: "A", 0x42: "B", 0x4F: "O", 0x2E: "period"})
fb.setupCFF("TelcharTestCFF-Regular", {"FullName": "Telchar Test CFF"},
            {g: charstring(*glyphs[g]) for g in order}, {})
fb.setupHorizontalMetrics({g: (glyphs[g][0], 0) for g in order})
fb.setupHorizontalHeader(ascent=800, descent=-200)
fb.setupNameTable({"familyName": "Telchar Test CFF", "styleName": "Regular",
                   "psName": "TelcharTestCFF-Regular", "copyright": "Generated for Telchar tests; no restrictions"})
fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200,
            sCapHeight=700, sxHeight=500, fsType=0, version=4)
fb.setupPost()
fb.save("tests/fixtures/fonts/TelcharTestCFF.otf")
print("ok")
