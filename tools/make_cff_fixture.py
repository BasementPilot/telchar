"""Generates tests/fixtures/fonts/TelcharTestCFF.otf and TelcharTestCID.otf
(development tool).

Tiny OpenType fonts with CFF outlines, created from scratch for Telchar's
tests (no third-party font data). Requires fontTools.

TelcharTestCFF is name-keyed. Glyphs: .notdef, space, A (triangle), B (two
boxes), O (diamond), period; acute and Aacute, which consists of A and acute
by the operands of endchar. Distinct advance widths.

TelcharTestCID is CID-keyed with 2048 units per em, two Font DICTs, local
and global subroutines, and the tables for vertical writing. The CIDs differ
from the glyph indices.
"""
from fontTools.cffLib import FDArrayIndex, FDSelect, FontDict, GlobalSubrsIndex, PrivateDict, SubrsIndex
from fontTools.fontBuilder import FontBuilder
from fontTools.misc.psCharStrings import T2CharString
from fontTools.pens.t2CharStringPen import T2CharStringPen


def charstring(width, contours):
    pen = T2CharStringPen(width, None)
    for contour in contours:
        pen.moveTo(contour[0])
        for p in contour[1:]:
            pen.lineTo(p)
        pen.closePath()
    return pen.getCharString()


def names(family, postscript):
    return {"familyName": family, "styleName": "Regular", "psName": postscript,
            "copyright": "Generated for Telchar tests; no restrictions"}


def name_keyed():
    glyphs = {
        ".notdef": (500, [[(50, 0), (450, 0), (450, 700), (50, 700)]]),
        "space": (250, []),
        "A": (640, [[(20, 0), (320, 700), (620, 0)]]),
        "B": (600, [[(60, 0), (540, 0), (540, 330), (60, 330)], [(60, 370), (500, 370), (500, 700), (60, 700)]]),
        "O": (720, [[(360, -10), (700, 350), (360, 710), (20, 350)]]),
        "period": (260, [[(80, 0), (180, 0), (180, 100), (80, 100)]]),
        "acute": (300, [[(100, 740), (200, 740), (260, 860), (160, 860)]]),
    }
    strings = {g: charstring(*glyphs[g]) for g in glyphs}
    # 65 is A and 194 is acute in the standard encoding.
    strings["Aacute"] = T2CharString(program=[640, 170, 10, 65, 194, "endchar"])
    glyphs["Aacute"] = (640, [])
    order = list(glyphs)
    fb = FontBuilder(1000, isTTF=False)
    fb.setupGlyphOrder(order)
    # GREEK CAPITAL ALPHA shares the glyph of A.
    fb.setupCharacterMap({0x20: "space", 0x41: "A", 0x391: "A", 0x42: "B", 0x4F: "O", 0x2E: "period",
                          0xB4: "acute", 0xC1: "Aacute"})
    fb.setupCFF("TelcharTestCFF-Regular", {"FullName": "Telchar Test CFF"}, strings, {})
    fb.setupHorizontalMetrics({g: (glyphs[g][0], 0) for g in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(names("Telchar Test CFF", "TelcharTestCFF-Regular"))
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200,
                sCapHeight=700, sxHeight=500, fsType=0, version=4)
    fb.setupPost()
    fb.save("tests/fixtures/fonts/TelcharTestCFF.otf")


def cid_keyed():
    em = 2048
    # Subroutine 0 of each kind is never called.
    unused = ["return"]
    # A filled square of 1600 units, global subroutine 1.
    square = [1600, "hlineto", 1600, "vlineto", -1600, "hlineto", "return"]
    # A bar of 1400 x 200, local subroutine 1 of the second Font DICT.
    bar = [1400, "hlineto", 200, "vlineto", -1400, "hlineto", "return"]
    full = [224, -32, "rmoveto"]
    # The glyphs: CID, advance width (or None for the default), Font DICT, program.
    glyphs = [
        (".notdef", 0, 2048, 0, full + [1 - 107, "callgsubr", "endchar"]),
        # LATIN CAPITAL LETTER I: a bar with stem hints and a hint mask.
        ("latin_i", 34, 1024, 0, [1024 - 2048, 0, 1400, "hstemhm", 400, 224, "hintmask", b"\xc0",
                                  400, 0, "rmoveto", 224, "hlineto", 1400, "vlineto", -224, "hlineto", "endchar"]),
        # U+4E00: one horizontal bar.
        ("one", 1200, 2048, 1, [324, 700, "rmoveto", 1 - 107, "callsubr", "endchar"]),
        # U+53E3: a square with a hole, which turns the other way.
        ("mouth", 2126, 2048, 1, full + [1 - 107, "callgsubr", 200, -1400, "rmoveto", 1200, "vlineto",
                                         1200, "hlineto", -1200, "vlineto", "endchar"]),
        # U+4E28: one vertical bar, drawn with curves.
        ("stroke", 4000, 2048, 1, [924, -32, "rmoveto", 200, 0, 0, 1600, 0, 0, "rrcurveto", -200, "hlineto", "endchar"]),
        # U+3002, full stop: lower left, and its vertical form: upper right.
        ("stop", 635, 2048, 1, [200, -100, "rmoveto", 400, "hlineto", 400, "vlineto", -400, "hlineto", "endchar"]),
        ("stop.vert", 7888, 2048, 1, [1448, 1248, "rmoveto", 400, "hlineto", 400, "vlineto", -400, "hlineto",
                                      "endchar"]),
        # U+30FC, prolonged sound mark: horizontal, and its vertical form.
        ("long", 660, 2048, 1, [324, 700, "rmoveto", 1 - 107, "callsubr", "endchar"]),
        ("long.vert", 7891, 2048, 1, [924, 68, "rmoveto", 200, "hlineto", 1400, "vlineto", -200, "hlineto",
                                      "endchar"]),
        # U+3033: taller than the em, with an own vertical origin.
        ("repeat", 7957, 2048, 1, [924, -1280, "rmoveto", 200, "hlineto", 4096 - 248, "vlineto", -200, "hlineto",
                                   "endchar"]),
    ]
    # The names of the glyphs of a CID-keyed font come from its CIDs.
    cid = {g[0]: f"cid{g[1]:05d}" if g[1] else g[0] for g in glyphs}
    glyphs = [(cid[g[0]], *g[1:]) for g in glyphs]
    order = [g[0] for g in glyphs]
    fb = FontBuilder(em, isTTF=False)
    fb.setupGlyphOrder(order)
    characters = {0x49: "latin_i", 0x4E00: "one", 0x53E3: "mouth", 0x4E28: "stroke", 0x3002: "stop",
                  0x30FC: "long", 0x3033: "repeat", 0x2F00: "one"}
    fb.setupCharacterMap({c: cid[g] for c, g in characters.items()})
    fb.setupCFF("TelcharTestCID-Regular", {"FullName": "Telchar Test CID"},
                {g[0]: T2CharString(program=list(g[4])) for g in glyphs}, {})
    cff = fb.font["CFF "].cff
    top = cff.topDictIndex[0]
    top.ROS = ("Adobe", "Japan1", 6)
    top.CIDCount = 8000
    matrix = [1 / em, 0, 0, 1 / em, 0, 0]
    top.FontMatrix = matrix
    del top.Private
    if hasattr(top, "Encoding"):
        del top.Encoding
    cff.GlobalSubrs = top.GlobalSubrs = GlobalSubrsIndex()
    for program in (unused, square):
        cff.GlobalSubrs.append(T2CharString(program=list(program)))
    top.FDArray = FDArrayIndex()
    for name in ("Latin", "Kanji"):
        font = FontDict()
        font.FontName = f"TelcharTestCID-Regular-{name}"
        font.Private = PrivateDict()
        font.Private.defaultWidthX = em
        font.Private.nominalWidthX = em
        font.Private.BlueValues = [-20, 0]
        if name == "Kanji":
            font.Private.Subrs = SubrsIndex()
            for program in (unused, bar):
                font.Private.Subrs.append(T2CharString(program=list(program)))
        top.FDArray.append(font)
    top.FDSelect = FDSelect()
    top.FDSelect.gidArray = [g[3] for g in glyphs]
    top.FDSelect.format = 3
    strings = top.CharStrings
    for (name, _, _, number, _) in glyphs:
        item = strings.charStrings[name]
        item.private = top.FDArray[number].Private
        item.globalSubrs = cff.GlobalSubrs
    strings.fdSelect, strings.fdArray = top.FDSelect, top.FDArray
    del strings.private
    top.charset = order

    fb.setupHorizontalMetrics({g[0]: (g[2], 0) for g in glyphs})
    fb.setupHorizontalHeader(ascent=1802, descent=-246)
    fb.setupVerticalHeader(ascent=1024, descent=-1024)
    fb.setupVerticalMetrics({g[0]: (4096 if g[0] == cid["repeat"] else em, 0) for g in glyphs})
    fb.setupVerticalOrigins({cid["repeat"]: 2692}, defaultVerticalOrigin=1802)
    fb.setupNameTable(names("Telchar Test CID", "TelcharTestCID-Regular"))
    fb.setupOS2(sTypoAscender=1802, sTypoDescender=-246, usWinAscent=1802, usWinDescent=246,
                sCapHeight=1400, sxHeight=1000, fsType=0, version=4)
    fb.setupPost()
    rules = "".join(f"sub \\{cid[g][3:]} by \\{cid[g + '.vert'][3:]}; " for g in ("stop", "long"))
    fb.addOpenTypeFeatures(f"languagesystem DFLT dflt; feature vert {{ {rules}}} vert;")
    fb.save("tests/fixtures/fonts/TelcharTestCID.otf")


name_keyed()
cid_keyed()
print("ok")
