"""Independent check of reading GIF, BMP, TIFF and WebP files (development tool only).

This program writes images in many variants, partly with code of its own and partly
with Pillow (libtiff). Their pixels are known, or Pillow and MuPDF say what they
are. Telchar shall decode the same, and MuPDF shall show the same in a PDF file with
all of them.

usage: cargo build -p telchar-images -p telchar --examples
       python -I tools/verify_image_files.py [--fixtures] [<image>...]

Other files are compared with Pillow. With --fixtures, small files for the tests
are written to tests/fixtures/images/files instead, with a list of what they show.
"""
import io
import itertools
import pathlib
import random
import struct
import subprocess
import sys
import tempfile
import zlib

import fitz
from PIL import Image, ImageSequence

SUFFIX = ".exe" if sys.platform == "win32" else ""
TOOL = str(pathlib.Path(f"target/debug/examples/decode_image{SUFFIX}").absolute())
TO_PDF = str(pathlib.Path(f"target/debug/examples/from_images{SUFFIX}").absolute())
FIXTURES = pathlib.Path("tests/fixtures/images/files")
CHANCE = random.Random(56)


def pack(samples, bits, order=">"):
    """A row of samples, high bit first."""
    if bits == 16:
        return struct.pack(f"{order}{len(samples)}H", *samples)
    if bits == 8:
        return bytes(samples)
    samples = list(samples) + [0] * (-len(samples) % (8 // bits))
    out = bytearray()
    for i in range(0, len(samples), 8 // bits):
        value = 0
        for sample in samples[i:i + 8 // bits]:
            value = value << bits | sample
        out.append(value)
    return bytes(out)


def lzw(data, low=False):
    """LZW codes of TIFF files; with `low` in the way of old files."""
    out, bits, count = bytearray(), 0, 0

    def put(code, width):
        nonlocal bits, count
        if low:
            bits |= code << count
        else:
            bits = bits << width | code
        count += width
        while count >= 8:
            if low:
                out.append(bits & 255)
                bits >>= 8
            else:
                out.append(bits >> count - 8)
                bits &= (1 << count - 8) - 1
            count -= 8

    early = 0 if low else 1
    table, width, word = {bytes([i]): i for i in range(256)}, 9, b""
    following = 258
    put(256, 9)
    for byte in data:
        longer = word + bytes([byte])
        if longer in table:
            word = longer
            continue
        put(table[word], width)
        table[longer] = following
        following += 1
        # The reader is one code behind.
        if following - 1 + early >= 1 << width and width < 12:
            width += 1
        if following >= 4094:
            put(256, width)
            table, width, following = {bytes([i]): i for i in range(256)}, 9, 258
        word = bytes([byte])
    if word:
        put(table[word], width)
        following += 1
        if following - 1 + early >= 1 << width and width < 12:
            width += 1
    put(257, width)
    if count:
        put(0, 8 - count)
    return bytes(out)


def packbits(data):
    out, i = bytearray(), 0
    while i < len(data):
        run = 1
        while i + run < len(data) and run < 128 and data[i + run] == data[i]:
            run += 1
        if run > 2:
            out += bytes([257 - run, data[i]])
            i += run
        else:
            part = data[i:i + CHANCE.randint(1, 128)]
            out += bytes([len(part) - 1]) + part
            i += len(part)
    return bytes(out)


COMPRESSIONS = {"none": (1, bytes), "lzw": (5, lzw), "oldlzw": (5, lambda d: lzw(d, True)),
                "deflate": (8, zlib.compress), "olddeflate": (32946, zlib.compress), "packbits": (32773, packbits)}


def tiff(width, height, samples, bits, photometric, pixel, *, order="<", big=False, compression="none", planar=False,
         tile=None, rows=None, predictor=False, extra=(), palette=None, reverse=False, orientation=1, tags=(),
         subsampling=None):
    """A TIFF file. `pixel(x, y)` returns the samples."""
    code, encode = COMPRESSIONS[compression]
    block_width, block_height = tile or (width, rows or height)

    def block(left, top, which):
        lines = []
        down = block_height if tile else min(block_height, height - top)
        if subsampling:
            h, v = subsampling
            out = bytearray()
            for y in range(0, down, v):
                for x in range(0, block_width, h):
                    at = lambda i, j: pixel(min(left + x + i, width - 1), min(top + y + j, height - 1))
                    out += bytes(at(i, j)[0] for j in range(v) for i in range(h)) + bytes(at(0, 0)[1:3])
            return bytes(out)
        for y in range(top, top + down):
            values = [pixel(min(x, width - 1), min(y, height - 1)) for x in range(left, left + block_width)]
            line = [value[which] for value in values] if planar else [s for value in values for s in value]
            if predictor:
                step = 1 if planar else samples
                line = [(s - (line[i - step] if i >= step else 0)) % (1 << bits) for i, s in enumerate(line)]
            lines.append(pack(line, bits, order))
        return b"".join(lines)

    planes = range(samples) if planar else [0]
    blocks = [encode(block(x, y, which)) for which in planes
              for y in range(0, height, block_height) for x in range(0, width, block_width)]
    if reverse:
        mirrored = bytes(int(f"{i:08b}"[::-1], 2) for i in range(256))
        blocks = [data.translate(mirrored) for data in blocks]
    fields = {256: (4, [width]), 257: (4, [height]), 258: (3, [bits] * samples), 259: (3, [code]),
              262: (3, [photometric]), 277: (3, [samples]), 284: (3, [2 if planar else 1])}
    if tile:
        fields |= {322: (4, [tile[0]]), 323: (4, [tile[1]])}
    else:
        fields[278] = (4, [block_height])
    if predictor:
        fields[317] = (3, [2])
    if extra:
        fields[338] = (3, list(extra))
    if palette:
        fields[320] = (3, [c[i] * 257 for i in range(3) for c in palette])
    if reverse:
        fields[266] = (3, [2])
    if orientation != 1:
        fields[274] = (3, [orientation])
    if subsampling:
        fields[530] = (3, list(subsampling))
    fields |= dict(tags)
    body = bytearray()
    offsets = []
    base = 16 if big else 8
    for data in blocks:
        body += b"\0" * (len(body) % 2)
        offsets.append(base + len(body))
        body += data
    where, count = (324, 325) if tile else (273, 279)
    wide = 16 if big else 4
    fields |= {where: (wide, offsets), count: (wide, [len(data) for data in blocks])}
    entries = b""
    size = 8 if big else 4
    for tag, (kind, values) in sorted(fields.items()):
        if kind == 5:
            data = b"".join(struct.pack(order + "II", *value) for value in values)
        elif kind == 7:
            data, values = values, values
        else:
            data = struct.pack(f"{order}{len(values)}{ {3: 'H', 4: 'I', 16: 'Q'}[kind] }", *values)
        if len(data) > size:
            body += b"\0" * (len(body) % 2)
            place = base + len(body)
            body += data
            data = struct.pack(order + ("Q" if big else "I"), place)
        entries += struct.pack(order + ("HHQ" if big else "HHI"), tag, kind, len(values)) + data.ljust(size, b"\0")
    body += b"\0" * (len(body) % 2)
    place = base + len(body)
    mark = b"II" if order == "<" else b"MM"
    if big:
        head = mark + struct.pack(order + "HHHQ", 43, 8, 0, place)
        return head + body + struct.pack(order + "Q", len(fields)) + entries + bytes(8)
    return mark + struct.pack(order + "HI", 42, place) + body + struct.pack(order + "H", len(fields)) + entries + bytes(4)


def noise(width, height, samples, bits):
    """Pixels with areas and with noise."""
    greatest = (1 << bits) - 1
    table = [[tuple(CHANCE.randint(0, greatest) if (x // 5 + y // 4) % 3 else (x * 9 + y * 5 + c * 40) % (greatest + 1)
                    for c in range(samples)) for x in range(width)] for y in range(height)]
    return lambda x, y: table[y][x]


def scaled(value, bits):
    return value >> 8 if bits == 16 else value * 255 // ((1 << bits) - 1)


def rgba(width, height, color):
    return width, height, bytes(c for y in range(height) for x in range(width) for c in color(x, y))


def turned(image, orientation):
    """The upright image, made by Pillow."""
    width, height, data = image
    picture = Image.frombytes("RGBA", (width, height), data)
    way = {2: 0, 3: 3, 4: 1, 5: 5, 6: 4, 7: 6, 8: 2}.get(orientation)
    if way is not None:
        picture = picture.transpose(Image.Transpose(way))
    return (*picture.size, picture.tobytes())


def own_tiffs():
    """Name, file, and what it shows."""
    width, height = 37, 29
    number = 0
    for photometric, bits, samples in [(0, 1, 1), (1, 1, 1), (0, 2, 1), (1, 4, 1), (0, 8, 1), (1, 16, 1), (2, 8, 3),
                                       (2, 16, 3), (3, 1, 1), (3, 4, 1), (3, 8, 1), (5, 8, 4), (2, 8, 4), (1, 8, 2),
                                       (2, 16, 4), (5, 8, 5), (2, 4, 3), (0, 1, 2)]:
        for compression in COMPRESSIONS:
            pixel = noise(width, height, samples, bits)
            palette = [tuple(CHANCE.randint(0, 255) for _ in range(3)) for _ in range(1 << bits)] if photometric == 3 else None
            main = {0: 1, 1: 1, 2: 3, 3: 1, 5: 4}[photometric]
            extra = [2] + [0] * (samples - main - 1) if samples > main else []
            orientation = CHANCE.choice([1, 1, 2, 3, 4, 5, 6, 7, 8])
            options = {
                "order": CHANCE.choice("<>"), "big": CHANCE.random() < 0.3, "planar": CHANCE.random() < 0.4,
                "tile": CHANCE.choice([None, (16, 16), (32, 16), (48, 32)]), "rows": CHANCE.choice([None, 1, 7, 29]),
                "predictor": bits >= 8 and compression not in ("none", "packbits") and CHANCE.random() < 0.6,
                "reverse": CHANCE.random() < 0.2 and compression != "oldlzw"}

            def color(x, y, p=pixel, b=bits, kind=photometric, n=main, table=palette, count=samples):
                s = [scaled(v, b) for v in p(x, y)]
                alpha = s[n] if count > n else 255
                if kind in (0, 1):
                    return [s[0] if kind else 255 - s[0]] * 3 + [alpha]
                if kind == 3:
                    return [*table[p(x, y)[0]], alpha]
                if kind == 5:
                    return [(255 - c) * (255 - s[3]) // 255 for c in s[:3]] + [alpha]
                return s[:3] + [alpha]

            data = tiff(width, height, samples, bits, photometric, pixel, compression=compression, extra=extra,
                        palette=palette, orientation=orientation, **options)
            what = [k for k, v in options.items() if v and k not in ("order", "rows")]
            name = f"own-{number:03}-{photometric}-{bits}x{samples}-{compression}-o{orientation}-{'-'.join(what)}.tif"
            yield name, data, turned(rgba(width, height, color), orientation), 0
            number += 1
    # Colours that are mixed according to their opacity.
    for bits in (8, 16):
        most = (1 << bits) - 1
        plain = noise(width, height, 4, bits)

        def mixed(x, y):
            *color, alpha = plain(x, y)
            return [(c * alpha + most // 2) // most for c in color] + [alpha]

        yield (f"own-premultiplied-{bits}.tif", tiff(width, height, 4, bits, 2, mixed, extra=[1]),
               rgba(width, height, lambda x, y: [scaled(v, bits) for v in plain(x, y)]), "mixed")


def lines(width, height):
    """A picture with letters in black and white."""
    from PIL import ImageDraw
    image = Image.new("1", (width, height), 1)
    draw = ImageDraw.Draw(image)
    for y in range(0, height, 11):
        draw.text((CHANCE.randint(0, 9), y), "".join(CHANCE.choice("abcdefgXYZ 123") for _ in range(width // 6)), fill=0)
    return image


def pillow_files():
    """Files of libtiff and Pillow, which they read as well."""
    photo = Image.new("RGB", (90, 70))
    photo.putdata([(x * 2 + y % 9, y * 3, (x * y) % 256) for y in range(70) for x in range(90)])
    scan = lines(203, 77)
    number = 0

    def saved(image, kind, **options):
        nonlocal number
        out = io.BytesIO()
        image.save(out, kind, **options)
        number += 1
        name = "-".join(str(v) for v in options.values() if isinstance(v, (str, int)))
        suffix = "tif" if kind == "TIFF" else kind.lower()
        return f"pillow-{number:03}-{image.mode}-{name}.{suffix}", out.getvalue()

    for compression in ["raw", "tiff_ccitt", "group3", "group4", "tiff_lzw", "tiff_adobe_deflate", "packbits"]:
        for rows in (5, 77):
            yield *saved(scan, "TIFF", compression=compression, tiffinfo={278: rows}), None, 0
    yield *saved(scan, "TIFF", compression="group3", tiffinfo={292: 1}), None, 0
    for image in [photo, photo.convert("L"), photo.convert("P"), photo.convert("RGBA"), photo.convert("CMYK"),
                  photo.convert("LA"), photo.convert("I;16")]:
        for compression in ["raw", "tiff_lzw", "tiff_adobe_deflate", "packbits"]:
            yield *saved(image, "TIFF", compression=compression), None, 0
    for image in [photo, photo.convert("L")]:
        # The decoders of JPEG data round differently.
        yield *saved(image, "TIFF", compression="jpeg", quality=95), None, 8
        yield *saved(image, "TIFF", compression="jpeg", quality=95, tiffinfo={278: 16}), None, 8
    for image in [photo, photo.convert("L"), photo.convert("P"), photo.convert("1"), photo.convert("RGBA")]:
        yield *saved(image, "BMP"), None, 0
    clear = photo.convert("P", palette=Image.Palette.ADAPTIVE, colors=31)
    for interlace in (0, 1):
        yield *saved(photo.convert("P"), "GIF", interlace=interlace), None, 0
        yield *saved(clear, "GIF", interlace=interlace, transparency=3), None, 0
        yield *saved(scan, "GIF", interlace=interlace), None, 0
        yield *saved(photo.convert("L"), "GIF", interlace=interlace), None, 0
        yield *saved(clear, "GIF", interlace=interlace, save_all=True, append_images=[photo.convert("P")]), None, 0


def ycc_files():
    width, height = 35, 27
    pixel = noise(width, height, 3, 8)
    for subsampling in [(1, 1), (2, 1), (2, 2), (4, 2), (1, 2)]:
        for compression, rows in [("none", None), ("lzw", 8)]:
            h, v = subsampling

            def color(x, y):
                top = y // rows * rows if rows else 0
                luma = pixel(x, y)[0]
                _, cb, cr = pixel(x // h * h, top + (y - top) // v * v)
                red = luma + (cr - 128) * 1.402
                blue = luma + (cb - 128) * 1.772
                green = (luma - 0.299 * red - 0.114 * blue) / 0.587
                return [min(255, max(0, round(c))) for c in (red, green, blue)] + [255]

            data = tiff(width, height, 3, 8, 6, pixel, compression=compression, rows=rows, subsampling=subsampling)
            yield f"own-ycc-{h}{v}-{compression}.tif", data, rgba(width, height, color), 2


def bmp(width, height, bits, rows, *, size=40, compression=0, down=False, colors=b"", masks=b"", tail=b"", extra=b""):
    """A BMP file from rows beginning at the top, or from compressed data."""
    if isinstance(rows, bytes):
        pixels = rows
    else:
        padded = [row + bytes(-len(row) % 4) for row in rows]
        pixels = b"".join(padded if down else reversed(padded))
    if size == 12:
        header = struct.pack("<IHHHH", 12, width, height, 1, bits)
    else:
        count = len(colors) // 4
        header = struct.pack("<IiiHHIIiiII", size, width, -height if down else height, 1, bits, compression, len(pixels),
                             2835, 2835, count, 0)
        header += extra if size > 40 else b""
        header = header.ljust(size, b"\0")
    middle = header + masks + colors
    start = 14 + len(middle)
    return b"BM" + struct.pack("<IHHI", start + len(pixels) + len(tail), 0, 0, start) + middle + pixels + tail


def run_lengths(pixel, width, height, bits):
    """RLE4 or RLE8 with all that they permit."""
    out, shown = bytearray(), {}
    y = 0
    while y < height:
        line = height - 1 - y
        x = 0
        while x < width:
            kind = CHANCE.randint(0, 3)
            if kind == 0:
                # Left out: index 0.
                step = min(CHANCE.randint(1, 5), width - x)
                out += bytes([0, 2, step, 0])
                x += step
                continue
            count = min(CHANCE.randint(1, 20), width - x)
            values = [pixel(x + i, line)[0] for i in range(count)]
            if kind == 1 and count > 2:
                packed = pack(values, bits)
                out += bytes([0, count]) + packed + bytes(len(packed) % 2)
            else:
                first, second = values[0], values[0] if bits == 8 else values[-1]
                out += bytes([count, first if bits == 8 else first << 4 | second])
                values = [(first, second)[i % 2] for i in range(count)]
            shown |= {(x + i, line): value for i, value in enumerate(values)}
            x += count
        out += b"\0\0"
        y += 1
        if y == 5:
            # Two rows are left out.
            out += bytes([0, 2, 0, 2])
            y += 2
    return bytes(out) + b"\0\1", lambda x, y: shown.get((x, y), 0)


def bmp_files():
    width, height = 33, 21
    for bits in (1, 2, 4, 8):
        pixel = noise(width, height, 1, bits)
        palette = [tuple(CHANCE.randint(0, 255) for _ in range(3)) for _ in range(1 << bits)]
        color = lambda x, y, p=pixel, t=palette: [*t[p(x, y)[0]], 255]
        rows = [pack([pixel(x, y)[0] for x in range(width)], bits) for y in range(height)]
        entries = b"".join(bytes([b, g, r, 0]) for r, g, b in palette)
        for size, down in itertools.product((40, 108, 124), (False, True)):
            yield (f"own-{bits}-{size}-{down}.bmp", bmp(width, height, bits, rows, size=size, down=down, colors=entries),
                   rgba(width, height, color), 0)
        small = b"".join(bytes([b, g, r]) for r, g, b in palette)
        yield f"own-{bits}-os2.bmp", bmp(width, height, bits, rows, size=12, colors=small), rgba(width, height, color), 0
        if bits >= 4:
            for i in range(5):
                data, index = run_lengths(pixel, width, height, bits)
                shown = rgba(width, height, lambda x, y: [*palette[index(x, y)], 255])
                code = 1 if bits == 8 else 2
                yield f"own-rle{bits}-{i}.bmp", bmp(width, height, bits, data, compression=code, colors=entries), shown, 0
    masks = {"555": (16, (0x7C00, 0x3E0, 0x1F, 0)), "565": (16, (0xF800, 0x7E0, 0x1F, 0)),
             "4444": (16, (0xF00, 0xF0, 0xF, 0xF000)), "8888": (32, (0xFF0000, 0xFF00, 0xFF, 0xFF000000)),
             "rgba": (32, (0xFF, 0xFF00, 0xFF0000, 0xFF000000)), "101010": (32, (0x3FF00000, 0xFFC00, 0x3FF, 0))}
    for name, (bits, mask) in masks.items():
        pixel = noise(width, height, 1, 16)
        other = noise(width, height, 1, 16)
        value = lambda x, y: (pixel(x, y)[0] | other(x, y)[0] << 16) & ((1 << bits) - 1)
        rows = [struct.pack(f"<{width}{'H' if bits == 16 else 'I'}", *[value(x, y) for x in range(width)])
                for y in range(height)]

        def part(v, m):
            if not m:
                return 255
            low = m & -m
            return ((v & m) // low * 255 + (m // low) // 2) // (m // low)

        color = lambda x, y: [part(value(x, y), m) for m in mask]
        packed = struct.pack("<4I", *mask)
        shown = rgba(width, height, color)
        yield f"own-{name}-v5.bmp", bmp(width, height, bits, rows, size=124, compression=3, extra=packed), shown, 0
        if mask[3]:
            yield f"own-{name}-v3a.bmp", bmp(width, height, bits, rows, compression=6, masks=packed), shown, 0
        else:
            yield f"own-{name}-v3.bmp", bmp(width, height, bits, rows, compression=3, masks=packed[:12]), shown, 0
    plain = noise(width, height, 4, 8)
    rows = [b"".join(bytes([*plain(x, y)]) for x in range(width)) for y in range(height)]
    yield ("own-32-plain.bmp", bmp(width, height, 32, rows),
           rgba(width, height, lambda x, y: [*plain(x, y)[2::-1], 255]), 0)


class Booleans:
    """An encoder of the arithmetic code of VP8 (RFC 6386 7.3)."""

    def __init__(self):
        self.out, self.range, self.bottom, self.count = bytearray(), 255, 0, 24

    def put(self, bit, probability=128):
        split = 1 + ((self.range - 1) * probability >> 8)
        if bit:
            self.bottom += split
            self.range -= split
        else:
            self.range = split
        while self.range < 128:
            self.range <<= 1
            if self.bottom >> 31:
                at = len(self.out) - 1
                while at >= 0 and self.out[at] == 255:
                    self.out[at] = 0
                    at -= 1
                self.out[at] += 1
            self.bottom = self.bottom << 1 & 0xFFFFFFFF
            self.count -= 1
            if not self.count:
                self.out.append(self.bottom >> 24)
                self.bottom &= 0xFFFFFF
                self.count = 8

    def number(self, value, bits):
        for i in reversed(range(bits)):
            self.put(value >> i & 1)

    def flag(self, chance, probability):
        bit = chance.random() < probability
        self.put(bit)
        return bit


def vp8(chance, width, height, simple):
    """A key frame with a header that encoders do not write, and random modes and coefficients."""
    out = Booleans()
    random = chance.randrange

    def optional(bits, below):
        if out.flag(chance, .6):
            out.number(random(below), bits)
            out.flag(chance, .5)

    out.number(random(2), 2)
    if out.flag(chance, .5):
        has_map = out.flag(chance, .7)
        if out.flag(chance, .8):
            out.flag(chance, .5)
            for bits, below in ((7, 40), (6, 64)):
                for _ in range(4):
                    optional(bits, below)
        for _ in range(3 * has_map):
            if out.flag(chance, .7):
                out.number(random(256), 8)
    out.put(simple)
    out.number(chance.choice([0, 3, 20, 63]), 6)
    out.number(chance.choice([0, 0, 3, 6]), 3)
    if out.flag(chance, .5) and out.flag(chance, .8):
        for _ in range(8):
            optional(6, 64)
    parts = random(4)
    out.number(parts, 2)
    # Larger steps lead to sums that every program cuts off in its own way.
    out.number(random(30), 7)
    for _ in range(5):
        optional(4, 16)
    out.put(0)
    for _ in range(1056):
        out.put(0, 255)
    across, down = (width + 15) // 16, (height + 15) // 16
    for _ in range(300 * across * down):
        out.flag(chance, .5)
    first = bytes(out.out)
    size = 100 + 500 * across * (down // (1 << parts) + 1)
    others = [bytes(random(256) if chance.random() < .4 else 0 for _ in range(size)) for _ in range(1 << parts)]
    tag = random(4) << 1 | 1 << 4 | len(first) << 5
    sizes = b"".join(len(part).to_bytes(3, "little") for part in others[:-1])
    return tag.to_bytes(3, "little") + b"\x9d\x01\x2a" + struct.pack("<HH", width, height) + first + sizes + b"".join(others)


def webp(*parts):
    data = b"WEBP"
    for name, part in parts:
        data += name + struct.pack("<I", len(part)) + part + bytes(len(part) % 2)
    return b"RIFF" + struct.pack("<I", len(data)) + data


def webp_files():
    """Files of libwebp, and frames with random contents."""
    chance = random.Random(7)

    def picture(width, height, kind):
        table = [tuple(chance.randrange(256) for _ in range(4)) for _ in range(chance.choice([1, 2, 3, 4, 12, 60]))]
        if kind == "noise":
            data = chance.randbytes(4 * width * height)
        elif kind == "few":
            data = bytes(c for _ in range(width * height) for c in chance.choice(table))
        elif kind == "smooth":
            data = bytes(c for y in range(height) for x in range(width)
                         for c in (x * 255 // width, y * 255 // height, (x + y) % 256, 255 - x * y % 256))
        else:
            small = Image.frombytes("RGBA", (width // 8 + 2, height // 8 + 2),
                                    chance.randbytes(4 * (width // 8 + 2) * (height // 8 + 2)))
            image = small.resize((width, height), Image.Resampling.BICUBIC)
            image.paste(table[0], (width // 3, height // 4, width // 2, height // 2))
            return image
        return Image.frombytes("RGBA", (width, height), data)

    def saved(image, **options):
        out = io.BytesIO()
        image.save(out, "WEBP", **options)
        return out.getvalue()

    for number in range(160):
        size = chance.choice([(1, 1), (2, 3), (17, 16), (33, 50), (chance.randint(1, 150), chance.randint(1, 100))])
        kind = chance.choice(["noise", "few", "smooth", "photo"])
        image = picture(*size, kind)
        if chance.random() < .4:
            image = image.convert("RGB")
        options = {"quality": chance.choice([0, 5, 30, 60, 80, 95, 100]), "method": chance.randint(0, 6)}
        if chance.random() < .5:
            options |= {"lossless": True, "exact": chance.random() < .5}
        else:
            options["alpha_quality"] = chance.choice([0, 50, 100])
        what = "lossless" if "lossless" in options else "lossy"
        yield f"webp-{number:03}-{what}-{image.mode}-{kind}.webp", saved(image, **options), None, 0
    for lossless in (False, True):
        images = [picture(40, 30, "photo") for _ in range(3)]
        for image in images:
            image.paste((0, 0, 0, 0), (0, 0, 12, 9))
        data = saved(images[0], save_all=True, append_images=images[1:], lossless=lossless)
        yield f"webp-animation-{lossless}.webp", data, None, 0
    for number in range(60):
        width, height = chance.randint(1, 60), chance.randint(1, 60)
        simple = number % 2
        yield f"own-vp8-{number}-{simple}.webp", webp((b"VP8 ", vp8(chance, width, height, simple))), None, 0


def decoded(data):
    """What Pillow shows."""
    with Image.open(io.BytesIO(data)) as image:
        if image.format == "TIFF":
            from PIL import ImageOps
            image = ImageOps.exif_transpose(image)
        if image.mode in ("I;16", "I;16B"):
            values = image.getdata()
            return (*image.size, bytes(c for v in values for c in (v >> 8, v >> 8, v >> 8, 255)))
        if image.mode == "CMYK":
            inks = image.getdata()
            return (*image.size, bytes(c for i in inks for c in [(255 - v) * (255 - i[3]) // 255 for v in i[:3]] + [255]))
        image = next(ImageSequence.Iterator(image)) if image.format == "GIF" else image
        image = image.convert("RGBA")
        return (*image.size, image.tobytes())


def difference(own, shown):
    """The greatest difference, where the image can be seen."""
    if own[:2] != shown[:2]:
        return f"size {own[:2]} instead of {shown[:2]}"
    if own[2] == shown[2]:
        return 0
    most = 0
    for i in range(0, len(shown[2]), 4):
        a, b = own[2][i:i + 4], shown[2][i:i + 4]
        if a != b:
            most = max(most, abs(a[3] - b[3]), *(abs(x - y) for x, y in zip(a[:3], b[:3])) if b[3] else [0])
    return most


def run(files, folder):
    """What Telchar makes of the files."""
    paths = []
    for number, data in enumerate(files):
        path = pathlib.Path(folder) / f"{number}"
        path.write_bytes(data)
        paths.append(str(path))
    for start in range(0, len(paths), 100):
        subprocess.run([TOOL, *paths[start:start + 100]], check=True)
    for path in paths:
        line, _, pixels = pathlib.Path(path + ".out").read_bytes().partition(b"\n")
        yield line.decode() if line.startswith(b"error") else (*map(int, line.split()), pixels)


def seen(image, alpha_first=True):
    """The image on white, where little opacity hides the colours."""
    width, height, data = image
    out = bytearray()
    for i in range(0, len(data), 4):
        a = data[i + 3]
        out += bytes((c * a + 255 * (255 - a)) // 255 for c in data[i:i + 3]) + b"\xff"
    return width, height, bytes(out)


def shown_in_pdf(files, folder):
    """The pages of a PDF file with the pictures, drawn by MuPDF."""
    paths = []
    for number, data in enumerate(files):
        path = pathlib.Path(folder) / f"p{number}"
        path.write_bytes(data)
        paths.append(path.name)
    subprocess.run([TO_PDF, "all.pdf", *paths], check=True, cwd=folder, stdout=subprocess.DEVNULL)
    with fitz.open(pathlib.Path(folder) / "all.pdf") as doc:
        for page in doc:
            pixels = page.get_pixmap(matrix=fitz.Matrix(96 / 72, 96 / 72), alpha=False)
            picture = Image.frombytes("RGB", (pixels.width, pixels.height), pixels.samples).convert("RGBA")
            yield (*picture.size, picture.tobytes())


def fixtures():
    """A few of the files for the tests, and a list with their sizes and the CRC-32 of their pixels."""
    FIXTURES.mkdir(exist_ok=True)
    wanted = {
        "own-000-": "gray1.tif", "own-014-": "gray2-oldlzw.tif", "own-033-": "gray16-deflate.tif",
        "own-037-": "rgb8-lzw.tif", "own-045-": "rgb16-deflate.tif", "own-059-": "palette4-packbits.tif",
        "own-072-": "rgba8.tif", "own-079-": "graya8-lzw.tif", "own-087-": "rgba16-deflate.tif",
        "own-092-": "cmyka8-oldlzw.tif", "pillow-003-": "fax-huffman.tif", "pillow-005-": "fax-group3.tif",
        "pillow-015-": "fax-group3-2d.tif", "pillow-007-": "fax-group4-strips.tif", "pillow-008-": "fax-group4.tif",
        "pillow-044-": "rgb-jpeg.tif", "own-4-40-False": "palette4.bmp", "own-1-os2": "palette1-os2.bmp",
        "own-565-v3": "rgb565.bmp", "own-8888-v3a": "rgba8888.bmp", "own-32-plain": "rgb32.bmp",
        "own-rle4-0": "rle4.bmp", "own-rle8-0": "rle8.bmp", "pillow-048-": "rgb24.bmp",
        "pillow-055-": "two-colors.gif", "pillow-059-": "interlaced-transparent.gif", "pillow-062-": "animation.gif",
        "own-ycc-22-none": "ycc-22.tif", "webp-animation-True": "animation.webp",
        "webp-animation-False": "animation-lossy.webp",
        "webp-139-": "lossless.webp", "webp-107-": "lossless-photo.webp", "webp-050-": "lossless-few.webp",
        "webp-019-": "lossless-two-colors.webp", "webp-084-": "lossy-alpha.webp", "webp-131-": "lossy.webp",
        "webp-146-": "lossy-smooth.webp", "own-vp8-1-": "simple-filter.webp", "own-vp8-2-": "normal-filter.webp",
    }
    expected = []
    for name, data, shown, limit in itertools.chain(own_tiffs(), ycc_files(), bmp_files(), pillow_files(), webp_files()):
        for start, short in wanted.items():
            if name.startswith(start):
                (FIXTURES / short).write_bytes(data)
                if limit == 0:
                    width, height, pixels = shown or decoded(data)
                    expected.append(f"{short} {width} {height} {zlib.crc32(pixels):08x}\n")
    (FIXTURES / "expected.txt").write_text("".join(sorted(expected)), encoding="utf-8", newline="\n")
    print(f"{len(list(FIXTURES.iterdir()))} files, {sum(path.stat().st_size for path in FIXTURES.iterdir())} bytes")


def main():
    arguments = sys.argv[1:]
    if arguments == ["--fixtures"]:
        return fixtures()
    if arguments:
        tests = [(path, pathlib.Path(path).read_bytes(), None, 8) for path in arguments]
    else:
        tests = list(itertools.chain(own_tiffs(), ycc_files(), bmp_files(), pillow_files(), webp_files()))
    failed = agreed = 0
    on_paper = []
    with tempfile.TemporaryDirectory() as folder:
        for (name, data, shown, limit), own in zip(tests, run([data for _, data, _, _ in tests], folder)):
            if isinstance(own, str):
                print("FAIL", ascii(name), ascii(own))
                failed += 1
                continue
            if shown is None:
                shown = decoded(data)
            elif limit == 0:
                # Whether Pillow agrees with what this program has written.
                try:
                    agreed += difference(decoded(data), shown) == 0
                except (OSError, ValueError, SyntaxError, KeyError, TypeError):
                    pass
            if limit == "mixed":
                own, shown, limit = seen(own), seen(shown), 1
            # Inks become other colours in each program, and a page has at least
            # two pixels on each side.
            if shown[2] and min(own[:2]) > 1 and "CMYK" not in name and "-5-8x" not in name:
                on_paper.append((name, data, seen(own)))
            most = difference(own, shown)
            if isinstance(most, str) or most > limit:
                print("FAIL", ascii(name), most)
                failed += 1
        pages = list(shown_in_pdf([data for _, data, _ in on_paper], folder))
        if len(pages) != len(on_paper):
            print("FAIL", len(pages), "pages instead of", len(on_paper))
            failed += 1
        for (name, _, own), page in zip(on_paper, pages):
            most = difference(page, own)
            if isinstance(most, str) or most > (8 if "jpeg" in name else 2):
                print("FAIL in PDF", ascii(name), most)
                failed += 1
    print(f"{len(pages)} pages of a PDF file were compared with MuPDF")
    print(f"{len(tests)} files, {failed} with failures; Pillow reads {agreed} of those of this program in the same way")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
