"""Compares unpacked web fonts (WOFF, WOFF2) with fontTools (development tool).

Run from the repository root after
`cargo build --release -p telchar-fonts --examples`:

    python -I tools/verify_web_fonts.py [<font file>...]

Without arguments, the fonts in tests/fixtures/fonts/ are used. Fonts that are
not web fonts are first packed by fontTools: as WOFF, as WOFF2, and as WOFF2 with
metrics that are derived from the outlines. Then the tables that Telchar unpacks
are compared with those that fontTools reads, and with those of the original.
Brotli data are packed and unpacked by the library in Node.js, which is needed.
"""
import glob
import io
import os
import subprocess
import sys
import tempfile
import types

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import make_brotli_data as brotli_data  # noqa: E402

shim = types.ModuleType("brotli")
shim.MODE_FONT, shim.MODE_TEXT = 2, 1
shim.compress = lambda data, mode=0: brotli_data.pack_all([(bytes(data), 11, 22, mode)])[0]
shim.decompress = lambda data: brotli_data.unpack_all([bytes(data)])[0]
sys.modules.setdefault("brotli", shim)

from fontTools.ttLib import TTFont, woff2  # noqa: E402
from fontTools.ttLib.ttCollection import TTCollection  # noqa: E402

woff2.haveBrotli = True
woff2.brotli = shim
TARGET = os.environ.get("CARGO_TARGET_DIR", "target")
FORMS = ("woff", "woff2", "metrics.woff2")


def pack(font, form):
    """A font as a web font."""
    if form == "metrics.woff2":
        font.flavorData = woff2.WOFF2FlavorData(transformedTables={"glyf", "loca", "hmtx"})
    elif form == "woff2":
        font.flavorData = woff2.WOFF2FlavorData(transformedTables={"glyf", "loca"})
    font.flavor = form.split(".")[-1]
    out = io.BytesIO()
    font.save(out, reorderTables=False)
    return out.getvalue()


def open_font(source, number=-1):
    return TTFont(source, fontNumber=number, recalcBBoxes=False, recalcTimestamp=False)


def glyphs(font):
    table = font["glyf"]
    found = []
    for name in font.getGlyphOrder():
        glyph = table[name]
        glyph.expand(table)
        found.append({key: value for key, value in vars(glyph).items() if key != "data"})
    return found


def differences(ours, other):
    """The tables that are not equal."""
    names = [set(font.reader.keys()) - {"DSIG", "GlyphOrder"} for font in (ours, other)]
    # Telchar adds these to some fonts when it reads them, whatever their form is.
    if "CFF2" in names[1]:
        names[0] -= {"CFF "}
    if "CBDT" in names[1] and "glyf" not in names[1]:
        names[0] -= {"glyf", "loca"}
    wrong = sorted(names[0] ^ names[1])
    for tag in sorted(names[0] & names[1]):
        if tag == "loca":
            continue
        if tag == "glyf":
            if glyphs(ours) != glyphs(other):
                wrong.append(tag)
            continue
        a, b = ours.reader[tag], other.reader[tag]
        if tag == "head":
            # Without the sum, the flags (bit 11 is for packed fonts) and the size of places.
            a, b = (d[:8] + d[12:16] + bytes([d[16] & ~8]) + d[17:50] + d[52:] for d in (a, b))
        if a != b:
            wrong.append(tag)
    return wrong


def main():
    paths = sys.argv[1:] or sorted(glob.glob("tests/fixtures/fonts/*.[otw][to]f*"))
    checked, failed = 0, 0
    with tempfile.TemporaryDirectory() as folder:
        jobs = []
        for i, path in enumerate(paths):
            with open(path, "rb") as file:
                start = file.read(8)
            if start[:4] == b"ttcf":
                collection = TTCollection(path)
                fonts = [(number, None) for number in range(len(collection.fonts))]
            elif start == b"wOF2ttcf":
                jobs.append((path, None, path, os.path.join(folder, f"{i}"), True))
                continue
            elif start[:4] in (b"wOFF", b"wOF2"):
                jobs.append((path, None, path, os.path.join(folder, f"{i}"), False))
                continue
            else:
                fonts = [(-1, None)]
            for number, _ in fonts:
                for form in FORMS:
                    if form == "metrics.woff2" and "glyf" not in open_font(path, number):
                        continue
                    packed = os.path.join(folder, f"{i}.{number}.{form}")
                    with open(packed, "wb") as file:
                        file.write(pack(open_font(path, number), form))
                    jobs.append((f"{path} {number} {form}", (path, number), packed, packed + ".out", False))
        program = os.path.join(TARGET, "release", "examples", "unpack_fonts")
        for at in range(0, len(jobs), 50):
            args = [part for job in jobs[at:at + 50] for part in job[2:4]]
            print(subprocess.run([program, *args], capture_output=True, text=True, check=True).stdout, end="")
        for name, original, packed, out, is_collection in jobs:
            pairs = []
            if is_collection:
                # fontTools does not read these: only whether the fonts are sound.
                found = sorted(glob.glob(glob.escape(out) + ".*"))
                for one in found:
                    font = open_font(one)
                    glyphs(font)
                    font.getBestCmap()
                print(f"{name}: {len(found)} fonts")
                failed += not found
                continue
            if not os.path.exists(out):
                failed += 1
                print(f"{name}: not read")
                continue
            pairs.append(("fontTools", open_font(packed)))
            if original:
                pairs.append(("the original", open_font(*original)))
            for who, font in pairs:
                checked += 1
                wrong = differences(open_font(out), font)
                if wrong:
                    failed += 1
                    print(f"{name}: differs from {who} in {', '.join(wrong)}")
    print(f"{len(jobs)} web fonts, {checked} comparisons, {failed} differences")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
