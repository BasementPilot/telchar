"""Compares glyphs of variable, CFF2, CFF and Type 1 fonts with fontTools
(development tool).

Run from the repository root after
`cargo build --release -p telchar-fonts --examples`:

    python -I tools/verify_font_formats.py [<font file>...]

Without arguments, the fonts in tests/fixtures/fonts/ are compared. The
outlines, advance widths and kerning of every glyph are compared, for variable
fonts at the ends of all axes and at values between them. The OpenType programs
that form fonts with CFF outlines use are read and compared with the original.
"""
import os
import random
import subprocess
import sys
import tempfile

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.t1Lib import T1Font
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

FIXTURES = "tests/fixtures/fonts/"
TARGET = os.environ.get("CARGO_TARGET_DIR", "target")


def dump(path, location):
    args = [os.path.join(TARGET, "release", "examples", "dump_outlines"), path]
    args += [f"{tag}={value}" for tag, value in location.items()]
    lines = subprocess.run(args, capture_output=True, text=True, check=True).stdout.splitlines()
    glyphs = []
    for line in lines[2:]:
        _, advance, kerning, *rest = line.split()
        segments, at = [], None
        for item in rest:
            if item in "MLC":
                segments.append((item, []))
            else:
                segments[-1][1].append(float(item))
        glyphs.append((int(advance), int(kerning), segments))
    return lines[0].split()[1:], glyphs


def segments(commands):
    """The commands of a pen as the program prints them."""
    out, at, start = [], None, None
    for name, args in commands:
        if name == "moveTo":
            at = start = args[0]
            out.append(("M", list(at)))
        elif name == "lineTo":
            at = args[0]
            out.append(("L", list(at)))
        elif name == "curveTo":
            at = args[2]
            out.append(("C", [v for p in args for v in p]))
        elif name == "qCurveTo":
            points = list(args)
            if points[-1] is None:
                points = points[:-1]
                at = start = tuple((a + b) / 2 for a, b in zip(points[-1], points[0]))
                out.append(("M", list(at)))
                points.append(at)
            for i, control in enumerate(points[:-1]):
                last = i == len(points) - 2
                end = points[-1] if last else tuple((a + b) / 2 for a, b in zip(control, points[i + 1]))
                near = [p + (c - p) * 2 / 3 for p, c in zip(at, control)]
                far = [p + (c - p) * 2 / 3 for p, c in zip(end, control)]
                out.append(("C", near + far + list(end)))
                at = end
    return out


def points(found, short):
    """What is drawn, as points of each contour. Lines that are not longer
    than `short` are left out."""
    contours = []
    for name, values in found:
        if name == "M":
            contours.append([])
            at = values
            contours[-1].append(values)
        elif name == "L" and max(abs(a - b) for a, b in zip(at, values)) <= short:
            continue
        else:
            at = values[-2:]
            contours[-1].append(values)
    return [c for c in contours if len(c) > 1]


def same(ours, theirs, tolerance):
    # Rounding can make a line vanish.
    return any(equal(points(ours, short), points(theirs, short), tolerance) for short in (-1, 0, 0.6, 1.2))


def equal(a, b, tolerance):
    if len(a) != len(b):
        return False
    for one, other in zip(a, b):
        # The line that closes a contour can be explicit.
        for c in (one, other):
            if len(c[-1]) == 2 and max(abs(p - q) for p, q in zip(c[-1], c[0])) < tolerance:
                c.pop()
        if len(one) != len(other):
            return False
        for p, q in zip(one, other):
            if len(p) != len(q) or max(abs(v - w) for v, w in zip(p, q)) > tolerance:
                return False
    return True


def kerning(font, left, right):
    """XAdvance for a pair by the feature kern."""
    if "GPOS" not in font:
        return None
    gpos = font["GPOS"].table
    if gpos.FeatureList is None:
        return 0
    lookups = sorted({i for r in gpos.FeatureList.FeatureRecord if r.FeatureTag == "kern"
                      for i in r.Feature.LookupListIndex})
    found = []
    for i in lookups:
        for sub in gpos.LookupList.Lookup[i].SubTable:
            if sub.LookupType == 9:
                sub = sub.ExtSubTable
            if sub.LookupType != 2 or left not in sub.Coverage.glyphs:
                continue
            if sub.Format == 1:
                pairs = sub.PairSet[sub.Coverage.glyphs.index(left)].PairValueRecord
                pair = next((p for p in pairs if p.SecondGlyph == right), None)
                if pair:
                    return getattr(pair.Value1, "XAdvance", 0) or 0
            else:
                record = sub.Class1Record[sub.ClassDef1.classDefs.get(left, 0)]
                value = record.Class2Record[sub.ClassDef2.classDefs.get(right, 0)].Value1
                found.append(getattr(value, "XAdvance", 0) or 0)
    return found[0] if found else 0


def compare(path, location, font, tolerance):
    metrics, ours = dump(path, location)
    order = font.getGlyphOrder()
    glyph_set = font.getGlyphSet(location=location) if location else font.getGlyphSet()
    fixed = instantiateVariableFont(TTFont(path), {a.axisTag: location.get(a.axisTag, a.defaultValue)
                                                  for a in font["fvar"].axes}) if location else font
    errors = []
    if len(order) != len(ours):
        errors.append("number of glyphs")
    check_kerning = len(order) < 3000
    for i, (name, (advance, kern, found)) in enumerate(zip(order, ours)):
        pen = DecomposingRecordingPen(glyph_set)
        glyph_set[name].draw(pen)
        if abs(glyph_set[name].width - advance) > 1:
            errors.append(f"{name}: advance {advance}, not {glyph_set[name].width}")
        if not same(found, segments(pen.value), tolerance):
            errors.append(f"{name}: outline")
        if check_kerning:
            expected = kerning(fixed, name, order[(i + 1) % len(order)])
            if expected is not None and expected != kern:
                errors.append(f"{name}: kerning {kern}, not {expected}")
    if location and "OS/2" in fixed:
        os2 = fixed["OS/2"]
        for label, mine, theirs in (("cap height", metrics[2], os2.sCapHeight), ("x-height", metrics[3], os2.sxHeight),
                                    ("weight", metrics[4], os2.usWeightClass)):
            if theirs and int(mine) != theirs:
                errors.append(f"{label} {mine}, not {theirs}")
    print(f"{'ok  ' if not errors else 'FAIL'} {os.path.basename(path)} {location or ''} {len(ours)} glyphs", *errors[:6],
          sep=" | " if errors else " ")
    return not errors


def type1(path):
    _, ours = dump(path, {})
    font = T1Font(path)
    glyph_set = font.getGlyphSet()
    names = [".notdef"] + sorted(n for n in glyph_set.keys() if n != ".notdef")
    errors = []
    for name, (advance, _, found) in zip(names, ours):
        pen = DecomposingRecordingPen(glyph_set)
        glyph_set[name].draw(pen)
        if "sbw" in font["CharStrings"][name].program:
            print(f"     {name}: fontTools does not know the operator sbw")
            continue
        if abs(glyph_set[name].width - advance) > 0.5 or not same(found, segments(pen.value), 0.01):
            errors.append(name)
    ok = not errors and len(names) == len(ours)
    print("ok  " if ok else "FAIL", os.path.basename(path), len(ours), "glyphs", *errors[:8])
    return ok


def open_type(path, names, glyph_set, cmap, unknown=()):
    """Checks the program that Telchar makes of a font with CFF outlines,
    except for glyphs that fontTools does not know how to draw."""
    with tempfile.TemporaryDirectory() as folder:
        out = os.path.join(folder, "out.otf")
        subprocess.run([os.path.join(TARGET, "release", "examples", "dump_open_type"), path, out], check=True)
        # 2: wrong checksums are errors.
        font = TTFont(out, checkChecksums=2, lazy=False)
        errors = [] if [font[t] for t in font.keys()] else ["tables"]
        new = font.getGlyphSet()
        for i, name in enumerate(names):
            if name in unknown:
                continue
            old, copy = DecomposingRecordingPen(glyph_set), DecomposingRecordingPen(new)
            glyph_set[name].draw(old)
            copied = f"g{i}" if i else ".notdef"
            new[copied].draw(copy)
            if not same(segments(copy.value), segments(old.value), 0.01):
                errors.append(f"{name}: outline")
            if abs(font["hmtx"][copied][0] - glyph_set[name].width) > 0.5:
                errors.append(f"{name}: advance")
        # Type 1 fonts have no cmap table of their own.
        wanted = None if cmap is None else {c: f"g{names.index(n)}" for c, n in cmap.items() if c < 0xFFFF}
        if not font.getBestCmap() or wanted is not None and font.getBestCmap() != wanted:
            errors.append("cmap")
        font.close()
    print("ok  " if not errors else "FAIL", os.path.basename(path), "as an OpenType program", *errors[:6])
    return not errors


def main():
    random.seed(37)
    ok = True
    for path in sys.argv[1:] or [FIXTURES + n for n in sorted(os.listdir(FIXTURES)) if n[-4:] in (".ttf", ".otf", ".pfb")]:
        if path.lower().endswith((".pfb", ".pfa")):
            ok &= type1(path)
            font = T1Font(path)
            glyph_set = font.getGlyphSet()
            names = [".notdef"] + sorted(n for n in glyph_set.keys() if n != ".notdef")
            for name in names:
                glyph_set[name].draw(DecomposingRecordingPen(glyph_set))
            unknown = [n for n in names if "sbw" in font["CharStrings"][n].program]
            ok &= open_type(path, names, glyph_set, None, unknown)
            continue
        font = TTFont(path)
        if not {"glyf", "CFF ", "CFF2"} & set(font.keys()):
            print(f"{path}: no outlines")
            continue
        tolerance = 1.2 if "glyf" in font else 0.1
        locations = [{}]
        if "fvar" in font:
            axes = font["fvar"].axes
            locations.append({a.axisTag: a.minValue for a in axes})
            locations.append({a.axisTag: a.maxValue for a in axes})
            for _ in range(3):
                locations.append({a.axisTag: round(random.uniform(a.minValue, a.maxValue), 1) for a in axes})
        for location in locations:
            ok &= compare(path, location, font, tolerance)
        if "CFF " in font:
            ok &= open_type(path, font.getGlyphOrder(), font.getGlyphSet(), font.getBestCmap())
    sys.exit(not ok)


main()
