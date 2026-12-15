"""Makes JBIG2 files with the features of ITU-T T.88 that its example (H.1) lacks.

    python tools/make_jbig2_fixtures.py

Development only; needs numpy, Pillow (Group 4 coding), PyMuPDF and pypdfium2.
Writes tests/fixtures/jbig2/<name>.jb2, and <name>.bin with the pixels as the
filter of PDF has them (rows of whole bytes, black is 0).

Where the pixels are known when coding, they are what was coded; otherwise they
are what PDFium decodes. The tool reports differences: MuPDF lacks refinement of
the page and of symbols and some halftones, PDFium lacks pages and regions of
unknown height, and both lack the template with 12 adaptive pixels.
"""

import copy
import io
import pathlib
import random
import re
import struct

import fitz
import numpy as np
import pypdfium2
from PIL import Image, ImageDraw, ImageFont

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "tests/fixtures/jbig2"
SOURCE = ROOT / "crates/telchar-filters/src"

STATES = [
    (int(q, 16), int(m), int(l), s == "true")
    for q, m, l, s in re.findall(r"\((0x[0-9A-F]+), (\d+), (\d+), (true|false)\)", (SOURCE / "mq.rs").read_text("utf-8"))
]
assert len(STATES) == 47


class Mq:
    """The arithmetic encoder (Annex E.2). Contexts are named by any value."""

    def __init__(self, contexts=None):
        self.a, self.c, self.ct, self.out = 0x8000, 0, 12, bytearray([0])
        self.contexts = {} if contexts is None else contexts

    def bit(self, name, d):
        index, mps = self.contexts.get(name, (0, 0))
        qe, nmps, nlps, switch = STATES[index]
        self.a -= qe
        if d == mps:
            if self.a & 0x8000:
                self.c += qe
                return
            if self.a < qe:
                self.a = qe
            else:
                self.c += qe
            self.contexts[name] = (nmps, mps)
        else:
            if self.a < qe:
                self.c += qe
            else:
                self.a = qe
            self.contexts[name] = (nlps, mps ^ switch)
        while not self.a & 0x8000:
            self.a <<= 1
            self.c <<= 1
            self.ct -= 1
            if self.ct == 0:
                self.byte()

    def byte(self):
        if self.out[-1] != 0xFF:
            if self.c >= 0x8000000:
                self.out[-1] += 1
                if self.out[-1] == 0xFF:
                    self.c &= 0x7FFFFFF
        if self.out[-1] == 0xFF:
            self.out.append(self.c >> 20 & 0xFF)
            self.c &= 0xFFFFF
            self.ct = 7
        else:
            self.out.append(self.c >> 19 & 0xFF)
            self.c &= 0x7FFFF
            self.ct = 8

    def finish(self):
        top = self.c + self.a
        self.c |= 0xFFFF
        if self.c >= top:
            self.c -= 0x8000
        for _ in range(2):
            self.c <<= self.ct
            self.byte()
        if self.out[-1] != 0xFF:
            self.out.append(0xFF)
        return bytes(self.out[1:]) + b"\xac"

    def number(self, kind, value):
        """Annex A.2; `None` is the value out of band."""
        bits = [0 if value is not None and value >= 0 else 1]
        size = 0 if value is None else abs(value)
        for i, (low, length) in enumerate([(0, 2), (4, 4), (20, 6), (84, 8), (340, 12), (4436, 32)]):
            if size < [4, 20, 84, 340, 4436, 1 << 40][i]:
                bits += [1] * i + [0] * (i < 5) + [(size - low) >> k & 1 for k in reversed(range(length))]
                break
        before = 1
        for bit in bits:
            self.bit((kind, before), bit)
            before = before << 1 | bit if before < 256 else (before << 1 | bit) & 511 | 256

    def symbol(self, value, length):
        before = 1
        for k in reversed(range(length)):
            self.bit(("IAID", before), value >> k & 1)
            before = before << 1 | value >> k & 1


# In reading order: pixels of the template, with names for the adaptive ones.
TEMPLATES = [
    ["A4", (-1, -2), (0, -2), (1, -2), "A3", "A2", (-2, -1), (-1, -1), (0, -1), (1, -1), (2, -1), "A1",
     (-4, 0), (-3, 0), (-2, 0), (-1, 0)],
    [(-1, -2), (0, -2), (1, -2), (2, -2), (-2, -1), (-1, -1), (0, -1), (1, -1), (2, -1), "A1", (-3, 0), (-2, 0), (-1, 0)],
    [(-1, -2), (0, -2), (1, -2), (-2, -1), (-1, -1), (0, -1), (1, -1), "A1", (-2, 0), (-1, 0)],
    [(-3, -1), (-2, -1), (-1, -1), (0, -1), (1, -1), "A1", (-4, 0), (-3, 0), (-2, 0), (-1, 0)],
]
EXTENDED = ["A11", "A4", "A2", "A5", "A9", "A12", "A3", (-1, -1), (0, -1), (1, -1), "A6", "A10", "A8", "A7", "A1", (-1, 0)]
TYPICAL = ["1001101100100101", "0011110010101", "0011100101", "0110010101"]
USUAL = [[(3, -1), (-3, -1), (2, -2), (-2, -2)], [(3, -1)], [(2, -1)], [(2, -1)]]


def pixel(image, x, y):
    return int(image[y, x]) if 0 <= y < image.shape[0] and 0 <= x < image.shape[1] else 0


def generic(mq, image, template, places, typical=False, extended=False, skip=None):
    names = EXTENDED if extended else TEMPLATES[template]
    template_pixels = [places[int(p[1:]) - 1] if isinstance(p, str) else p for p in names]
    same_before = 0
    for y in range(image.shape[0]):
        if typical:
            above = image[y - 1] if y else np.zeros(image.shape[1], int)
            same = int((image[y] == above).all())
            mq.bit(("GB", tuple(map(int, TYPICAL[template]))), same ^ same_before)
            same_before = same
            if same:
                continue
        for x in range(image.shape[1]):
            if skip is not None and skip[y, x]:
                continue
            mq.bit(("GB", tuple(pixel(image, x + dx, y + dy) for dx, dy in template_pixels)), int(image[y, x]))


def refine(mq, image, reference, dx, dy, small, places=((-1, -1), (-1, -1)), typical=False):
    new = [places[0], (0, -1), (1, -1), (-1, 0)] if not small else [(-1, -1), (0, -1), (1, -1), (-1, 0)]
    old = [(0, -1), (-1, 0), (0, 0), (1, 0), (0, 1), (1, 1)] if small else \
        [places[1], (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)]
    start = (0,) * 4 + tuple(int(p == (0, 0)) for p in old)
    before = 0
    for y in range(image.shape[0]):
        around = [[pixel(reference, x - dx + i, y - dy + j) for j in (-1, 0, 1) for i in (-1, 0, 1)]
                  for x in range(image.shape[1])]
        uniform = [sum(a) in (0, 9) for a in around]
        if typical:
            now = int(all(not u or a[0] == image[y, x] for x, (u, a) in enumerate(zip(uniform, around))))
            mq.bit(("GR", start), now ^ before)
            before = now
        for x in range(image.shape[1]):
            if typical and before and uniform[x]:
                continue
            context = tuple(pixel(image, x + i, y + j) for i, j in new)
            context += tuple(pixel(reference, x - dx + i, y - dy + j) for i, j in old)
            mq.bit(("GR", context), int(image[y, x]))


def mmr(image):
    file = io.BytesIO()
    Image.fromarray((image == 0).astype(np.uint8) * 255).convert("1").save(file, "TIFF", compression="group4")
    with Image.open(file) as tiff:
        start, length, photometric = tiff.tag_v2[273], tiff.tag_v2[279], tiff.tag_v2[262]
    assert len(start) == 1 and photometric == 0 or len(start) == 1 and photometric == 1
    data = file.getvalue()[start[0]:start[0] + length[0]]
    if photometric == 1:
        return mmr_inverse(image)
    return data


def mmr_inverse(image):
    file = io.BytesIO()
    pixels = Image.fromarray((image != 0).astype(np.uint8) * 255).convert("1")
    pixels.save(file, "TIFF", compression="group4", tiffinfo={262: 1})
    with Image.open(file) as tiff:
        start, length = tiff.tag_v2[273], tiff.tag_v2[279]
    return file.getvalue()[start[0]:start[0] + length[0]]


def without_end(data):
    """Group 4 data without the pattern at the end, which is optional if the
    length is known (6.2.6). PDFium accepts no symbols with it."""
    bits = "".join(f"{b:08b}" for b in data)
    bits = bits[:bits.rindex("000000000001000000000001")]
    bits += "0" * (-len(bits) % 8)
    return bytes(int(bits[i:i + 8], 2) for i in range(0, len(bits), 8))


def standard_tables():
    text = (SOURCE / "jbig2/huffman.rs").read_text("utf-8")
    text = text[text.index("const STANDARD"):text.index("#[cfg(test)]")]
    tables = []
    for part in re.split(r"\n    \(&\[", text)[1:]:
        ranges, rest = part.split("]", 1)
        lines = [(int(a), int(b), int(c), "") for a, b, c in re.findall(r"\((-?\d+), (\d+), (\d+)\)", ranges)]
        lower, upper, oob = re.match(
            r"\s*, (None|Some\(\(-?\d+, \d+\)\)), (None|Some\(\(-?\d+, \d+\)\)), (None|Some\(\d+\))", rest).groups()
        for limit, kind in ((lower, "low"), (upper, "")):
            if limit != "None":
                low, prefix = map(int, re.findall(r"-?\d+", limit))
                lines.append((low, prefix, 32, kind))
        if oob != "None":
            lines.append((0, int(re.findall(r"\d+", oob)[0]), 0, "oob"))
        tables.append(lines)
    assert len(tables) == 15
    return tables


def codes(lengths):
    """B.3."""
    out, code = [None] * len(lengths), 0
    for length in range(1, max(lengths) + 1):
        code <<= 1
        for i, own in enumerate(lengths):
            if own == length:
                out[i] = f"{code:0{length}b}"
                code += 1
    return out


TABLES = standard_tables()


class Bits:
    def __init__(self):
        self.text = ""

    def put(self, value, length):
        self.text += f"{value:0{length}b}" if length else ""

    def number(self, table, value):
        """Codes a value with a table: a number from 1 for a standard one."""
        lines = TABLES[table - 1] if isinstance(table, int) else table
        for (low, _, length, kind), code in zip(lines, codes([line[1] for line in lines])):
            if code is None or (value is None) != (kind == "oob"):
                continue
            offset = 0 if value is None else low - value if kind == "low" else value - low
            if 0 <= offset < 1 << length or value is None:
                self.text += code
                self.put(offset, length)
                return
        raise ValueError(value)

    def align(self):
        self.text += "0" * (-len(self.text) % 8)

    def bytes(self, data):
        self.align()
        self.text += "".join(f"{b:08b}" for b in data)

    def finish(self):
        self.align()
        return bytes(int(self.text[i:i + 8], 2) for i in range(0, len(self.text), 8))


def table_segment(low, high, lines, lower, upper, oob):
    """B.2; `lines` have the lengths of prefix and range. Returns the data and the table."""
    flags = (oob is not None) | 3 << 1 | 4 << 4
    bits, table, at = Bits(), [], low
    for prefix, length in lines:
        bits.put(prefix, 4)
        bits.put(length, 5)
        table.append((at, prefix, length, ""))
        at += 1 << length
    assert at >= high
    bits.put(lower, 4)
    bits.put(upper, 4)
    table += [(low - 1, lower, 32, "low"), (high, upper, 32, "")]
    if oob is not None:
        bits.put(oob, 4)
        table.append((0, oob, 0, "oob"))
    return struct.pack(">Bii", flags, low, high) + bits.finish(), table


def text_arithmetic(mq, strips, length, log_strips, refined=None):
    """`strips`: (difference of T, [(difference of S, T in the strip, symbol, refinement)]).
    A refinement is (dw, dh, dx, dy, image, reference); `refined` are its small and places."""
    mq.number("IADT", strips[0][0])
    for dt, instances in strips[1:]:
        mq.number("IADT", dt)
        for i, (ds, t, symbol, change) in enumerate(instances):
            mq.number("IADS" if i else "IAFS", ds)
            if log_strips:
                mq.number("IAIT", t)
            mq.symbol(symbol, length)
            if refined:
                mq.number("IARI", int(change is not None))
                if change:
                    dw, dh, dx, dy, image, reference = change
                    for kind, value in zip(("IARDW", "IARDH", "IARDX", "IARDY"), (dw, dh, dx, dy)):
                        mq.number(kind, value)
                    refine(mq, image, reference, (dw >> 1) + dx, (dh >> 1) + dy, *refined)
        mq.number("IADS", None)


def text_huffman(bits, strips, symbol, log_strips, tables, refined=None, contexts=None):
    fs, ds_table, dt_table, rdw, rdh, rdx, rdy, rsize = tables
    bits.number(dt_table, strips[0][0])
    for dt, instances in strips[1:]:
        bits.number(dt_table, dt)
        for i, (ds, t, number, change) in enumerate(instances):
            bits.number(ds_table if i else fs, ds)
            bits.put(t, log_strips)
            bits.text += symbol(number)
            if refined:
                bits.put(int(change is not None), 1)
                if change:
                    dw, dh, dx, dy, image, reference = change
                    for table, value in zip((rdw, rdh, rdx, rdy), (dw, dh, dx, dy)):
                        bits.number(table, value)
                    mq = Mq(contexts)
                    refine(mq, image, reference, (dw >> 1) + dx, (dh >> 1) + dy, *refined)
                    data = mq.finish()
                    bits.number(rsize, len(data))
                    bits.bytes(data)
        bits.number(ds_table, None)


class File:
    def __init__(self, width, height, flags=1 << 6, striping=0):
        self.parts, self.number, self.size = [], 0, (width, height)
        self.add(48, struct.pack(">IIIIBH", width, height if not striping else 0xFFFFFFFF, 0, 0, flags, striping))

    def add(self, kind, data, refers=(), unknown=False, page=1):
        number, self.number = self.number, self.number + 1
        head = struct.pack(">IB", number, kind)
        if len(refers) > 4:
            head += struct.pack(">I", 7 << 29 | len(refers)) + bytes((len(refers) + 8) // 8)
        else:
            head += bytes([len(refers) << 5])
        head += bytes(refers) + bytes([page]) + struct.pack(">I", 0xFFFFFFFF if unknown else len(data))
        self.parts.append(head + data)
        return number

    def finish(self):
        return b"\x97JB2\r\n\x1a\n" + struct.pack(">BI", 1, 1) + b"".join(self.parts)


def region(image_or_size, x, y, operator=0):
    height, width = image_or_size.shape if hasattr(image_or_size, "shape") else image_or_size
    return struct.pack(">IIIIB", width, height, x, y, operator)


def places_bytes(places):
    return b"".join(struct.pack("bb", *p) for p in places)


def written(lines):
    """Pages with lines of text, whose letters are global symbols."""
    font = ImageFont.truetype(ROOT / "tests/fixtures/fonts/Inter-Regular.ttf", 26)
    glyphs, places = {}, []
    for y, line in enumerate(lines):
        x, row = 8, []
        for char in line:
            if char != " ":
                left, top, right, bottom = font.getbbox(char)
                image = Image.new("L", (right - left, bottom - top))
                ImageDraw.Draw(image).text((-left, -top), char, 255, font)
                glyphs[char] = (np.array(image) > 110).astype(int)
                row.append((6 + 36 * y + top, x + left, char))
            x += round(font.getlength(char))
        places.append(row)
    order = sorted(glyphs, key=lambda c: (glyphs[c].shape, c))
    mq, height = Mq(), 0
    for class_height, members in classes([glyphs[c] for c in order]):
        mq.number("IADH", class_height - height)
        height, width = class_height, 0
        for symbol in members:
            mq.number("IADW", symbol.shape[1] - width)
            width = symbol.shape[1]
            generic(mq, symbol, 0, USUAL[0])
        mq.number("IADW", None)
    mq.number("IAEX", 0)
    mq.number("IAEX", len(order))
    head = struct.pack(">H", 0) + places_bytes(USUAL[0]) + struct.pack(">II", len(order), len(order))
    dictionary = head + mq.finish()
    out = []
    for page in range(len(lines) // 2):
        mq, known = Mq(), np.zeros((80, 360), int)
        rows = [(t - 36 * 2 * page, s, c) for row in places[2 * page:2 * page + 2] for t, s, c in row]
        strips, before, first = [(0, None)], 0, 0
        for t in sorted({row[0] for row in rows}):
            instances, at = [], None
            for _, x, char in sorted(row for row in rows if row[0] == t):
                h, w = glyphs[char].shape
                instances.append((x - first if at is None else x - at, 0, order.index(char), None))
                first = x if at is None else first
                at = x + w - 1
                known[t:t + h, x:x + w] |= glyphs[char]
            strips.append((t - before, instances))
            before = t
        text_arithmetic(mq, strips, int(len(order) - 1).bit_length(), 0)
        count = struct.pack(">I", len(rows))
        out.append((region(known, 0, 0) + text_flags() + count + mq.finish(), known))
    return dictionary, out


def generic_segment(image, x, y, template, places=None, typical=False, extended=False, operator=0):
    places = places or USUAL[template]
    mq = Mq()
    generic(mq, image, template, places, typical, extended)
    flags = template << 1 | typical << 3 | extended << 4
    return region(image, x, y, operator) + bytes([flags]) + places_bytes(places) + mq.finish()


rng = random.Random(28)


def picture(width, height, seed):
    """Shapes, with equal rows and noise."""
    y, x = np.mgrid[:height, :width]
    image = ((x - width * 0.4) ** 2 + (y - height * 0.5) ** 2 < (height * 0.4) ** 2).astype(int)
    image ^= ((x + seed) // 5 % 3 == 0) & (y // 6 % 2 == 0)
    noise = np.array([[rng.random() < 0.03 for _ in range(width)] for _ in range(height)])
    noise[y // 4 % 2 == 1] = False
    return image ^ noise


def letters():
    """Symbols of different sizes, by height."""
    rows = [["##.", "#.#", "##.", "#.."], [".##.", "#..#", "#..#", ".##."], ["#####", "..#..", "..#..", "..#..", "..#.."],
            ["#......", "##.....", "#.#....", "#..#...", "#...#..", "#....##"]]
    return [np.array([[int(c == "#") for c in row] for row in letter]) for letter in rows]


def changed(image, dw, dh):
    """Another size of a symbol, with a few other pixels."""
    out = np.zeros((image.shape[0] + dh, image.shape[1] + dw), int)
    h, w = min(out.shape[0], image.shape[0]), min(out.shape[1], image.shape[1])
    out[:h, :w] = image[:h, :w]
    out[0, -1] ^= 1
    out[-1, 0] ^= 1
    return out


def classes(symbols):
    """Symbols by height."""
    out = {}
    for symbol in symbols:
        out.setdefault(symbol.shape[0], []).append(symbol)
    return sorted(out.items())


def symbols_arithmetic(symbols, template, places=None, contexts=None, flags=0):
    places = places or USUAL[template]
    mq, height = Mq(contexts), 0
    for class_height, members in classes(symbols):
        mq.number("IADH", class_height - height)
        height, width = class_height, 0
        for symbol in members:
            mq.number("IADW", symbol.shape[1] - width)
            width = symbol.shape[1]
            generic(mq, symbol, template, places)
        mq.number("IADW", None)
    return mq, struct.pack(">H", template << 10 | flags) + places_bytes(places)


def text_flags(huffman=0, refined=0, log_strips=0, corner=1, transposed=0, operator=0, background=0, offset=0, small=0):
    return struct.pack(">H", huffman | refined << 1 | log_strips << 2 | corner << 4 | transposed << 6 | operator << 7
                       | background << 9 | (offset & 31) << 10 | small << 15)


def some_text(count, changes=None, symbols=None, log_strips=0):
    """Text with two strips. `changes`: which symbols are refined."""
    strips, at = [(-1, None)], 0
    # The first difference of T comes after the start at 1.
    for dt, first in zip([(7, 14), (4, 7), (2, 3), (0, 2)][log_strips], (3, 2)):
        instances = []
        for i in range(4):
            symbol = (at * 3 + i // 2) % count
            change = None
            if changes and at % 2 == 1:
                dw, dh = changes[at % len(changes)]
                change = (dw, dh, at % 3 - 1, 1 - at % 2, changed(symbols[symbol], dw, dh), symbols[symbol])
            instances.append((first if i == 0 else 4 + i, rng.randrange(1 << log_strips), symbol, change))
            at += 1
        strips.append((dt, instances))
    return strips


def make():
    files = {}

    # Generic regions: all templates, usual and other places, typical rows, operators.
    file, parts = File(64, 80), []
    for i, places in enumerate([[(-5, 0), (9, -3), (2, -2), (-30, -7)], [(-4, 0)], [(6, -2)], [(-9, -1)]]):
        image = picture(64, 20, i)
        file.add(38 + i % 2, generic_segment(image, 0, 20 * i, i, places if i else USUAL[0], typical=i % 2 == 0))
        overlay = picture(30, 15, i + 3)
        file.add(39, generic_segment(overlay, 20, 20 * i + 2, i, None if i else places, i % 2 == 1, operator=[1, 2, 3, 4][i]))
        under = image[2:17, 20:50]
        image[2:17, 20:50] = [under & overlay, under ^ overlay, 1 - (under ^ overlay), overlay][i]
        parts.append(image)
    files["generic"] = (file, np.vstack(parts))

    # The template with 12 adaptive pixels, of Amendment 2.
    usual = [(-2, 0), (0, -2), (-2, -1), (-1, -2), (1, -2), (2, -1), (-3, 0), (-4, 0), (2, -2), (3, -1), (-2, -2), (-3, -1)]
    file, images = File(50, 40), [picture(50, 20, 1), picture(50, 20, 2)]
    file.add(39, generic_segment(images[0], 0, 0, 0, usual, True, True))
    moved = usual[:3] + [(7, -4), (1, -2), (2, -1), (-11, 0)] + usual[7:]
    file.add(39, generic_segment(images[1], 0, 20, 0, moved, True, True))
    files["extended"] = (file, np.vstack(images))

    # Refinement of a region and of the page, with typical prediction.
    file = File(50, 60)
    base, images = picture(50, 60, 4), []
    number = file.add(36, generic_segment(base[:30], 0, 0, 1))
    better = base[:30] ^ np.array([[rng.random() < 0.02 for _ in range(50)] for _ in range(30)])
    mq, places = Mq(), ((-3, -1), (2, 1))
    refine(mq, better, base[:30], 0, 0, False, places, True)
    file.add(43, region(better, 0, 0) + b"\x02" + places_bytes(places) + mq.finish(), [number])
    file.add(39, generic_segment(base[30:], 0, 30, 3))
    page = np.vstack([better, base[30:]])
    part = page[25:45, 5:45]
    better = part ^ np.array([[rng.random() < 0.02 for _ in range(40)] for _ in range(20)])
    mq = Mq()
    refine(mq, better, part, 0, 0, True, typical=False)
    file.add(42, region(better, 5, 25, 4) + b"\x01" + mq.finish())
    page[25:45, 5:45] = better
    files["refinement"] = (file, page)

    # Stripes of a page whose height is not known, and regions without a length.
    file, page = File(40, 50, flags=1 << 6 | 1 << 2, striping=1 << 15 | 20), np.ones((50, 40), int)
    images = [picture(40, 20, 5), picture(30, 16, 6)]
    data = generic_segment(images[0], 0, 0, 2, operator=4)
    file.add(38, struct.pack(">II", 40, 25) + data[8:] + struct.pack(">I", 20), unknown=True)
    file.add(50, struct.pack(">I", 19))
    coded = mmr(images[1])
    end = coded.find(b"\0\0")
    assert end < 0
    data = region(images[1], 4, 21, 2) + b"\x01" + coded + b"\0\0" + struct.pack(">I", 16)
    file.add(38, data, unknown=True)
    file.add(50, struct.pack(">I", 39))
    file.add(50, struct.pack(">I", 49))
    page[:20] = images[0]
    page[21:37, 4:34] ^= images[1]
    files["stripes"] = (file, page)

    # Symbols of all templates, also with contexts of another dictionary, aggregated symbols,
    # and text from all corners with refinement.
    base = letters()
    file, dictionaries, symbols = File(120, 160), [], []
    for template in range(4):
        own = [np.roll(s, template, 1) for s in base]
        mq, head = symbols_arithmetic(own, template, [(-2, 0), (-3, -1), (2, -2), (-2, -2)] if template == 0 else None,
                                      flags=1 << 9)
        mq.number("IAEX", 0)
        mq.number("IAEX", 4)
        dictionaries.append(file.add(0, head + struct.pack(">II", 4, 4) + mq.finish()))
        symbols += own
        if template == 2:
            contexts = {k: v for k, v in mq.contexts.items() if k[0] == "GB"}
            own = [s[::-1] for s in base]
            mq, head = symbols_arithmetic(own, template, contexts=contexts, flags=1 << 8)
            # Exports a symbol of the other dictionary and two own ones.
            for run in (1, 1, 2, 2, 2):
                mq.number("IAEX", run)
            number = file.add(0, head + struct.pack(">II", 3, 4) + mq.finish(), [dictionaries[-1]])
            dictionaries.append(number)
            symbols += [symbols[-3]] + own[:2]
    file.symbols = symbols
    # An aggregate of two symbols, and a refinement of one.
    mq, length = Mq(), 3
    mq.number("IADH", 6)
    mq.number("IADW", 9)
    mq.number("IAAI", 2)
    last = symbols[-4:]
    text_arithmetic(mq, [(-1, None), (1, [(0, 0, 0, None), (1, 0, 1, (1, 2, 0, 0, changed(last[1], 1, 2), last[1]))])],
                    length, 0, (False, ((-1, -1), (-1, -1))))
    mq.number("IADW", -2)
    mq.number("IAAI", 1)
    mq.symbol(3, length)
    mq.number("IARDX", 1)
    mq.number("IARDY", -1)
    refine(mq, changed(last[3], 0, 0), last[3], 1, -1, False)
    mq.number("IADW", None)
    for run in (4, 2):
        mq.number("IAEX", run)
    head = struct.pack(">H", 2) + places_bytes(USUAL[0]) + places_bytes([(-1, -1), (-1, -1)])
    aggregated = file.add(0, head + struct.pack(">II", 2, 2) + mq.finish(), [dictionaries[-1]])
    refers = dictionaries + [aggregated]
    assert len(refers) > 4 and len(symbols) == 19
    for i in range(8):
        corner, transposed = i % 4, i // 4
        mq, log_strips = Mq(), i % 4
        changes = [(1, 0), (-1, 1), (0, -1), (2, 2)] if i % 2 == 0 else None
        refined = (i % 4 == 0, ((-2, -1), (1, 1))) if changes else None
        strips = some_text(len(symbols), changes, symbols, log_strips)
        text_arithmetic(mq, [strips[0]] + strips[1:], 5, log_strips, refined)
        data = region((36, 56), 4 + 60 * (i % 2), 2 + 40 * (i // 2))
        data += text_flags(refined=int(bool(refined)), log_strips=log_strips, corner=corner, transposed=transposed,
                           operator=[0, 2, 0, 3][i % 4], background=int(i == 3), offset=[-2, 0, 3][i % 3],
                           small=int(bool(refined) and refined[0]))
        if refined and not refined[0]:
            data += places_bytes(refined[1])
        file.add(7, data + struct.pack(">I", 8) + mq.finish(), refers)
    files["text"] = (file, None)

    # Everything that has Huffman codes: own tables, stored and Group 4 symbols, refined ones.
    file = File(120, 100)
    data, widths = table_segment(-8, 24, [(3, 3), (1, 3), (3, 4)], 5, 5, 4)
    width_table = file.add(53, data)
    data, sizes = table_segment(0, 64, [(2, 4), (1, 4), (3, 5)], 0, 3, None)
    size_table = file.add(53, data)
    symbols = letters()
    bits, height = Bits(), 0
    for i, (class_height, members) in enumerate(classes(symbols)):
        bits.number(5, class_height - height)
        height, width = class_height, 0
        for symbol in members:
            bits.number(widths, symbol.shape[1] - width)
            width = symbol.shape[1]
        bits.number(widths, None)
        stacked = np.hstack(members)
        if i % 2 == 0:
            bits.number(sizes, 0)
            stored = np.packbits(stacked.astype(np.uint8), axis=1).tobytes()
            bits.bytes(stored)
        else:
            coded = without_end(mmr(stacked))
            bits.number(sizes, len(coded))
            bits.bytes(coded)
    bits.number(1, 0)
    bits.number(1, 4)
    head = struct.pack(">HII", 1 | 1 << 2 | 3 << 4 | 1 << 6, 4, 4)
    first = file.add(0, head + bits.finish(), [width_table, size_table])
    other = copy.deepcopy(file)
    bits, contexts = Bits(), {}
    bits.number(4, 6)
    bits.number(2, 9)
    bits.number(1, 2)
    fixed = lambda number: f"{number:03b}"
    refined = (True, None)
    change = (0, 1, 0, 0, changed(symbols[2], 0, 1), symbols[2])
    text_huffman(bits, [(1, None), (1, [(0, 0, 1, None), (1, 0, 2, change)])], fixed, 0,
                 (6, 8, 11, 15, 15, 15, 15, 1), refined, contexts)
    bits.number(2, 0)
    bits.number(1, 1)
    bits.text += fixed(3)
    bits.number(15, 0)
    bits.number(15, 1)
    mq = Mq(contexts)
    refine(mq, changed(symbols[3], 2, 0), symbols[3], 0, 1, *refined)
    data = mq.finish()
    bits.number(1, len(data))
    bits.bytes(data)
    bits.number(2, None)
    bits.number(1, 4)
    bits.number(1, 2)
    head = struct.pack(">HII", 1 | 1 << 1 | 1 << 12, 2, 2)
    second = other.add(0, head + bits.finish(), [first])
    for i, (selected, tables) in enumerate([
        (0, (6, 8, 11, 14, 14, 14, 14, 1)),
        (1 | 1 << 2 | 1 << 4 | 0x55 << 6, (7, 9, 12, 15, 15, 15, 15, 1)),
        (0 | 2 << 2 | 2 << 4 | 0x55 << 6 | 1 << 14, (6, 10, 13, 15, 15, 15, 15, sizes)),
        (3 << 2 | 0x55 << 6, (6, widths, 11, 15, 15, 15, 15, 1)),
        (0, (6, 8, 11, 14, 14, 14, 14, 1)),
    ]):
        # The last region is in a file of its own, with the symbols of both dictionaries.
        last = i == 4
        i %= 4
        lengths = [2, 2, 2, 3, 4, 4] if last else [1, 2, 3, 3]
        assigned = codes(lengths)
        runs = [0] * 35
        runs[1], runs[2], runs[3], runs[4] = 2, 2, 2, 2
        run_codes = codes(runs)
        bits = Bits()
        for run in runs:
            bits.put(run, 4)
        for length in lengths:
            bits.text += run_codes[length]
        bits.align()
        changes = [(1, 0), (0, 1), (0, -1), (1, 1)] if i else None
        refined = (i == 2, ((-1, -1), (-1, 0))) if changes else None
        strips = [(1, None)] + [(dt + 2, s) for dt, s in some_text(4, changes, symbols, i)[1:]]
        if i == 3:
            strips = [strips[0]] + [(dt, [s[0]] + [(a[0] - 8, *a[1:]) for a in s[1:]]) for dt, s in strips[1:]]
        if last:
            strips = [(dt, s and [(*a[:2], [4, 5, 1, 0][j], None) for j, a in enumerate(s)]) for dt, s in strips]
        text_huffman(bits, strips, lambda n: assigned[n], i, tables, refined, {})
        data = region((40, 56), 4 + 60 * (i % 2), 4 + 48 * (i // 2))
        data += text_flags(1, int(bool(refined)), i, corner=[1, 0, 1, 2][i], transposed=int(i == 2), offset=3 * (i == 3),
                           small=int(bool(refined) and refined[0]))
        data += struct.pack(">H", selected)
        if refined and not refined[0]:
            data += places_bytes(refined[1])
        refers = [first] + ([second] if last else [size_table] if i == 2 else [width_table] if i == 3 else [])
        (other if last else file).add(7, data + struct.pack(">I", 8) + bits.finish(), refers)
    files["huffman"] = (file, None)
    files["huffman-aggregated"] = (other, None)

    # Halftones: all templates, turned grids, cells outside, operators.
    file, drawn = File(96, 120), np.zeros((120, 96), int)
    order = np.array([[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]])
    for i in range(6):
        levels = 17 if i % 2 == 0 else 9
        patterns = [(order < level * 16 // (levels - 1)).astype(int) for level in range(levels)]
        patterns = [np.hstack([p, p[:, :i % 3]]) for p in patterns]
        stacked, width = np.hstack(patterns), patterns[0].shape[1]
        template = i if i < 4 else None
        grid = (9, 8)
        gray = np.array([[(x * 2 + y * 3 + i) % levels for x in range(grid[0])] for y in range(grid[1])])
        vector = [(4 * 256, 0), (3 * 256, 2 * 256), (5 * 256, 128), (900, 300), (4 * 256, 256), (1100, 90)][i]
        origin = [(0, 0), (-600, 4000), (512, 300), (0, 2600), (0, 1800), (300, 600)][i]
        skip = None
        y, x = np.mgrid[:grid[1], :grid[0]]
        px = origin[0] + y * vector[1] + x * vector[0] >> 8
        py = origin[1] + y * vector[0] - x * vector[1] >> 8
        if i in (1, 3):
            skip = (px + width <= 0) | (px >= 40) | (py + 4 <= 0) | (py >= 34)
            assert skip.any()
            gray[skip] = 0
        coded = gray ^ gray >> 1
        planes = [coded >> k & 1 for k in reversed(range(int(levels - 1).bit_length()))]
        if template is None:
            data = mmr(stacked)
            rows = b"".join(mmr(plane) for plane in planes)
        else:
            mq = Mq()
            generic(mq, stacked, template, [(-width, 0)] + USUAL[0][1:])
            data, mq = mq.finish(), Mq()
            places = [(3, -1) if template <= 1 else (2, -1)] + USUAL[0][1:]
            for plane in planes:
                generic(mq, plane, template, places, skip=skip)
            rows = mq.finish()
        flags = int(template is None) | (template or 0) << 1
        number = file.add(16, struct.pack(">BBBI", flags, width, 4, levels - 1) + data)
        background = int(i in (2, 5))
        flags |= int(skip is not None) << 3 | [0, 2, 3, 4, 0, 1][i] << 4 | background << 7
        head = region((34, 40), 4 + 46 * (i % 2), 3 + 38 * (i // 2)) + bytes([flags])
        head += struct.pack(">IIiiHH", *grid, *origin, *vector)
        file.add(23, head + rows, [number])
        # The same with pixels: 6.6.5, with margins for what is outside.
        cells = np.full((34 + 200, 40 + 200), background)
        for at in np.ndindex(*gray.shape):
            part = cells[100 + py[at]:104 + py[at], 100 + px[at]:100 + px[at] + width]
            value = patterns[gray[at]]
            part[:] = [part | value, part ^ value, 1 - (part ^ value), value, part | value, part & value][i]
        left, top = 4 + 46 * (i % 2), 3 + 38 * (i // 2)
        drawn[top:top + 34, left:left + 40] |= cells[100:134, 100:140]
    files["halftone"] = (file, drawn)

    # An upright halftone, which all known readers show.
    file = File(360, 80)
    patterns = [(order < level).astype(int) for level in range(17)]
    y, x = np.mgrid[:20, :90]
    gray = np.clip(8 + 5 * np.sin(x / 9) + 5 * np.cos((x + 3 * y) / 14), 0, 16).round().astype(int)
    mq = Mq()
    generic(mq, np.hstack(patterns), 0, [(-4, 0)] + USUAL[0][1:])
    number = file.add(16, struct.pack(">BBBI", 0, 4, 4, 16) + mq.finish())
    mq, coded = Mq(), gray ^ gray >> 1
    for k in reversed(range(5)):
        generic(mq, coded >> k & 1, 0, USUAL[0])
    head = region((80, 360), 0, 0) + b"\0" + struct.pack(">IIiiHH", 90, 20, 0, 0, 1024, 0)
    file.add(23, head + mq.finish(), [number])
    files["waves"] = (file, np.vstack([np.hstack([patterns[v] for v in row]) for row in gray]))
    return files


def pages():
    """Two pages with global symbols: a file, and the pixels of its pages."""
    dictionary, contents = written(["JBIG2: the letters of", "both pages are in one", "stream of symbols, which", "they share as globals"])
    parts, number = [b"\x97JB2\r\n\x1a\n" + struct.pack(">BI", 1, len(contents))], 1
    segment = lambda number, kind, refers, page, data: (
        struct.pack(">IBB", number, kind, len(refers) << 5 | 1) + bytes(refers) + struct.pack(">BI", page, len(data)) + data)
    parts.append(segment(0, 0, [], 0, dictionary))
    for i, (text, known) in enumerate(contents):
        info = struct.pack(">IIIIBH", known.shape[1], known.shape[0], 0, 0, 0, 0)
        for kind, refers, data in ((48, [], info), (7, [0], text), (49, [], b"")):
            parts.append(segment(number, kind, refers, i + 1, data))
            number += 1
    parts.append(segment(number, 51, [], 0, b""))
    return b"".join(parts), np.vstack([known for _, known in contents])


def pdf(file, width, height):
    """A page of 1 point per pixel with the image."""
    stream = lambda entries, data: b"<<%s/Length %d>>stream\n%s\nendstream" % (entries, len(data), data)
    image = b"/Type/XObject/Subtype/Image/Width %d/Height %d/ColorSpace/DeviceGray/BitsPerComponent 1/Filter/JBIG2Decode"
    objects = [
        b"<</Type/Catalog/Pages 2 0 R>>",
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 %d %d]/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>>>>>" % (width, height),
        stream(b"", b"%d 0 0 %d 0 0 cm /I Do" % (width, height)),
        stream(image % (width, height), b"".join(file.parts)),
    ]
    out, offsets = b"%PDF-1.7\n", []
    for i, data in enumerate(objects):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (i + 1, data)
    start = len(out)
    out += b"xref\n0 6\n0000000000 65535 f \n" + b"".join(b"%010d 00000 n \n" % o for o in offsets)
    return out + b"trailer<</Root 1 0 R/Size 6>>\nstartxref\n%d\n%%%%EOF" % start


def engines(file):
    data = pdf(file, *file.size)
    pdfium = pypdfium2.PdfDocument(data)[0].render(scale=1).to_pil().convert("L")
    page = fitz.open(stream=data, filetype="pdf")[0].get_pixmap(colorspace=fitz.csGRAY)
    mupdf = Image.frombytes("L", (page.width, page.height), page.samples)
    return {"PDFium": (np.array(pdfium) < 128).astype(int), "MuPDF": (np.array(mupdf) < 128).astype(int)}


def main():
    fitz.TOOLS.mupdf_display_errors(False)
    OUT.mkdir(parents=True, exist_ok=True)
    for name, (file, known) in make().items():
        seen = engines(file)
        if known is None:
            known = seen["PDFium"]
            print(name, "engines agree:", bool((known == seen["MuPDF"]).all()), "black:", int(known.sum()))
        else:
            print(name, *(f"{engine}: {int((pixels != known).sum())} pixels differ;" for engine, pixels in seen.items()))
        (OUT / f"{name}.jb2").write_bytes(file.finish())
        (OUT / f"{name}.bin").write_bytes(pad(known))
    data, known = pages()
    (OUT / "pages.jb2").write_bytes(data)
    (OUT / "pages.bin").write_bytes(pad(known))


def pad(known):
    """Unused bits are 1, like white."""
    wide = np.zeros((known.shape[0], -known.shape[1] % 8), int)
    return np.packbits((np.hstack([known, wide]) == 0).astype(np.uint8), axis=1).tobytes()


if __name__ == "__main__":
    main()
