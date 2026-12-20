"""Generates TelcharTestVF.ttf, TelcharTestVF.otf, TelcharTestType1.pfb,
TelcharTestLayout.ttf, TelcharTestMarks.ttf, TelcharTestSyllables.ttf,
TelcharTestScripts.ttf, TelcharTestColor.ttf, TelcharTestStrikes.ttf,
TelcharTestSbix.ttf and TelcharTestSvg.ttf in tests/fixtures/fonts/ (development tool).

Fonts created from scratch for Telchar's tests (no third-party font data).
Requires fontTools.

The two variable fonts have the axes wght (100 to 900, with an avar table)
and wdth (50 to 100) and the same letters, with the outlines in glyf and gvar,
and in CFF2. Kerning and the metrics of the font vary, too, and bold text gets
another x (feature rvrn). The ring is a mark on the O, higher in bold text.

The Type 1 font uses subroutines, flex, hint replacement, seac, sbw, div and an
encoding of its own.

The layout font has boxes as glyphs, all with different widths, and rules for
ligatures, contextual and chosen alternates, languages, the forms of Arabic
letters, and kerning for vertical writing. The marks font has rules for
positions of all types. The syllables font has some letters of scripts in which
letters change their order or are joined: Devanagari, Bengali, Khmer, Myanmar,
Sinhala and Javanese, and letters of Tamil and Balinese without rules.

The colour font has glyphs of both versions of the table COLR, one for each kind
of painting and each way to combine two. The other two have pictures: in CBDT,
without outlines, and in sbix.
"""
import gzip
import io
import os
import struct
import zlib

from fontTools.designspaceLib import AxisDescriptor, DesignSpaceDocument, InstanceDescriptor, RuleDescriptor, SourceDescriptor
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.misc import eexec
from fontTools.misc.fixedTools import floatToFixed
from fontTools.misc.psCharStrings import T1CharString
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables import otTables as ot
from fontTools.ttLib.tables.sbixGlyph import Glyph as SbixGlyph
from fontTools.ttLib.tables.sbixStrike import Strike as SbixStrike
from fontTools.varLib import build
from fontTools.varLib.varStore import OnlineVarStoreBuilder

OUT = "tests/fixtures/fonts/"


def drawings(stem, scale):
    """The glyphs for a width of the stems and a horizontal scale: the
    advance width and a function that draws with quadratic or cubic curves."""
    def x(v):
        return round(v * scale)

    def rect(pen, x0, y0, x1, y1):
        pen.moveTo((x0, y0))
        pen.lineTo((x0, y1))
        pen.lineTo((x1, y1))
        pen.lineTo((x1, y0))
        pen.closePath()

    def ellipse(pen, cubic, x0, y0, x1, y1, inner=False):
        mx, my = (x0 + x1) // 2, (y0 + y1) // 2
        corners = [(x0, y1), (x1, y1), (x1, y0), (x0, y0)]
        ends = [(mx, y1), (x1, my), (mx, y0), (x0, my)]
        if inner:
            corners, ends = corners[::-1], [ends[2], ends[1], ends[0], ends[3]]
        pen.moveTo((x0, my))
        at = (x0, my)
        for corner, end in zip(corners, ends):
            if cubic:
                near = [tuple(round(p + (c - p) * 0.55) for p, c in zip(point, corner)) for point in (at, end)]
                pen.curveTo(*near, end)
            else:
                pen.qCurveTo(corner, end)
            at = end
        pen.closePath()

    def letter_i(pen, cubic):
        rect(pen, x(80), 0, x(80) + stem, 700)

    def letter_v(pen, cubic):
        pen.moveTo((x(10), 700))
        pen.lineTo((x(10) + stem + 20, 700))
        pen.lineTo((x(300), 60 + stem // 2))
        pen.lineTo((x(590) - stem - 20, 700))
        pen.lineTo((x(590), 700))
        pen.lineTo((x(300) + stem // 2, 0))
        pen.lineTo((x(300) - stem // 2, 0))
        pen.closePath()

    def letter_o(pen, cubic):
        ellipse(pen, cubic, x(50), -10, x(650), 710)
        ellipse(pen, cubic, x(50) + stem, -10 + stem, x(650) - stem, 710 - stem, inner=True)

    def ring(pen, cubic):
        ellipse(pen, cubic, x(100), 740, x(260), 900)

    def letter_x(pen, cubic):
        rect(pen, x(40), 0, x(40) + stem, 480 + stem // 8)

    def vring(pen, cubic):
        if cubic:
            letter_v(pen, cubic)
            mx = x(120)
            for p in [(x(100), 740)]:
                ellipse(pen, cubic, x(100) + mx, 740, x(260) + mx, 900)
        else:
            pen.addComponent("V", (1, 0, 0, 1, 0, 0))
            pen.addComponent("ring", (1, 0, 0, 1, x(120), 0))

    return {
        ".notdef": (x(500), lambda pen, cubic: rect(pen, x(50), 0, x(450), 700)),
        "space": (x(250), lambda pen, cubic: None),
        "I": (x(160) + stem, letter_i),
        "V": (x(600), letter_v),
        "O": (x(700), letter_o),
        "x": (x(80) + stem, letter_x),
        "ring": (x(360), ring),
        "Vring": (x(600), vring),
        "x.bold": (x(90) + stem, letter_x),
    }


def master(stem, scale, kern, cubic):
    glyphs = drawings(stem, scale)
    order = list(glyphs)
    fb = FontBuilder(1000, isTTF=not cubic)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({0x20: "space", 0x49: "I", 0x56: "V", 0x4F: "O", 0x78: "x", 0x2DA: "ring", 0x1E7C: "Vring"})
    metrics = {}
    if cubic:
        strings = {}
        for name, (width, draw) in glyphs.items():
            pen = T2CharStringPen(width, None)
            draw(pen, True)
            strings[name] = pen.getCharString()
            metrics[name] = (width, 0)
        fb.setupCFF("TelcharTestVF-Regular", {}, strings, {"StdVW": stem, "BlueValues": [-10, 0, 700, 710]})
    else:
        shapes = {}
        for name, (width, draw) in glyphs.items():
            pen = TTGlyphPen(shapes)
            draw(pen, False)
            shapes[name] = pen.glyph()
            metrics[name] = (width, 0)
        fb.setupGlyf(shapes)
        metrics = {g: (w, getattr(fb.font["glyf"][g], "xMin", 0)) for g, (w, _) in metrics.items()}
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=900, descent=-200)
    fb.setupNameTable({"familyName": "Telchar Test VF", "styleName": "Regular", "psName": "TelcharTestVF-Regular",
                       "copyright": "Generated for Telchar tests; no restrictions"})
    fb.setupOS2(sTypoAscender=900, sTypoDescender=-200, usWinAscent=900, usWinDescent=200,
                sCapHeight=700, sxHeight=480 + stem // 8, fsType=0, version=4)
    fb.setupPost()
    addOpenTypeFeaturesFromString(fb.font, f"""
        languagesystem DFLT dflt;
        feature kern {{ pos V O {kern}; pos [V Vring] [I x] {kern // 2}; }} kern;
        markClass ring <anchor 180 500> @TOP;
        feature mark {{ pos base O <anchor {round(350 * scale)} {700 + stem}> mark @TOP; }} mark;""")
    # varLib needs fonts that have been compiled.
    data = io.BytesIO()
    fb.font.save(data)
    return TTFont(data)


def variable(cubic):
    doc = DesignSpaceDocument()
    for tag, name, low, default, high, mapping in (
            ("wght", "Weight", 100, 400, 900, [(100, 20), (400, 80), (700, 150), (900, 220)]),
            ("wdth", "Width", 50, 100, 100, [])):
        axis = AxisDescriptor(tag=tag, name=name, minimum=low, default=default, maximum=high)
        axis.map = mapping
        doc.addAxis(axis)
    for i, (stem, width, kern) in enumerate([(80, 100, -60), (20, 100, -40), (220, 100, -100), (80, 50, -30), (220, 50, -50)]):
        source = SourceDescriptor(name=f"m{i}", location={"Weight": stem, "Width": width})
        source.font = master(stem, width / 100, kern, cubic)
        doc.addSource(source)
    for name, stem, width in (("Regular", 80, 100), ("Bold", 150, 100), ("Condensed Black", 220, 50)):
        doc.addInstance(InstanceDescriptor(styleName=name, location={"Weight": stem, "Width": width}))
    rule = RuleDescriptor(name="bold x", conditionSets=[[{"name": "Weight", "minimum": 150, "maximum": 220}]],
                          subs=[("x", "x.bold")])
    doc.addRule(rule)
    font, _, _ = build(doc)
    font.recalcTimestamp = False
    font["head"].created = font["head"].modified = 3_800_000_000
    path = OUT + ("TelcharTestVF.otf" if cubic else "TelcharTestVF.ttf")
    font.save(path)
    print(path, os.path.getsize(path), sorted(font.keys()))


def type1():
    def flex(points):
        """Seven movements between the subroutines that describe a flex."""
        program = [1, "callsubr"]
        for dx, dy in points:
            program += [dx, dy, "rmoveto", 2, "callsubr"]
        return program

    subrs = [
        [3, 0, "callothersubr", "pop", "pop", "setcurrentpoint", "return"],
        [0, 1, "callothersubr", "return"],
        [0, 2, "callothersubr", "return"],
        ["return"],
        [1, 3, "callothersubr", "pop", "callsubr", "return"],
        # Own ones: a horizontal bar of 400, and hints.
        [400, "hlineto", 80, "vlineto", -400, "hlineto", "closepath", "return"],
        [0, 80, "hstem", 310, 80, "hstem", "return"],
    ]
    glyphs = {
        ".notdef": [50, 500, "hsbw", 700, "vlineto", 400, "hlineto", -700, "vlineto", "closepath", "endchar"],
        "space": [0, 250, "hsbw", "endchar"],
        # Hint replacement, subroutines, and div.
        "E": [60, 520, "hsbw", 0, 80, "vstem", 80, "hlineto", 700, "vlineto", -80, "hlineto", "closepath",
              0, -700, "rmoveto", 6, 4, "callsubr", 5, "callsubr",
              230, "vmoveto", 5, "callsubr", 460, 2, "div", "vmoveto", 5, "callsubr", "endchar"],
        # A foot with a flex: the reference point, then two curves.
        "I": [80, 240, "hsbw", 700, "vlineto", 80, "hlineto", -700, "vlineto"]
             + flex([(-40, 0), (30, 0), (0, 4), (-30, 0), (-20, 0), (-10, -4), (-10, 0)])
             + [50, 80, 0, 0, "callsubr", "closepath", "endchar"],
        "O": [40, 620, "hsbw", 350, "vmoveto", 200, 70, 160, 200, "vhcurveto", 200, 70, -160, -200, "hvcurveto",
              -200, -70, -160, -200, "vhcurveto", -200, -70, 160, 200, "hvcurveto", "closepath", "endchar"],
        "acute": [100, 300, "hsbw", 740, "vmoveto", 100, "hlineto", 60, 120, "rlineto", -100, "hlineto",
                  "closepath", "endchar"],
        "Eacute": [60, 520, "hsbw", 100, 170, 10, 69, 194, "seac"],
        # A character of a symbol font: its code is in the encoding.
        "sign.one": [30, 40, 800, 0, "sbw", 100, 100, "rlineto", 100, -100, "rlineto", "closepath", "endchar"],
    }

    def code(program):
        item = T1CharString(program=list(program))
        item.compile()
        return eexec.encrypt(bytes(4) + item.bytecode, 4330)[0]

    private = b"dup /Private 12 dict dup begin\n/RD {string currentfile exch readstring pop} executeonly def\n"
    private += b"/ND {noaccess def} executeonly def\n/NP {noaccess put} executeonly def\n"
    private += b"/BlueValues [0 0 700 700] def\n/StdHW [80] def\n/StdVW [80] def\n/password 5839 def\n/lenIV 4 def\n"
    private += b"/Subrs %d array\n" % len(subrs)
    for i, program in enumerate(subrs):
        data = code(program)
        private += b"dup %d %d RD " % (i, len(data)) + data + b" NP\n"
    private += b"ND\n2 index /CharStrings %d dict dup begin\n" % len(glyphs)
    for name, program in glyphs.items():
        data = code(program)
        private += b"/%s %d RD " % (name.encode(), len(data)) + data + b" ND\n"
    private += b"end\nend\nreadonly put\nnoaccess put\ndup/FontName get exch definefont pop\nmark currentfile closefile\n"
    public = b"""%!PS-AdobeFont-1.0: TelcharTestType1 001.000
% Generated for Telchar tests; no restrictions
11 dict begin
/FontInfo 8 dict dup begin
/FullName (Telchar Test Type1) readonly def
/FamilyName (Telchar Test Type1) readonly def
/Weight (Medium) readonly def
/ItalicAngle 0 def
/isFixedPitch false def
end readonly def
/FontName /TelcharTestType1 def
/PaintType 0 def
/FontType 1 def
/FontMatrix [0.001 0 0 0.001 0 0] readonly def
/Encoding 256 array
0 1 255 {1 index exch /.notdef put} for
dup 32 /space put
dup 33 /sign.one put
dup 69 /E put
dup 8#111 /I put
readonly def
/FontBBox {-70 -10 800 870} readonly def
currentdict end
currentfile eexec
"""
    secret = eexec.encrypt(b"\x01\x02\x03\x04" + private, 55665)[0]
    trailer = b"0" * 64 + b"\ncleartomark\n"
    out = b""
    for kind, data in ((1, public), (2, secret), (1, trailer)):
        out += bytes([0x80, kind]) + len(data).to_bytes(4, "little") + data
    path = OUT + "TelcharTestType1.pfb"
    with open(path, "wb") as f:
        f.write(out + b"\x80\x03")
    print(path, len(out) + 2)


def layout():
    characters = {
        " ": "space", "a": "a", "b": "b", "c": "c", "f": "f", "i": "i", "l": "l", "s": "s", "t": "t", "x": "x",
        "(": "parenleft", ")": "parenright", "\u0301": "acutecomb", "\u00e1": "aacute",
        "\u0627": "alef", "\u0628": "beh", "\u0644": "lam", "\u0640": "tatweel", "\u064E": "fatha",
        "\u4E00": "one", "\u3002": "stop", "\u3042": "a_kana",
    }
    variants = ["f_i", "f_f_i", "a.sc", "a.alt1", "a.alt2", "b.after", "c.end", "s.tr", "t.x", "x.t", "x.rev", "alef.fina",
                "beh.init", "beh.medi", "beh.fina", "lam.init", "lam.medi", "lam.fina", "lam_alef", "lam_alef.fina",
                "stop.vert"]
    order = [".notdef"] + list(characters.values()) + variants
    shapes, metrics = {}, {}
    for i, name in enumerate(order):
        pen = TTGlyphPen(None)
        width = 300 + 10 * i
        if name != "space":
            height = 100 + 12 * i
            for points in ([(20, 0), (20, height), (width - 20, height), (width - 20, 0)],):
                pen.moveTo(points[0])
                for p in points[1:]:
                    pen.lineTo(p)
                pen.closePath()
        shapes[name] = pen.glyph()
        metrics[name] = (0 if name in ("fatha", "acutecomb") else width, 20)
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({ord(c): name for c, name in characters.items()})
    fb.setupGlyf(shapes)
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupVerticalHeader(ascent=500, descent=-500)
    fb.setupVerticalMetrics({name: (1000, 100) for name in order})
    fb.setupNameTable({"familyName": "Telchar Test Layout", "styleName": "Regular", "psName": "TelcharTestLayout",
                       "copyright": "Generated for Telchar tests; no restrictions"})
    fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120, fsType=0, version=4)
    fb.setupPost()
    addOpenTypeFeaturesFromString(fb.font, """
        languagesystem DFLT dflt;
        languagesystem latn dflt;
        languagesystem latn TRK;
        languagesystem arab dflt;
        @behs = [beh.init beh.medi];
        table GDEF {
            GlyphClassDef [a b c f i l s t x], [f_i f_f_i lam_alef lam_alef.fina], [fatha acutecomb], ;
        } GDEF;
        feature ccmp {
            sub a acutecomb by aacute;
            # Not applied, because the font has no rules for the places of marks.
            sub aacute by a acutecomb;
        } ccmp;
        feature locl {
            script latn; language TRK exclude_dflt; sub s by s.tr;
        } locl;
        feature init { sub beh by beh.init; sub lam by lam.init; } init;
        feature medi { sub beh by beh.medi; sub lam by lam.medi; } medi;
        feature fina { sub beh by beh.fina; sub lam by lam.fina; sub alef by alef.fina; } fina;
        feature rlig {
            lookupflag IgnoreMarks;
            sub lam.init alef.fina by lam_alef;
            sub lam.medi alef.fina by lam_alef.fina;
        } rlig;
        lookup SWAP_T { sub t by t.x; } SWAP_T;
        lookup SWAP_X { sub x by x.t; } SWAP_X;
        feature calt {
            # A class based, a glyph based and a coverage based context.
            sub [a b] b' lookup AFTER;
            sub t' lookup SWAP_T x' lookup SWAP_X;
            ignore sub c' [a b c];
            sub c' by c.end;
        } calt;
        lookup LIGATURES { sub f f i by f_f_i; sub f i by f_i; } LIGATURES;
        feature liga {
            script DFLT; lookup LIGATURES;
            script latn; lookup LIGATURES;
            language TRK exclude_dflt;
        } liga;
        feature salt { sub a from [a.alt1 a.alt2]; } salt;
        feature smcp { sub a by a.sc; } smcp;
        feature ss01 { rsub l x' by x.rev; } ss01;
        feature vert { sub stop by stop.vert; } vert;
        feature kern { pos a b -50; pos f_i a -30; pos beh.init lam_alef.fina <-20 0 -20 0>; } kern;
        feature vkrn { pos one <0 0 0 -80> stop.vert <0 0 0 0>; } vkrn;
        """.replace("feature calt {", "lookup AFTER { sub b by b.after; } AFTER;\n        feature calt {"))
    fb.font.recalcTimestamp = False
    fb.font["head"].created = fb.font["head"].modified = 3_800_000_000
    path = OUT + "TelcharTestLayout.ttf"
    fb.save(path)
    print(path, os.path.getsize(path))


def marks():
    """Positions of all types (GPOS): marks, cursive joins and kerning. The
    places of the anchors are round numbers, so that tests can state them."""
    characters = {
        " ": "space", "a": "a", "b": "b", "d": "d", "o": "o", "V": "V", "x": "x", "\u00e9": "eacute", "e": "e",
        "\u0301": "acutecomb", "\u0302": "circumflexcomb", "\u0323": "dotbelowcomb",
        "\u0627": "alef", "\u0628": "beh", "\u0644": "lam", "\u0631": "reh", "\u0646": "noon", "\u064A": "yeh",
        "\u0649": "alefMaksura", "\u064E": "fatha", "\u0650": "kasra", "\u0651": "shadda",
        "\u05E9": "shin", "\u05C1": "shindot", "\u05B8": "qamats",
        "\u0E19": "no", "\u0E49": "maitho", "\u0E4D": "nikhahit", "\u0E32": "saraaa", "\u0E33": "saraam",
    }
    names = list(characters.values()) + ["a_b", "lam_alef", "shadda_fatha", "dotlessd"]
    combining = ["acutecomb", "circumflexcomb", "dotbelowcomb", "fatha", "kasra", "shadda", "shindot", "qamats", "maitho",
                 "nikhahit", "shadda_fatha"]
    order = [".notdef"] + names
    shapes, metrics = {}, {}
    for name in order:
        pen = TTGlyphPen(None)
        # A mark has a width of its own, which GPOS takes away.
        width, left, bottom, top = (200, 50, 500, 600) if name in combining else (500, 50, 0, 450)
        if name != "space":
            for i, (x, y) in enumerate([(left, bottom), (left, top), (width - 50, top), (width - 50, bottom)]):
                pen.lineTo((x, y)) if i else pen.moveTo((x, y))
            pen.closePath()
        shapes[name] = pen.glyph()
        metrics[name] = (width, left)
    metrics["a_b"] = (1000, 50)
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({ord(c): name for c, name in characters.items()})
    fb.setupGlyf(shapes)
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupNameTable({"familyName": "Telchar Test Marks", "styleName": "Regular", "psName": "TelcharTestMarks",
                       "copyright": "Generated for Telchar tests; no restrictions"})
    fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120, fsType=0, version=4)
    fb.setupPost()
    letters = " ".join(n for n in names if n not in combining + ["space", "a_b", "lam_alef"])
    addOpenTypeFeaturesFromString(fb.font, f"""
        languagesystem DFLT dflt;
        languagesystem latn dflt;
        languagesystem arab dflt;
        languagesystem hebr dflt;
        languagesystem thai dflt;
        table GDEF {{
            GlyphClassDef [space {letters}], [a_b lam_alef], [{" ".join(combining)}], ;
        }} GDEF;
        markClass [acutecomb circumflexcomb fatha shadda shadda_fatha shindot maitho nikhahit] <anchor 100 500> @TOP;
        markClass [dotbelowcomb kasra qamats] <anchor 100 600> @BOTTOM;
        feature ccmp {{
            sub d by dotlessd acutecomb;
            sub shadda fatha by shadda_fatha;
        }} ccmp;
        feature rlig {{ lookupflag IgnoreMarks; sub lam alef by lam_alef; }} rlig;
        feature liga {{ lookupflag IgnoreMarks; sub a b by a_b; }} liga;
        feature mark {{
            lookup LETTERS {{
                pos base [a b d dotlessd o e V] <anchor 250 450> mark @TOP <anchor 250 0> mark @BOTTOM;
                pos base x <anchor 200 700> mark @TOP <anchor 300 -50> mark @BOTTOM;
                pos base [beh lam alef reh noon yeh shin no] <anchor 260 480> mark @TOP <anchor 240 -20> mark @BOTTOM;
            }} LETTERS;
            lookup LIGATURES {{
                pos ligature a_b <anchor 250 450> mark @TOP <anchor 250 0> mark @BOTTOM
                    ligComponent <anchor 750 460> mark @TOP <anchor 750 10> mark @BOTTOM;
                pos ligature lam_alef <anchor 400 450> mark @TOP <anchor 400 0> mark @BOTTOM
                    ligComponent <anchor 100 470> mark @TOP <anchor NULL> mark @BOTTOM;
            }} LIGATURES;
        }} mark;
        feature mkmk {{
            lookup ABOVE {{
                lookupflag MarkAttachmentType @TOP;
                pos mark [acutecomb circumflexcomb fatha shadda nikhahit maitho] <anchor 110 620> mark @TOP;
            }} ABOVE;
            lookup BELOW {{
                lookupflag MarkAttachmentType @BOTTOM;
                pos mark dotbelowcomb <anchor 100 480> mark @BOTTOM;
            }} BELOW;
        }} mkmk;
        feature curs {{
            lookupflag RightToLeft IgnoreMarks;
            pos cursive noon <anchor 480 100> <anchor 20 0>;
            pos cursive yeh <anchor 470 200> <anchor 30 50>;
            pos cursive alefMaksura <anchor 490 60> <anchor NULL>;
        }} curs;
        lookup LOWER {{ pos o <0 -30 0 0>; }} LOWER;
        feature kern {{
            lookupflag IgnoreMarks;
            pos V o -80;
            pos [V o] [x a] -40;
            pos reh beh <-60 0 -60 0>;
            pos V' V' lookup LOWER;
            pos b o' lookup LOWER;
        }} kern;
        """)
    fb.font.recalcTimestamp = False
    fb.font["head"].created = fb.font["head"].modified = 3_800_000_000
    path = OUT + "TelcharTestMarks.ttf"
    fb.save(path)
    print(path, os.path.getsize(path))



def syllables():
    """Letters that change places or are joined in syllables, with the features
    of each of these scripts."""
    letters = {
        " ": "space", "\u25CC": "circle", "\u200D": "joiner",
        "\u0915": "dKa", "\u0937": "dSsa", "\u0930": "dRa", "\u0924": "dTa", "\u0928": "dNa", "\u0905": "dA",
        "\u093E": "dAa", "\u0940": "dIi", "\u093F": "dI",
        "\u0995": "bKa", "\u09B0": "bRa", "\u09C7": "bE", "\u09BE": "bAa",
        "\u1780": "kKa", "\u179A": "kRo", "\u17C1": "kE", "\u17C4": "kOo",
        "\u1000": "mKa", "\u1004": "mNga", "\u101B": "mRa", "\u1031": "mE", "\u103C": "mMedialRa", "\u102C": "mAa",
        "\u0D9A": "sKa", "\u0DBB": "sRa", "\u0DD9": "sE", "\u0DCF": "sAa",
        "\uA98F": "jKa", "\uA9A0": "jTa", "\uA9BA": "jE", "\uA9B4": "jTarung",
        "\u0B95": "tKa", "\u0BC6": "tE", "\u0BBE": "tAa",
        "\u1B13": "aKa", "\u1B3E": "aE",
    }
    signs = {
        "\u094D": "dVirama", "\u093C": "dNukta", "\u0902": "dAnusvara", "\u0947": "dE", "\u0941": "dU",
        "\u09CD": "bVirama", "\u17D2": "kCoeng", "\u17B8": "kIi", "\u1039": "mVirama", "\u103A": "mAsat", "\u102F": "mU",
        "\u0DCA": "sVirama", "\uA9C0": "jVirama", "\uA9B6": "jWulu", "\u0BCD": "tVirama",
    }
    joined = ["dKa_dSsa", "dKa.half", "dTa.half", "dI.wide", "dKa_dRa", "bKa.half", "bE.first", "kRo.sub", "mMedialRa.wide",
              "dTa_dTa", "jTa.init", "jTa.medi", "jTa.fina"]
    joined_signs = ["dReph", "bReph", "bRa.sub", "kKa.sub", "mKinzi", "mKa.sub", "sReph", "sRa.sub", "jTa.sub"]
    characters = {**letters, **signs}
    marks = list(signs.values()) + joined_signs
    order = [".notdef"] + list(letters.values()) + joined + marks
    shapes, metrics = {}, {}
    for i, name in enumerate(order):
        pen = TTGlyphPen(None)
        # All widths differ, so that a wrong glyph is also at a wrong place.
        width = 0 if name in marks else 400 + 10 * i
        left, right, bottom, top = (-200, -50, 500, 600) if name in marks else (50, width - 50, 0, 450)
        if name != "space":
            for j, point in enumerate([(left, bottom), (left, top), (right, top), (right, bottom)]):
                pen.lineTo(point) if j else pen.moveTo(point)
            pen.closePath()
        shapes[name] = pen.glyph()
        metrics[name] = (width, left)
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({ord(c): name for c, name in characters.items()})
    fb.setupGlyf(shapes)
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupNameTable({"familyName": "Telchar Test Syllables", "styleName": "Regular", "psName": "TelcharTestSyllables",
                       "copyright": "Generated for Telchar tests; no restrictions"})
    fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120, fsType=0, version=4)
    fb.setupPost()
    base = " ".join(n for n in letters.values() if n != "space")
    addOpenTypeFeaturesFromString(fb.font, f"""
        languagesystem dev2 dflt;
        languagesystem bng2 dflt;
        languagesystem khmr dflt;
        languagesystem mym2 dflt;
        languagesystem sinh dflt;
        languagesystem java dflt;
        table GDEF {{
            GlyphClassDef [space {base} dKa.half dTa.half dI.wide bKa.half bE.first kRo.sub mMedialRa.wide jTa.init jTa.medi
                jTa.fina],
                [dKa_dSsa dKa_dRa dTa_dTa], [{" ".join(marks)}], ;
        }} GDEF;
        markClass [dReph dAnusvara bReph sReph] <anchor -125 500> @TOP;
        feature akhn {{ script dev2; sub dKa dVirama dSsa by dKa_dSsa; }} akhn;
        feature rphf {{
            script dev2; sub dRa dVirama by dReph;
            script bng2; sub bRa bVirama by bReph;
            script mym2; sub mNga mAsat mVirama by mKinzi;
            script sinh; sub sRa sVirama joiner by sReph;
        }} rphf;
        feature rkrf {{ script dev2; sub dKa dVirama dRa by dKa_dRa; }} rkrf;
        feature pref {{ script khmr; sub kCoeng kRo by kRo.sub; }} pref;
        feature blwf {{
            script bng2; sub bVirama bRa by bRa.sub;
            script khmr; sub kCoeng kKa by kKa.sub;
            script mym2; sub mVirama mKa by mKa.sub;
            script sinh; sub sVirama joiner sRa by sRa.sub;
            script java; sub jVirama jTa by jTa.sub;
        }} blwf;
        feature half {{
            script dev2; sub dKa dVirama by dKa.half; sub dTa dVirama by dTa.half;
            script bng2; sub bKa bVirama by bKa.half;
        }} half;
        feature cjct {{ script dev2; sub dTa.half dTa by dTa_dTa; }} cjct;
        feature init {{
            script bng2; sub bE by bE.first;
            script java; sub jTa by jTa.init;
        }} init;
        feature medi {{ script java; sub jTa by jTa.medi; }} medi;
        feature fina {{ script java; sub jTa by jTa.fina; }} fina;
        feature pres {{
            script dev2; sub dI' [dKa.half dTa.half] by dI.wide;
            script mym2; sub mMedialRa' mKa mU by mMedialRa.wide;
        }} pres;
        feature abvm {{
            script dev2;
            pos base [dKa dRa dTa dNa dSsa dKa_dSsa dAa dIi] <anchor 300 450> mark @TOP;
            script bng2;
            pos base [bKa bAa] <anchor 310 450> mark @TOP;
            script sinh;
            pos base [sKa sAa] <anchor 320 450> mark @TOP;
        }} abvm;
        feature dist {{ script java; pos jE jKa -30; }} dist;
        """)
    fb.font.recalcTimestamp = False
    fb.font["head"].created = fb.font["head"].modified = 3_800_000_000
    path = OUT + "TelcharTestSyllables.ttf"
    fb.save(path)
    print(path, os.path.getsize(path))


def scripts():
    """Variation selectors, Korean letters, and letters that join in Syriac and
    Mongolian."""
    characters = {
        " ": "space", "\u25CC": "circle", "\u263A": "smile", "\u845B": "kudzu", "\u2764": "heart",
        "\u1100": "kL", "\u1140": "pL", "\u1161": "aV", "\u11A8": "kT", "\uAC00": "ka", "\u302E": "tone",
        "\u0710": "alaph", "\u0712": "beth", "\u0715": "dalath",
        "\u1820": "mA", "\u182A": "mBa", "\u180B": "fvs1",
        "\U00011005": "bA", "\U00011013": "bKa", "\U00011038": "bAa",
    }
    forms = ["smile.emoji", "kudzu.old", "kL.l", "pL.l", "aV.v", "kT.t", "alaph.fina", "alaph.med2", "alaph.fin2",
             "alaph.fin3", "beth.init", "beth.medi", "beth.fina", "dalath.fina", "mA.init", "mA.fina", "mA.fina.alt",
             "mBa.init", "mBa.medi"]
    order = [".notdef"] + list(characters.values()) + forms
    shapes, metrics = {}, {}
    for i, name in enumerate(order):
        pen = TTGlyphPen(None)
        width = 0 if name == "fvs1" else 400 + 10 * i
        if name not in ("space", "fvs1"):
            for j, point in enumerate([(50, 0), (50, 450), (width - 50, 450), (width - 50, 0)]):
                pen.lineTo(point) if j else pen.moveTo(point)
            pen.closePath()
        shapes[name] = pen.glyph()
        metrics[name] = (width, 50)
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    # The second selector asks for the usual form of the letter.
    fb.setupCharacterMap({ord(c): name for c, name in characters.items()},
                         uvs=[(0x263A, 0xFE0F, "smile.emoji"), (0x845B, 0xE0100, "kudzu.old"), (0x845B, 0xE0101, None)])
    fb.setupGlyf(shapes)
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupNameTable({"familyName": "Telchar Test Scripts", "styleName": "Regular", "psName": "TelcharTestScripts",
                       "copyright": "Generated for Telchar tests; no restrictions"})
    fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120, fsType=0, version=4)
    fb.setupPost()
    addOpenTypeFeaturesFromString(fb.font, """
        languagesystem hang dflt;
        languagesystem syrc dflt;
        languagesystem mong dflt;
        languagesystem brah dflt;
        feature ljmo { script hang; sub kL by kL.l; sub pL by pL.l; } ljmo;
        feature vjmo { script hang; sub aV by aV.v; } vjmo;
        feature tjmo { script hang; sub kT by kT.t; } tjmo;
        feature init { script syrc; sub beth by beth.init; script mong; sub mBa by mBa.init; sub mA by mA.init; } init;
        feature medi { script syrc; sub beth by beth.medi; script mong; sub mBa by mBa.medi; } medi;
        feature med2 { script syrc; sub alaph by alaph.med2; } med2;
        feature fina {
            script syrc; sub alaph by alaph.fina; sub beth by beth.fina; sub dalath by dalath.fina;
            script mong; sub mA by mA.fina;
        } fina;
        feature fin2 { script syrc; sub alaph by alaph.fin2; } fin2;
        feature fin3 { script syrc; sub alaph by alaph.fin3; } fin3;
        feature rlig { script mong; sub mA.fina fvs1 by mA.fina.alt; } rlig;
        feature abvs { script brah; sub bKa by bKa; } abvs;
        """)
    fb.font.recalcTimestamp = False
    fb.font["head"].created = fb.font["head"].modified = 3_800_000_000
    path = OUT + "TelcharTestScripts.ttf"
    fb.save(path)
    print(path, os.path.getsize(path))



PALETTE = [(1.0, 0.0, 0.0, 1.0), (0.0, 0.6, 0.0, 1.0), (0.0, 0.0, 1.0, 1.0), (1.0, 0.8, 0.0, 1.0), (0.0, 0.0, 0.0, 0.5)]
TEXT = 0xFFFF


def simple(path, name, shapes, characters, metrics):
    """A font without rules; the tables with colours are still missing."""
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(list(shapes))
    fb.setupCharacterMap(characters)
    fb.setupGlyf(shapes)
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupNameTable({"familyName": name, "styleName": "Regular", "psName": name.replace(" ", ""),
                       "copyright": "Generated for Telchar tests; no restrictions"})
    fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120, fsType=0, version=4)
    fb.setupPost()
    fb.font.recalcTimestamp = False
    fb.font["head"].created = fb.font["head"].modified = 3_800_000_000
    return fb


def polygon(points):
    pen = TTGlyphPen(None)
    for i, point in enumerate(points):
        pen.lineTo(point) if i else pen.moveTo(point)
    if points:
        pen.closePath()
    return pen.glyph()


def color():
    """Paintings of both versions of COLR."""
    f = ot.PaintFormat

    def stops(*colors):
        return {"Extend": "pad", "ColorStop": [(at, index, alpha) for at, index, alpha in colors]}

    line = stops((0.0, 0, 1.0), (0.5, 3, 1.0), (1.0, 2, 1.0))
    two = stops((0.0, 0, 1.0), (1.0, 2, 1.0))

    def extend(how, of=line):
        return {**of, "Extend": how}

    def solid(index, alpha=1.0):
        return {"Format": f.PaintSolid, "PaletteIndex": index, "Alpha": alpha}

    def glyph(name, paint):
        return {"Format": f.PaintGlyph, "Glyph": name, "Paint": paint}

    def linear(of, x0, x1, skew=0):
        return {"Format": f.PaintLinearGradient, "ColorLine": of, "x0": x0, "y0": 0, "x1": x1, "y1": 0,
                "x2": x0 + skew, "y2": 700}

    def radial(of, *circles):
        return dict(zip(("x0", "y0", "r0", "x1", "y1", "r1"), circles), Format=f.PaintRadialGradient, ColorLine=of)

    def sweep(of, start, end):
        return {"Format": f.PaintSweepGradient, "ColorLine": of, "centerX": 450, "centerY": 350, "startAngle": start,
                "endAngle": end}

    def layers(*paints):
        return {"Format": f.PaintColrLayers, "Layers": list(paints)}

    variations = OnlineVarStoreBuilder(["wght"])
    variations.setSupports([{"wght": (0.0, 1.0, 1.0)}])

    def varied(*deltas):
        first = None
        for delta in deltas:
            index = variations.storeDeltas([delta], round=round)
            first = index if first is None else first
        return first

    # The opacity becomes 0.25 in the boldest form, and the end 300 more.
    faint = varied(floatToFixed(-0.75, 14))
    # (Equal differences would not be in a row.)
    longer = varied(1, 2, 300, 3, 4, 5)
    letters = {
        # Version 0: a box in a colour of the font, and one in that of the text.
        "A": [("box", 0), ("small", TEXT)],
        "B": glyph("box", solid(1)),
        "C": glyph("box", linear(line, 100, 800)),
        "D": glyph("box", linear(extend("repeat"), 300, 500)),
        "E": glyph("box", linear(extend("reflect"), 300, 500)),
        "F": glyph("box", linear(line, 100, 800, skew=400)),
        "G": glyph("box", radial(line, 450, 350, 50, 450, 350, 350)),
        "H": glyph("box", radial(extend("repeat"), 400, 350, 50, 450, 350, 200)),
        "I": glyph("box", radial(extend("reflect"), 450, 350, 0, 450, 350, 120)),
        "J": glyph("box", radial(two, 250, 350, 150, 650, 350, 50)),
        "K": glyph("box", sweep(line, 0, 360)),
        "L": glyph("box", sweep(line, 45, 135)),
        "M": glyph("box", sweep(extend("repeat"), 0, 90)),
        "N": glyph("box", sweep(extend("reflect"), 0, 60)),
        # Colours that are not opaque, on others.
        "O": layers(glyph("box", solid(3)), glyph("small", solid(2, 0.5)), glyph("star", solid(4))),
        "P": layers(glyph("box", solid(3)),
                    glyph("star", linear(stops((0.0, 2, 1.0), (1.0, 2, 0.0)), 100, 800))),
        "Q": layers(glyph("box", solid(3)),
                    glyph("star", radial(stops((0.0, 0, 0.0), (1.0, 2, 1.0)), 450, 350, 0, 450, 350, 350))),
        # Moved, scaled, turned, slanted.
        "R": layers(
            {"Format": f.PaintTranslate, "dx": -200, "dy": 200, "Paint": glyph("small", solid(0))},
            {"Format": f.PaintScaleAroundCenter, "scaleX": 0.5, "scaleY": 1.5, "centerX": 450, "centerY": 350,
             "Paint": glyph("small", solid(1))},
            {"Format": f.PaintRotateAroundCenter, "angle": 30, "centerX": 450, "centerY": 350,
             "Paint": glyph("small", linear(two, 300, 600))}),
        "S": {"Format": f.PaintTranslate, "dx": 0, "dy": 100, "Paint":
              {"Format": f.PaintSkew, "xSkewAngle": 20, "ySkewAngle": 0, "Paint":
               {"Format": f.PaintScaleUniform, "scale": 0.5, "Paint": glyph("box", solid(2))}}},
        "T": {"Format": f.PaintTransform, "Transform": (0.5, 0.2, -0.3, 0.6, 300, 50), "Paint": glyph("star", solid(0))},
        # The painting of a glyph turned, not the glyph.
        "U": glyph("star", {"Format": f.PaintRotateAroundCenter, "angle": 90, "centerX": 450, "centerY": 350,
                            "Paint": linear(line, 100, 800)}),
        "V": {"Format": f.PaintScale, "scaleX": 0.5, "scaleY": 0.5, "Paint": {"Format": f.PaintColrGlyph, "Glyph": "C"}},
        "W": {"Format": f.PaintVarTranslate, "dx": 0, "dy": 0, "VarIndexBase": varied(6, 7), "Paint": layers(
            glyph("small", {"Format": f.PaintVarSolid, "PaletteIndex": 0, "Alpha": 1.0, "VarIndexBase": faint}),)},
        "X": glyph("box", {"Format": f.PaintVarLinearGradient, "x0": 100, "y0": 0, "x1": 400, "y1": 0, "x2": 100,
                           "y2": 700, "VarIndexBase": longer, "ColorLine": {"Extend": "pad", "ColorStop": [
                               (0.0, 0, 1.0, 0xFFFFFFFF), (1.0, 2, 1.0, 0xFFFFFFFF)]}}),
        # A gradient of the colour of the text, which PDF cannot express.
        "Y": glyph("box", linear(stops((0.0, TEXT, 1.0), (1.0, 2, 1.0)), 100, 800)),
        # Wide enough for the limits of the picture to matter.
        "Z": solid(1),
    }
    modes = [mode.name.lower() for mode in ot.CompositeMode]
    for i, mode in enumerate(modes):
        letters[f"mode{i}"] = {
            "Format": f.PaintComposite, "CompositeMode": mode,
            "SourcePaint": glyph("star", {"Format": f.PaintSolid, "PaletteIndex": 0, "Alpha": 0.8}),
            "BackdropPaint": glyph("small", linear(stops((0.0, 1, 1.0), (1.0, 3, 1.0)), 200, 700)),
        }
    box = [(100, 0), (100, 700), (800, 700), (800, 0)]
    shapes = {
        ".notdef": polygon(box), "space": polygon([]), "box": polygon(box),
        "small": polygon([(250, 150), (250, 550), (650, 550), (650, 150)]),
        "star": polygon([(100, 0), (450, 250), (800, 0), (550, 350), (800, 700), (450, 450), (100, 700), (350, 350)]),
        **{name: polygon(box) for name in letters},
    }
    characters = {0x20: "space", 0x61: "box", 0x1F600: "C"}
    characters |= {ord(name) if len(name) == 1 else 0xE000 + int(name[4:]): name for name in letters}
    metrics = {name: (900, {"space": 0, "small": 250}.get(name, 100)) for name in shapes}
    fb = simple("", "Telchar Test Color", shapes, characters, metrics)
    fb.setupFvar([("wght", 400, 400, 900, "Weight")], [])
    store = variations.finish()
    # With variations, fontTools does not write version 0 at the same time.
    fb.setupCOLR(letters, clipBoxes={"Z": (200, 100, 700, 600)})
    fb.font["COLR"].table.VarStore = store
    fb.setupCPAL([PALETTE])
    path = OUT + "TelcharTestColor.ttf"
    fb.save(path)
    print(path, os.path.getsize(path))


def png(width, height, pixel):
    """A picture from a function that gives the colour of a pixel."""
    rows = b"".join(b"\0" + b"".join(bytes(pixel(x, y)) for x in range(width)) for y in range(height))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def quarters(size):
    """Red, green, blue, and a quarter that is not opaque."""
    def pixel(x, y):
        return [[(255, 0, 0, 255), (0, 160, 0, 255)], [(0, 0, 255, 255), (0, 0, 0, 96)]][2 * y // size][2 * x // size]
    return png(size, size, pixel)


def pictures():
    """Fonts with pictures."""
    box = polygon([(100, 0), (100, 700), (800, 700), (800, 0)])
    characters = {0x20: "space", 0x41: "A", 0x42: "B", 0x43: "C", 0x1F600: "A"}
    metrics = {".notdef": (900, 100), "space": (300, 0), "A": (1000, 100), "B": (1000, 0), "C": (900, 100)}
    shapes = {".notdef": box, "space": polygon([]), "A": polygon([(100, 50), (100, 700), (800, 700), (800, 50)]), "B": polygon([]),
              "C": box}

    # sbix: two sizes; B is the same picture as A; C has none. The places count
    # from the lower left corner of the outline, which B does not have.
    fb = simple("", "Telchar Test Sbix", shapes, characters, metrics)
    sbix = newTable("sbix")
    sbix.version, sbix.flags, sbix.numStrikes = 1, 1, 2
    for size in (10, 20):
        strike = SbixStrike(ppem=size, resolution=72)
        strike.glyphs["A"] = SbixGlyph(glyphName="A", graphicType="png ", imageData=quarters(size), originOffsetX=-1,
                                       originOffsetY=-2)
        strike.glyphs["B"] = SbixGlyph(glyphName="B", graphicType="dupe", referenceGlyphName="A")
        sbix.strikes[size] = strike
    fb.font["sbix"] = sbix
    path = OUT + "TelcharTestSbix.ttf"
    fb.save(path)
    print(path, os.path.getsize(path))

    # CBDT: image format 17 and 18 in index formats 1 and 2, without outlines.
    fb = simple("", "Telchar Test Strikes", shapes, characters, metrics)
    order = list(shapes)
    size = 20
    picture = quarters(size)
    small = struct.pack(">BBbbB", size, size, 1, 18, 22) + struct.pack(">I", len(picture)) + picture
    big = struct.pack(">BBbbBbbB", size, size, 1, 18, 22, 0, 0, 0) + struct.pack(">I", len(picture)) + picture
    data = struct.pack(">HH", 3, 0) + small + big
    first, second = order.index("A"), order.index("B")
    one = struct.pack(">HHIII", 1, 17, 4, 0, len(small))
    other = struct.pack(">HHIII", 1, 18, 4 + len(small), 0, len(big))
    entries = struct.pack(">HHIHHI", first, first, 16, second, second, 16 + len(one))
    tables = entries + one + other
    metrics_of_line = struct.pack(">bbBbbbbbbbbb", 18, -2, 22, 0, 0, 0, 0, 0, 0, 0, 0, 0)
    record = struct.pack(">IIII", 56, len(tables), 2, 0) + metrics_of_line * 2
    record += struct.pack(">HHBBBb", first, second, size, size, 32, 1)
    for tag, content in (("CBDT", data), ("CBLC", struct.pack(">HHI", 3, 0, 1) + record + tables)):
        fb.font[tag] = table = newTable(tag)
        table.__class__ = type(tag, (RawTable,), {})
        table.data = content
    for tag in ("glyf", "loca"):
        del fb.font[tag]
    path = OUT + "TelcharTestStrikes.ttf"
    fb.font["maxp"].recalc = lambda font: None
    fb.save(path)
    print(path, os.path.getsize(path))


def images():
    """A font with the table SVG: one document for several glyphs, a compressed one, and one with a viewBox."""
    box = polygon([(100, 0), (100, 700), (800, 700), (800, 0)])
    letters = "ABCDEFG"
    shapes = {".notdef": box, "space": polygon([]), **{c: box for c in letters}, "a": box}
    characters = {0x20: "space", **{ord(c): c for c in letters}, 0x61: "a", 0x1F600: "F"}
    metrics = {name: (300 if name == "space" else 900, 100) for name in shapes}
    metrics["space"] = (300, 0)
    fb = simple("", "Telchar Test Svg", shapes, characters, metrics)
    svg = 'xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"'
    # A: the colour of the text, the palette and one's own. B: gradients, opacity and lines. C: parts that are used
    # again, and a clipping path. D: groups and nested transformations.
    many = f'''<svg {svg}><defs>
<linearGradient id="l" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="gold"/><stop offset="1" stop-color="#c00"/></linearGradient>
<radialGradient id="r"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#06c" stop-opacity=".2"/></radialGradient>
<path id="leaf" d="M0 0C150 -100 150 -250 0 -350C-150 -250 -150 -100 0 0Z"/><clipPath id="c"><circle cx="450" cy="-350" r="250"/></clipPath></defs>
<g id="glyph2"><rect x="100" y="-700" width="300" height="700"/><rect x="400" y="-700" width="200" height="700" fill="var(--color0, red)"/>
<rect x="600" y="-700" width="200" height="350" fill="var(--color1)"/><rect x="600" y="-350" width="200" height="350" fill="var(--color9, lime)"/></g>
<g id="glyph3"><circle cx="450" cy="-350" r="340" fill="url(#l)"/><circle cx="450" cy="-350" r="200" fill="url(#r)"/>
<path d="M200 -150Q450 50 700 -150" fill="none" stroke="#333" stroke-width="60" stroke-linecap="round"/></g>
<g id="glyph4" clip-path="url(#c)"><g transform="translate(450 -350)"><use xlink:href="#leaf" fill="green"/>
<use xlink:href="#leaf" fill="orange" transform="rotate(120)"/><use xlink:href="#leaf" transform="rotate(240)"/></g></g>
<g transform="translate(450 -350)" fill="purple"><g id="glyph5" opacity=".5"><rect x="-300" y="-300" width="400" height="400"/>
<rect x="-100" y="-100" width="400" height="400" fill="teal"/></g></g></svg>'''
    # E: the root is the glyph, with other units. F: not compressed.
    scaled = f'<svg {svg} id="glyph6" viewBox="0 0 100 100"><path d="M10 0L45 -70L80 0Z" fill="crimson"/><text y="-20">no</text></svg>'
    last = f'<svg {svg}><g id="glyph7"><circle cx="450" cy="-350" r="330" fill="#fc3"/><circle cx="330" cy="-450" r="50"/>' \
           '<circle cx="570" cy="-450" r="50"/><path d="M250 -250Q450 -50 650 -250z" fill="#fff" stroke="#000" stroke-width="20"/></g></svg>'
    # G cannot be drawn.
    wrong = f'<svg {svg}><g id="glyph8"><rect width="9" height="9"><animate attributeName="x" to="5" dur="1s"/></rect></g></svg>'
    documents = [(2, 5, gzip.compress(many.encode(), mtime=0)), (6, 6, scaled.encode()), (7, 7, last.encode()), (8, 8, wrong.encode())]
    entries, data = struct.pack(">H", len(documents)), b""
    for first, end, document in documents:
        entries += struct.pack(">HHII", first, end, 2 + 12 * len(documents) + len(data), len(document))
        data += document
    fb.setupCPAL([[(0.1, 0.5, 0.9, 1.0), (0.9, 0.1, 0.5, 0.5)]])
    fb.font["SVG "] = table = newTable("SVG ")
    table.__class__ = type("SVG_", (RawTable,), {"compile": RawTable.compile})
    table.data = struct.pack(">HII", 0, 10, 0) + entries + data
    path = OUT + "TelcharTestSvg.ttf"
    fb.save(path)
    print(path, os.path.getsize(path))


class RawTable:
    """A table of which the bytes are given."""

    def compile(self, font):
        return self.data


layout()
marks()
syllables()
scripts()
color()
pictures()
images()
variable(False)
variable(True)
type1()
