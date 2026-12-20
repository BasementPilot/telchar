"""Makes the web fonts (WOFF, WOFF2) in tests/fixtures/fonts/ (development tool).

Run from the repository root: python -I tools/make_web_font_fixtures.py

`TelcharTestWeb.ttf` has what the packed form of outlines treats in a special
way: composite glyphs with instructions, marks for overlapping outlines, steps
of all sizes, bounding boxes that differ from the points. fontTools packs it;
the Brotli library is that in Node.js. Collections are put together here.
"""
import os
import struct
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import make_brotli_data as brotli_data  # noqa: E402
from verify_web_fonts import open_font, pack  # noqa: E402

from fontTools.fontBuilder import FontBuilder  # noqa: E402
from fontTools.pens.ttGlyphPen import TTGlyphPen  # noqa: E402
from fontTools.ttLib import woff2  # noqa: E402
from fontTools.ttLib.tables.ttProgram import Program  # noqa: E402

OUT = "tests/fixtures/fonts/"


def outline(points, instructions=b"", controls=()):
    pen = TTGlyphPen(None)
    pen.moveTo(points[0])
    for point in points[1:]:
        pen.lineTo(point)
    pen.closePath()
    glyph = pen.glyph()
    for i in controls:
        glyph.flags[i] = 0
    program(glyph, instructions)
    return glyph


def program(glyph, instructions):
    glyph.program = Program()
    glyph.program.fromBytecode(instructions)


def web():
    """The font that is packed."""
    # Steps up to 12,000 units, in all directions.
    steps = [(0, 0), (5, 0), (5, 900), (-40, 880), (-40, -10), (600, -700), (-800, 500), (3000, 4900), (3000, -7000),
             (-9000, 5000), (-9000, 5070), (-8950, 5000), (-7900, 5001), (-7901, 3700)]
    many = [(x, 10 * (x % 7)) for x in range(0, 900, 2)] + [(898, 400), (0, 400)]
    box = outline([(100, 0), (100, 500), (500, 500), (500, 0)], b"\xb0\x01\x21")
    overlapping = outline([(60, 0), (300, 700), (340, 700), (90, -20)])
    overlapping.flags[0] |= 0x40
    wide = outline([(50, 0), (250, 800), (450, 0)], controls=[1])
    glyphs = {".notdef": outline([(50, 0), (50, 700), (450, 700), (450, 0)]), "space": TTGlyphPen(None).glyph(),
              "a": box, "b": overlapping, "c": outline(steps), "d": outline(many), "e": wide}
    pen = TTGlyphPen(glyphs)
    pen.addComponent("a", (1, 0, 0, 1, 20, -30))
    pen.addComponent("b", (0.5, 0, 0, 0.5, 700, 300))
    pen.addComponent("e", (1, 0.25, -0.25, 1, 0, 0))
    glyphs["f"] = pen.glyph()
    program(glyphs["f"], b"\xb0\x02\x21\x4f")
    pen = TTGlyphPen(glyphs)
    pen.addComponent("e", (1, 0, 0, 1, 5, 5))
    glyphs["g"] = pen.glyph()
    order = list(glyphs)
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({32: "space", **{ord(name): name for name in order if len(name) == 1}})
    fb.setupGlyf(glyphs)
    glyf = fb.font["glyf"]
    for name in ("a", "b", "c", "d", "f", "g"):
        glyf[name].recalcBounds(glyf)
    # "e" has a bounding box that is larger than its points.
    glyf["e"].yMax = 820
    fb.font.recalcBBoxes = False
    metrics = {name: (500 + 10 * i, getattr(glyf[name], "xMin", 0)) for i, name in enumerate(order)}
    # The last glyphs share their width.
    metrics["f"], metrics["g"] = ((900, metrics[name][1]) for name in "fg")
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable({"familyName": "Telchar Test Web", "styleName": "Regular", "psName": "TelcharTestWeb"})
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=900, usWinDescent=200, sCapHeight=700, sxHeight=500)
    fb.setupPost()
    fb.setupHead(unitsPerEm=1000, created=3_800_000_000, modified=3_800_000_000)
    # These come from a recalculation otherwise.
    head = fb.font["head"]
    head.xMin, head.yMin, head.xMax, head.yMax = -9000, -7000, 3000, 5070
    maxp = fb.font["maxp"]
    maxp.recalc = lambda font: None
    maxp.maxPoints, maxp.maxContours, maxp.maxCompositePoints, maxp.maxCompositeContours = len(many), 1, 11, 3
    maxp.maxComponentElements, maxp.maxComponentDepth, maxp.maxSizeOfInstructions = 3, 1, 4
    fb.save(OUT + "TelcharTestWeb.ttf")


def number(value):
    """UIntBase128."""
    parts = [value & 127]
    while value := value >> 7:
        parts.append(value & 127 | 128)
    return bytes(reversed(parts))


def tables_of(data):
    """The tables of a WOFF2 file as they are packed: tag, flags, length, data."""
    count = struct.unpack_from(">H", data, 12)[0]
    at, entries = 48, []

    def read():
        nonlocal at
        value = 0
        while True:
            at += 1
            value = value << 7 | data[at - 1] & 127
            if not data[at - 1] & 128:
                return value

    for _ in range(count):
        flags = data[at]
        at += 1
        tag = woff2.woff2KnownTags[flags & 63]
        length = read()
        stored = read() if flags >> 6 == (0 if tag in ("glyf", "loca") else 1) else length
        entries.append((tag, flags, length, stored))
    content = brotli_data.unpack_all([data[at:at + struct.unpack_from(">I", data, 20)[0]]])[0]
    found, at = [], 0
    for tag, flags, length, stored in entries:
        found.append((tag, flags, length, content[at:at + stored]))
        at += stored
    return found


def collection(path, files):
    """Puts fonts together; tables that are equal are there once."""
    tables, fonts = [], []
    for data in files:
        own = []
        for table in tables_of(data):
            # The place of the glyphs belongs to the outlines before it.
            if table in tables and table[0] not in ("glyf", "loca"):
                own.append(tables.index(table))
            else:
                own.append(len(tables))
                tables.append(table)
        fonts.append((data[4:8], sorted(own)))
    directory = b""
    for _, flags, length, stored in tables:
        directory += bytes([flags]) + number(length) + (number(len(stored)) if len(stored) != length else b"")
    directory += struct.pack(">IB", 0x00010000, len(fonts))
    for flavor, own in fonts:
        directory += bytes([len(own)]) + flavor + bytes(own)
    packed = brotli_data.pack_all([(b"".join(table[3] for table in tables), 11, 22, 2)])[0]
    size = -(-(48 + len(directory) + len(packed)) // 4) * 4
    header = struct.pack(">4s4sIHHIIHH5I", b"wOF2", b"ttcf", size, len(tables), 0, 0, len(packed), 1, 0, *[0] * 5)
    write(path, (header + directory + packed).ljust(size, b"\0"))


def write(path, data):
    with open(OUT + path, "wb") as file:
        file.write(data)
    print(path, len(data))


def main():
    web()
    font = OUT + "TelcharTestWeb.ttf"
    write("TelcharTestWeb.woff", pack(open_font(font), "woff"))
    write("TelcharTestWeb.woff2", pack(open_font(font), "metrics.woff2"))
    write("TelcharTestCFF.woff2", pack(open_font(OUT + "TelcharTestCFF.otf"), "woff2"))
    collection("TelcharTestCollection.woff2",
               [pack(open_font(OUT + name), "woff2") for name in ("TelcharTestWeb.ttf", "TelcharTestLayout.ttf")])


if __name__ == "__main__":
    main()
