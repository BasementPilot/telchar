"""Checks embedded fonts with independent programs (development only).

usage: python -I tools/verify_fonts.py
       python -I tools/verify_fonts.py <file.pdf> <font> <text>

Without arguments: examples/output/fonts.pdf. Otherwise a file made by
`cargo run -p telchar --example fonts -- <font> <text> <file.pdf>`.

fontTools reads the embedded programs and compares every outline with the
original font; MuPDF, pypdf and pdfminer extract the text; MuPDF renders the
glyphs, whose positions are compared with the metrics of the original font.
"""
import io
import os
import re
import sys

import fitz
from fontTools.cffLib import CFFFontSet
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.ttLib import TTCollection, TTFont
from pypdf import PdfReader

FIXTURES = "tests/fixtures/fonts/"
SIZE = 40


def original(path):
    return TTCollection(path).fonts[0] if path.lower().endswith("ttc") else TTFont(path)


def vertical_forms(font):
    forms = {}
    if "GSUB" in font:
        table = font["GSUB"].table
        lookups = sorted({i for f in table.FeatureList.FeatureRecord if f.FeatureTag == "vert"
                          for i in f.Feature.LookupListIndex})
        for i in lookups:
            for sub in table.LookupList.Lookup[i].SubTable:
                sub = getattr(sub, "ExtSubTable", sub)
                for a, b in getattr(sub, "mapping", {}).items():
                    forms.setdefault(a, b)
    return forms


def outline(glyph, glyphs):
    """The points of an outline, with every move and number made alike."""
    pen = DecomposingRecordingPen(glyphs)
    glyph.draw(pen)
    out = []
    for name, args in pen.value:
        if name in ("closePath", "endPath"):
            continue
        out.append((name, tuple((round(x, 2), round(y, 2)) for p in args if p for x, y in [p])))
    return out


def check_program(font, path, seen):
    """Compares the glyphs of a Type 0 font; returns the number."""
    source = original(path)
    glyphs = source.getGlyphSet()
    cmap = source.getBestCmap()
    forms = vertical_forms(source)
    units = source["head"].unitsPerEm
    cid_font = font["/DescendantFonts"][0].get_object()
    descriptor = cid_font["/FontDescriptor"]
    text = font["/ToUnicode"].get_data().decode("ascii")
    pairs = re.findall(r"<(\w{4})> <(\w+)>\n", text[text.find("beginbfchar"):])
    codes = {int(c, 16): bytes.fromhex(u).decode("utf-16-be") for c, u in pairs}
    widths = {}
    items = list(cid_font["/W"])
    for first, values in zip(items[::2], items[1::2]):
        widths.update({int(first) + i: float(w) for i, w in enumerate(values)})
    if "/FontFile3" in descriptor:
        assert descriptor["/FontFile3"]["/Subtype"] == "/CIDFontType0C"
        cff = CFFFontSet()
        cff.decompile(io.BytesIO(descriptor["/FontFile3"].get_data()), None)
        assert [cff.fontNames[0]] == [cid_font["/BaseFont"][1:]]
        assert str(font["/BaseFont"]) == str(cid_font["/BaseFont"]) + "-" + font["/Encoding"][1:]
        top = cff[0]
        assert top.ROS == ("Adobe", "Identity", 0), top.ROS
        embedded = {0 if n == ".notdef" else int(n[3:]): top.CharStrings[n] for n in top.CharStrings.keys()}
        used = [(code, embedded[code], None) for code in codes]
        assert set(embedded) == set(codes) | {0}
    else:
        small = TTFont(io.BytesIO(descriptor["/FontFile2"].get_data()))
        small_glyphs = small.getGlyphSet()
        used = [(c, small_glyphs[small.getGlyphOrder()[c]], small_glyphs) for c in codes]
    for code, glyph, glyph_set in used:
        name = cmap[ord(codes[code])]
        found = outline(glyph, glyph_set)
        candidates = {n: outline(glyphs[n], glyphs) for n in {name, forms.get(name, name)}}
        if found not in candidates.values() and "CFF " in source:
            # An accented character was replaced by its outline.
            def bounds(g):
                pen = BoundsPen(glyphs)
                g.draw(pen)
                return pen.bounds
            assert bounds(glyph) == bounds(glyphs[name]), f"{path}: outline of {codes[code]!r}"
        elif glyph_set is None:
            assert found in candidates.values(), f"{path}: outline of {codes[code]!r}"
        # Vertical forms can have another width.
        name = next((n for n, o in candidates.items() if o == found and source.getGlyphID(n) == code), name)
        assert abs(widths[code] * units / 1000 - source["hmtx"][name][0]) < 0.01, f"{path}: width of {codes[code]!r}"
        if glyph_set is None:
            assert abs(glyph.width - source["hmtx"][name][0]) < 1, f"{path}: width in the program"
        seen.add(codes[code])
    return len(used)


def bounds_on_page(source, name, dx, dy):
    glyphs = source.getGlyphSet()
    pen = BoundsPen(glyphs)
    glyphs[name].draw(pen)
    if pen.bounds is None:
        return None
    scale = SIZE / source["head"].unitsPerEm
    return [dx + pen.bounds[0] * scale, dy + pen.bounds[1] * scale, dx + pen.bounds[2] * scale,
            dy + pen.bounds[3] * scale]


def check_positions(pdf, path, text):
    """Compares where MuPDF paints the horizontal and the vertical text."""
    source = original(path)
    cmap, forms, units = source.getBestCmap(), vertical_forms(source), source["head"].unitsPerEm
    expected = []
    x = 100.0
    for c in text:
        name = cmap[ord(c)]
        expected.append(bounds_on_page(source, name, x, 330.0))
        x += source["hmtx"][name][0] * SIZE / units
    y = 380.0
    for c in text:
        name = forms.get(cmap[ord(c)], cmap[ord(c)])
        advance, top = (units, 0)
        if "VORG" in source:
            origin = source["VORG"][name]
            advance = source["vmtx"][name][0]
        elif "vmtx" in source:
            advance, top = source["vmtx"][name]
            pen = BoundsPen(source.getGlyphSet())
            source.getGlyphSet()[name].draw(pen)
            origin = (pen.bounds[3] if pen.bounds else 0) + top
        else:
            origin = (source["hhea"].ascent + source["hhea"].descent + units) / 2
        width = source["hmtx"][name][0]
        expected.append(bounds_on_page(source, name, 50.0 - width / 2 * SIZE / units, y - origin * SIZE / units))
        y -= advance * SIZE / units
    page = fitz.open(pdf)[0]
    scale = 8
    # Only the text is black.
    pix = page.get_pixmap(matrix=fitz.Matrix(scale, scale))
    data, n, stride = pix.samples, pix.n, pix.stride
    boxes = [box for box in expected if box]
    for box in boxes:
        x0, y0, x1, y1 = (int(box[0] * scale), int((page.rect.height - box[3]) * scale),
                          int(box[2] * scale), int((page.rect.height - box[1]) * scale))
        margin = 3
        ink = [(px, py) for py in range(y0 - margin, y1 + margin + 1) for px in range(x0 - margin, x1 + margin + 1)
               if max(data[py * stride + px * n: py * stride + px * n + 3]) < 100]
        assert ink, f"nothing painted at {box}"
        found = (min(p[0] for p in ink), min(p[1] for p in ink), max(p[0] for p in ink), max(p[1] for p in ink))
        # Ink beyond the box can belong to a glyph that is close.
        close = any(b is not box and b[0] < box[2] + 1 and b[2] > box[0] - 1 and b[1] < box[3] + 1
                    and b[3] > box[1] - 1 for b in boxes)
        beyond = margin if close else 2
        edges = (found[0] - x0, found[1] - y0, x1 - found[2], y1 - found[3])
        assert all(-beyond <= d <= 2 for d in edges), (found, (x0, y0, x1, y1))
    return len(expected)


def check_text(pdf, texts):
    from pdfminer.high_level import extract_text
    results = {"MuPDF": fitz.open(pdf)[0].get_text(), "pypdf": PdfReader(pdf).pages[0].extract_text(),
               "pdfminer": extract_text(pdf)}
    for program, found in results.items():
        found = "".join(found.split())
        for text in texts:
            assert all(c in found for c in "".join(text.split())), f"{program} extracts {found!r}, not {text!r}"
        if program != "pdfminer":
            assert "".join(texts[0].split()) in found, f"{program}: {found!r}"


def main():
    if len(sys.argv) == 4:
        pdf, path, text = sys.argv[1:]
        paths = [path]
        texts = [text]
    else:
        pdf, text = "examples/output/fonts.pdf", "口一。ー丨I"
        path = FIXTURES + "TelcharTestCID.otf"
        paths = [FIXTURES + n for n in ("Inter-Regular.ttf", "TelcharTestCFF.otf", "TelcharTestCID.otf")]
        texts = [text, "ABO.Á´Α"]
    fonts = PdfReader(pdf).pages[0]["/Resources"]["/Font"]
    by_name = {original(p)["name"].getDebugName(6): p for p in paths}
    programs, count = set(), 0
    for font in fonts.values():
        font = font.get_object()
        name = font["/DescendantFonts"][0].get_object()["/BaseFont"].split("+")[-1].lstrip("/")
        seen = set()
        count += check_program(font, by_name[name], seen)
        programs.add(font["/DescendantFonts"][0].idnum)
    assert len(programs) == len(paths), "both writing modes share the font program"
    positions = check_positions(pdf, path, text)
    check_text(pdf, texts)
    size = os.path.getsize(pdf)
    print(f"ok: {len(fonts)} fonts, {count} outlines, {positions} positions, {size} bytes ({pdf})")


if __name__ == "__main__":
    sys.exit(main())
