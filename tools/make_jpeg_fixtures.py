"""Makes JPEG files with the features of ITU-T T.81 that common encoders lack.

    python tools/make_jpeg_fixtures.py

Development only; needs numpy and Pillow (libjpeg-turbo). Writes
tests/fixtures/jpeg/<name>.jpg, and <name>.bin with the pixels.

The pixels are computed here from the coefficients, with exact cosines. The tool
reports the differences to libjpeg, which repeats samples where this interpolates,
except between 2:1 components. Files by Pillow have the pixels of libjpeg.
"""

import io
import pathlib
import struct

import numpy as np
from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "tests/fixtures/jpeg"
WIDTH, HEIGHT = 53, 38

ZIGZAG = sorted(range(64), key=lambda i: (i // 8 + i % 8, (i // 8 if (i // 8 + i % 8) % 2 else i % 8)))
COS = np.array([[np.cos((2 * x + 1) * u * np.pi / 16) / 2 * (np.sqrt(0.5) if u == 0 else 1) for u in range(8)]
                for x in range(8)])


def up(a, b):
    return -(-a // b)


def picture(width, height, seed):
    y, x = np.mgrid[:height, :width]
    a = 128 + 100 * np.sin((x * (seed + 2) + y) / 13) * np.cos(y / (6 + seed)) + 12 * np.sin(x * y / 9 + seed)
    a[height // 4:height // 2, width // 5:width // 2] = 250 - 60 * seed
    return a.clip(0, 255)


class Bits:
    def __init__(self):
        self.out, self.value, self.count = bytearray(), 0, 0

    def put(self, value, length):
        for k in reversed(range(length)):
            self.value, self.count = self.value << 1 | value >> k & 1, self.count + 1
            if self.count == 8:
                self.out.append(self.value)
                if self.value == 0xFF:
                    self.out.append(0)
                self.value = self.count = 0

    def finish(self):
        while self.count:
            self.put(1, 1)
        return bytes(self.out)


def huffman(values, shift):
    """A table whose codes of 16 bits are used as well: its number of codes of each
    length grows slowly. `shift` makes tables differ."""
    values = values[shift:] + values[:shift]
    counts, left, code = [0] * 16, len(values), 0
    for length in range(1, 17):
        code <<= 1
        room = (1 << length) - 1 - code
        # The rest shall fit into the codes that remain.
        least = next(n for n in range(room + 1) if (room - n) << (16 - length) >= left - n) if length < 16 else left
        counts[length - 1] = max(least, 1 if length in (2, 3, 4) else 0)
        code += counts[length - 1]
        left -= counts[length - 1]
    assert left == 0
    codes, code, at = {}, 0, 0
    for length, count in enumerate(counts, 1):
        for value in values[at:at + count]:
            codes[value] = code, length
            code += 1
        at, code = at + count, code << 1
    return bytes(counts) + bytes(values), codes


def segment(marker, data):
    return struct.pack(">BBH", 0xFF, marker, len(data) + 2) + data


class Component:
    def __init__(self, h, v, samples, quantization, tables=(0, 0)):
        self.h, self.v, self.samples, self.quantization, self.tables = h, v, samples, quantization, tables


def encode(components, scans, frame=0xC0, restart=0, lines_later=False, before=b"", wide=False, tables=2):
    """Returns the file and its planes, upsampled but with the colours as they are coded."""
    most_h, most_v = max(c.h for c in components), max(c.v for c in components)
    out = b"\xff\xd8" + before
    for i, c in enumerate(components):
        table = [c.quantization[z] for z in ZIGZAG]
        out += segment(0xDB, bytes([i | wide << 4]) + (struct.pack(">64H", *table) if wide else bytes(table)))
        width, height = up(WIDTH * c.h, most_h), up(HEIGHT * c.v, most_v)
        own = np.array(Image.fromarray(c.samples).resize((width, height), Image.BOX), float)
        c.blocks = up(WIDTH, 8 * most_h) * c.h, up(HEIGHT, 8 * most_v) * c.v
        padded = np.pad(own, ((0, c.blocks[1] * 8 - height), (0, c.blocks[0] * 8 - width)), "edge") - 128
        steps = np.array(c.quantization).reshape(8, 8)
        c.coefficients, decoded = {}, np.zeros_like(padded)
        for y in range(c.blocks[1]):
            for x in range(c.blocks[0]):
                part = np.s_[y * 8:y * 8 + 8, x * 8:x * 8 + 8]
                quantized = np.round(COS.T @ padded[part] @ COS / steps).astype(int)
                c.coefficients[x, y] = [int(quantized.flat[z]) for z in ZIGZAG]
                decoded[part] = COS @ (quantized * steps) @ COS.T
        decoded = np.floor(decoded + 128.5).clip(0, 255)[:height, :width]

        def weights(count, own, most, size):
            at = (np.arange(count) + 0.5) * own / most - 0.5
            first = np.floor(at).astype(int)
            return first.clip(0, size - 1), (first + 1).clip(0, size - 1), at - first

        a, b, w = weights(HEIGHT, c.v, most_v, height)
        rows = decoded[a] * (1 - w)[:, None] + decoded[b] * w[:, None]
        a, b, w = weights(WIDTH, c.h, most_h, width)
        c.plane = np.floor(rows[:, a] * (1 - w) + rows[:, b] * w + 0.5 + 1e-9)
    header = struct.pack(">BHHB", 8, 0 if lines_later else HEIGHT, WIDTH, len(components))
    for i, c in enumerate(components):
        header += bytes([i * 7 + 1, c.h << 4 | c.v, i])
    out += segment(frame, header)
    dc, ac = [], []
    for i in range(tables):
        data, codes = huffman(list(range(12)), i * 3)
        out += segment(0xC4, bytes([i]) + data)
        dc.append(codes)
        data, codes = huffman([0, 0xF0] + [r << 4 | s for s in range(1, 11) for r in range(16)], i * 5)
        out += segment(0xC4, bytes([i | 16]) + data)
        ac.append(codes)
    if restart:
        out += segment(0xDD, struct.pack(">H", restart))

    def put(bits, value):
        size = abs(value).bit_length()
        return lambda code: (bits.put(*code), bits.put(value + (value < 0) * ((1 << size) - 1), size))

    for number, scan in enumerate(scans):
        out += segment(0xDA, bytes([len(scan)]) + b"".join(
            bytes([i * 7 + 1, components[i].tables[0] << 4 | components[i].tables[1]]) for i in scan) + b"\0\x3f\0")
        if len(scan) == 1:
            c = components[scan[0]]
            size = up(up(WIDTH * c.h, most_h), 8), up(up(HEIGHT * c.v, most_v), 8)
            units = [[(scan[0], x, y)] for y in range(size[1]) for x in range(size[0])]
        else:
            units = [[(i, x * components[i].h + a, y * components[i].v + b) for i in scan
                      for b in range(components[i].v) for a in range(components[i].h)]
                     for y in range(up(HEIGHT, 8 * most_v)) for x in range(up(WIDTH, 8 * most_h))]
        bits, last = Bits(), [0] * 4
        for n, unit in enumerate(units):
            if restart and n and n % restart == 0:
                out += bits.finish() + bytes([0xFF, 0xD0 + (n // restart - 1) % 8])
                bits, last = Bits(), [0] * 4
            for i, x, y in unit:
                c = components[i]
                values = c.coefficients[x, y]
                difference, last[i] = values[0] - last[i], values[0]
                put(bits, difference)(dc[c.tables[0]][abs(difference).bit_length()])
                zeros = 0
                for k in range(1, 64):
                    if values[k] == 0:
                        zeros += 1
                        continue
                    while zeros > 15:
                        bits.put(*ac[c.tables[1]][0xF0])
                        zeros -= 16
                    put(bits, values[k])(ac[c.tables[1]][zeros << 4 | abs(values[k]).bit_length()])
                    zeros = 0
                if zeros:
                    bits.put(*ac[c.tables[1]][0])
        out += bits.finish()
        if lines_later and number == 0:
            out += segment(0xDC, struct.pack(">H", HEIGHT))
    return out + b"\xff\xd9", np.stack([c.plane for c in components], -1)


def rgb(planes):
    y, b, r = planes[..., 0], planes[..., 1] - 128, planes[..., 2] - 128
    return np.floor(np.stack([y + 1.402 * r, y - 0.344136 * b - 0.714136 * r, y + 1.772 * b], -1) + 0.5).clip(0, 255)


def make():
    plain = [[int(2 + (u + v) * k) for v in range(8) for u in range(8)] for k in (1, 2, 3, 1)]
    part = lambda i, h, v, tables=(0, 0): Component(h, v, picture(WIDTH, HEIGHT, i), plain[i], tables)
    adobe = lambda code: segment(0xEE, b"Adobe\0\x64\0\0\0\0" + bytes([code]))

    data, planes = encode([part(0, 1, 1), part(1, 1, 1), part(2, 1, 1)], [[0, 1, 2]])
    yield "plain", data, rgb(planes)
    # Not one factor divides the greatest one for all components.
    data, planes = encode([part(0, 3, 2, (0, 1)), part(1, 2, 1), part(2, 1, 1, (1, 0))], [[0, 1, 2]], restart=3)
    yield "fractions", data, rgb(planes)
    data, planes = encode([part(0, 4, 1), part(1, 1, 1), part(2, 1, 1)], [[0], [1, 2]])
    yield "411", data, rgb(planes)
    # A scan for each component, and the height at the end of the first one.
    data, planes = encode([part(0, 2, 2), part(1, 1, 2), part(2, 2, 1)], [[0], [1], [2]], restart=5, lines_later=True)
    yield "scans", data, rgb(planes)
    # Four tables of each kind, with 16 bits for quantization.
    c = [part(i, 2 - i % 2, 1 + i % 2, (i, 3 - i)) for i in range(4)]
    for i in range(4):
        c[i].quantization = [v + 300 * (k == 63) for k, v in enumerate(c[i].quantization)]
    data, planes = encode(c, [[2], [0, 1, 3]], frame=0xC1, wide=True, tables=4, before=adobe(0))
    yield "extended", data, planes
    data, planes = encode([part(0, 2, 1), part(1, 1, 1), part(2, 1, 1), part(3, 2, 1)], [[0, 1, 2, 3]], before=adobe(2))
    yield "ycck", data, np.dstack([255 - rgb(planes), planes[..., 3]])
    data, planes = encode([part(0, 1, 1), part(1, 1, 1), part(2, 1, 1)], [[0, 1, 2]], before=adobe(0))
    yield "rgb", data, planes
    data, planes = encode([part(0, 2, 3), part(1, 1, 1)], [[0, 1]])
    yield "two", data, planes

    pixels = np.stack([picture(WIDTH, HEIGHT, i) for i in range(3)], -1).astype(np.uint8)
    for name, options in [
        ("progressive", dict(progressive=True, subsampling=2, quality=92, restart_marker_blocks=7)),
        ("progressive-422", dict(progressive=True, subsampling=1, quality=98)),
    ]:
        out = io.BytesIO()
        Image.fromarray(pixels).save(out, "JPEG", **options)
        yield name, out.getvalue(), None


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for name, data, pixels in make():
        try:
            with Image.open(io.BytesIO(data)) as image:
                other = np.array(image).astype(float)
                other = 255 - other if image.mode == "CMYK" else other
        except Exception as error:
            other, note = None, f"libjpeg (Pillow): {error}"
        if pixels is None:
            pixels, note = other, "pixels of libjpeg"
        elif other is not None:
            difference = abs(other - pixels)
            note = f"libjpeg differs by {difference.max():.0f}, {difference.mean():.2f} on average"
        print(f"{name}: {len(data)} bytes, {note}")
        (OUT / f"{name}.jpg").write_bytes(data)
        (OUT / f"{name}.bin").write_bytes(pixels.astype(np.uint8).tobytes())


if __name__ == "__main__":
    main()
