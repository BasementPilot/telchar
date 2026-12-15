"""Makes JPEG 2000 files with the features of ITU-T T.800 that common encoders lack.

    python tools/make_jpx_fixtures.py

Development only; needs numpy and Pillow (OpenJPEG). Writes
tests/fixtures/jpx/<name>.jp2, and <name>.bin with the samples of all channels,
one after the other, as 16-bit little-endian numbers.

The samples of lossless files are what was coded; those of the others are what
OpenJPEG decodes. The tool reports differences to OpenJPEG. Some files come from
OpenJPEG itself. This encoder follows the standard literally and is slow.

Known differences: Pillow moves components with fewer samples by a part of a pixel
("lrcp" to "cprl", "sycc"), converts sYCC, reduces samples to 8 bits ("depths")
and keeps indices ("palette"). OpenJPEG does not look at the order of the tile-parts
for PPM ("rpcl", A.7.4) and adds the progression changes of a tile to
those of the main header instead of replacing them ("changes-in-tiles", A.6.6).
"""

import io
import pathlib
import struct

import numpy as np
from PIL import Image

from make_jbig2_fixtures import STATES

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "tests/fixtures/jpx"

BYPASS, RESET, TERMINATE, CAUSAL, PREDICTABLE, SEGMENTATION = 1, 2, 4, 8, 16, 32
LRCP, RLCP, RPCL, PCRL, CPRL = range(5)


def up(a, b):
    return -(-a // b)


class Mq:
    """The arithmetic encoder (Annex C.2)."""

    def __init__(self, contexts):
        self.a, self.c, self.ct, self.out, self.contexts = 0x8000, 0, 12, bytearray([0]), contexts

    def bit(self, name, d):
        index, mps = self.contexts[name]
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
        if self.out[-1] != 0xFF and self.c >= 0x8000000:
            self.out[-1] += 1
            self.c &= 0x7FFFFFF
        if self.out[-1] == 0xFF:
            self.out.append(self.c >> 20 & 0xFF)
            self.c &= 0xFFFFF
            self.ct = 7
        else:
            self.out.append(self.c >> 19 & 0xFF)
            self.c &= 0x7FFFF
            self.ct = 8

    def finish(self, predictable):
        if predictable:  # D.4.2
            k = 11 - self.ct + 1
            while k > 0:
                self.c <<= self.ct
                self.ct = 0
                self.byte()
                k -= self.ct
        else:  # C.2.9
            top = self.c + self.a
            self.c |= 0xFFFF
            if self.c >= top:
                self.c -= 0x8000
            for _ in range(2):
                self.c <<= self.ct
                self.byte()
        data = bytes(self.out[1:])
        return data[:-1] if data[-1:] == b"\xff" else data


class Bits:
    """Bits with stuffing after 0xFF, for packet headers and raw passes."""

    def __init__(self):
        self.out, self.value, self.left = bytearray(), 0, 8

    def put(self, bit):
        self.left -= 1
        self.value |= int(bit) << self.left
        if self.left == 0:
            self.out.append(self.value)
            self.left = 7 if self.value == 0xFF else 8
            self.value = 0

    def number(self, value, length):
        for k in reversed(range(length)):
            self.put(value >> k & 1)

    def finish(self, fill=lambda i: 0):
        count, i = len(self.out), 0
        while self.left < (7 if self.out[-1:] == b"\xff" else 8) and len(self.out) == count:
            self.put(fill(i))
            i += 1
        return bytes(self.out)


def start_contexts():
    contexts = {i: (0, 0) for i in range(19)}
    contexts.update({0: (4, 0), 17: (3, 0), 18: (46, 0)})
    return contexts


def code_block(values, planes, kind, style):
    """Codes magnitudes and signs. Returns the zero bit-planes and the codeword
    segments: the number of passes and the bytes of each."""
    h, w = values.shape
    size = abs(values)
    top = int(size.max()).bit_length()
    if top == 0:
        return planes, []
    assert top <= planes, (top, planes)
    significant, visited, refined = (np.zeros((h + 2, w + 2), bool) for _ in range(3))
    negative = np.zeros((h + 2, w + 2), bool)
    negative[1:-1, 1:-1] = values < 0

    def neighbours(y, x):
        s = significant[y:y + 3, x:x + 3].astype(int)
        if style & CAUSAL and y % 4 == 3:
            s[2] = 0
        sign = np.where(negative[y:y + 3, x:x + 3], -1, 1) * s
        return s, sign

    def zero_context(y, x):
        s, _ = neighbours(y, x)
        across, down = s[1, 0] + s[1, 2], s[0, 1] + s[2, 1]
        d = s[0, 0] + s[0, 2] + s[2, 0] + s[2, 2]
        if kind == "HH":
            both = across + down
            if d >= 3:
                return 8
            if d == 2:
                return 7 if both else 6
            if d == 1:
                return 3 + min(both, 2)
            return min(both, 2)
        if kind == "HL":
            across, down = down, across
        if across == 2:
            return 8
        if across == 1:
            return 7 if down else 6 if d else 5
        return 4 if down == 2 else 3 if down else min(d, 2)

    contexts = start_contexts()
    segments, coder, passes = [], None, 0

    def put_sign(y, x):
        if isinstance(coder, Bits):
            coder.put(values[y, x] < 0)
        else:
            _, s = neighbours(y, x)
            across, down = np.clip(s[1, 0] + s[1, 2], -1, 1), np.clip(s[0, 1] + s[2, 1], -1, 1)
            context, flip = {
                (1, 1): (13, 0), (1, 0): (12, 0), (1, -1): (11, 0), (0, 1): (10, 0), (0, 0): (9, 0),
                (0, -1): (10, 1), (-1, 1): (11, 1), (-1, 0): (12, 1), (-1, -1): (13, 1),
            }[int(across), int(down)]
            coder.bit(context, int(values[y, x] < 0) ^ flip)
        significant[y + 1, x + 1] = True

    def put(context, bit):
        if isinstance(coder, Bits):
            coder.put(bit)
        else:
            coder.bit(context, int(bit))

    scan = [(y, x) for t in range(0, h, 4) for x in range(w) for y in range(t, min(t + 4, h))]
    for number in range(3 * top - 2):
        plane = top - 1 - (number + 2) // 3
        what = (number + 2) % 3
        raw = style & BYPASS and number >= 10 and what != 2
        if coder is None:
            coder = Bits() if raw else Mq(contexts)
            passes = 0
        bit = (size >> plane & 1).astype(bool)
        if what == 0:
            for y, x in scan:
                if not significant[y + 1, x + 1] and (context := zero_context(y, x)):
                    put(context, bit[y, x])
                    if bit[y, x]:
                        put_sign(y, x)
                    visited[y + 1, x + 1] = True
        elif what == 1:
            for y, x in scan:
                if significant[y + 1, x + 1] and not visited[y + 1, x + 1]:
                    s, _ = neighbours(y, x)
                    s[1, 1] = 0
                    put(16 if refined[y + 1, x + 1] else 15 if s.any() else 14, bit[y, x])
                    refined[y + 1, x + 1] = True
        else:
            for t in range(0, h, 4):
                for x in range(w):
                    rows = range(t, min(t + 4, h))
                    if len(rows) == 4 and not any(
                        significant[y + 1, x + 1] or visited[y + 1, x + 1] or zero_context(y, x) for y in rows
                    ):
                        ones = [y for y in rows if bit[y, x]]
                        put(17, bool(ones))
                        if not ones:
                            continue
                        put(18, ones[0] - t >> 1)
                        put(18, ones[0] - t & 1)
                        put_sign(ones[0], x)
                        rows = range(ones[0] + 1, t + 4)
                    for y in rows:
                        if not significant[y + 1, x + 1] and not visited[y + 1, x + 1]:
                            put(zero_context(y, x), bit[y, x])
                            if bit[y, x]:
                                put_sign(y, x)
            visited[:] = False
            if style & SEGMENTATION:
                for b in (1, 0, 1, 0):
                    put(18, b)
        passes += 1
        if style & TERMINATE or number == 3 * top - 3 or style & BYPASS and (
            number >= 9 and what == 2 or number >= 10 and what == 1
        ):
            if isinstance(coder, Bits):
                # With predictable termination, 0 and 1 alternate (D.6).
                data = coder.finish((lambda i: i % 2) if style & PREDICTABLE else (lambda i: 0))
                data = data[:-1] if data[-1:] == b"\xff" else data
            else:
                data = coder.finish(style & PREDICTABLE)
            segments.append((passes, data))
            coder = None
        if style & RESET:
            contexts = start_contexts()
            if coder is not None:
                coder.contexts = contexts
    return planes - top, segments


def lift(a, start, f):
    n = len(a)
    for i in range(start, n, 2):
        a[i] = f(a[i], a[1 if i == 0 else i - 1] + a[n - 2 if i == n - 1 else i + 1])


def forward(a, origin, reversible):
    """One level of the transformation down the columns (F.4.8)."""
    a = a.copy()
    odd, even = 1 - origin % 2, origin % 2
    if len(a) == 1:
        if origin % 2:
            a *= 2
    elif reversible:
        lift(a, odd, lambda v, s: v - (s >> 1))
        lift(a, even, lambda v, s: v + (s + 2 >> 2))
    else:
        for start, factor in ((odd, -1.586134342059924), (even, -0.052980118572961),
                              (odd, 0.882911075530934), (even, 0.443506852043971)):
            lift(a, start, lambda v, s: v + factor * s)
        a[odd::2] *= 1.230174104914001
        a[even::2] /= 1.230174104914001
    return a[even::2], a[odd::2]


class Tree:
    """Writes a tag tree (B.10.2)."""

    def __init__(self, values):
        self.levels = [np.array(values)]
        while self.levels[-1].size > 1:
            v = self.levels[-1]
            h, w = v.shape
            self.levels.append(np.array([[v[y:y + 2, x:x + 2].min() for x in range(0, w, 2)] for y in range(0, h, 2)]))
        self.state = [[[0, False] for _ in range(v.size)] for v in self.levels]

    def put(self, bits, y, x, threshold):
        least = 0
        for level in reversed(range(len(self.levels))):
            v = self.levels[level]
            at = (y >> level) * v.shape[1] + (x >> level)
            state = self.state[level][at]
            state[0] = max(state[0], least)
            while not state[1] and state[0] < threshold:
                if v.flat[at] == state[0]:
                    state[1] = True
                    bits.put(1)
                else:
                    state[0] += 1
                    bits.put(0)
            least = state[0]


class Coding:
    """The parameters of a component. `steps` are exponent and mantissa of each
    sub-band; None chooses exponents without quantization."""

    def __init__(self, levels=3, block=(4, 4), style=0, reversible=True, precincts=None, guard=2, steps=None,
                 derived=False, shift=0):
        self.levels, self.block, self.style, self.reversible = levels, block, style, reversible
        self.precincts, self.guard, self.steps, self.derived, self.shift = precincts, guard, steps, derived, shift

    def precinct(self, r):
        return (15, 15) if self.precincts is None else self.precincts[min(r, len(self.precincts) - 1)]

    def spcod(self):
        data = bytes([self.levels, self.block[0] - 2, self.block[1] - 2, self.style, int(self.reversible)])
        if self.precincts is not None:
            data += bytes(x | y << 4 for x, y in map(self.precinct, range(self.levels + 1)))
        return data

    def step(self, index, bits, kind, transformed):
        """Exponent and mantissa."""
        if self.steps is None:
            return bits + {"LL": 0, "HL": 1, "LH": 1, "HH": 2}[kind] + transformed, 0
        if self.derived:
            return self.steps[0][0] - max(index - 1, 0) // 3, self.steps[0][1]
        return self.steps[index]

    def quantization(self, bits, transformed):
        kinds = ["LL"] + ["HL", "LH", "HH"] * self.levels
        steps = [self.step(i, bits, kind, transformed) for i, kind in enumerate(kinds)]
        if self.reversible:
            return bytes([self.guard << 5]) + bytes(e << 3 for e, _ in steps)
        if self.derived:
            steps = steps[:1]
        return bytes([self.guard << 5 | (1 if self.derived else 2)]) + b"".join(
            struct.pack(">H", e << 11 | m) for e, m in steps)


class Component:
    def __init__(self, samples, bits=8, signed=False, dx=1, dy=1, coding=None, region=None):
        self.samples, self.bits, self.signed, self.dx, self.dy = samples, bits, signed, dx, dy
        self.coding, self.region = coding, region


def marker(code, data):
    return struct.pack(">HH", code, len(data) + 2) + data


class Encoder:
    """Codes components. `volumes` are (resolutions, components, layers, order)
    for progression order changes; `parts` says after how many packets new
    tile-parts begin; `headers` is None, "PPM" or "PPT"."""

    def __init__(self, components, size, coding, origin=(0, 0), tile=None, tile_origin=(0, 0), order=LRCP, layers=1,
                 transform=False, sop=False, eph=False, volumes=None, tile_volumes=None, parts=(), headers=None,
                 in_tiles=False, alternate=True):
        self.__dict__.update(locals())
        self.tile = tile or size
        self.random = np.random.default_rng(1)

    def coding_of(self, component):
        return component.coding or self.coding

    def tiles(self):
        (x1, y1), (tx, ty), (ox, oy) = self.size, self.tile, self.tile_origin
        for q in range(up(y1 - oy, ty)):
            for p in range(up(x1 - ox, tx)):
                yield (max(ox + p * tx, self.origin[0]), max(oy + q * ty, self.origin[1]),
                       min(ox + (p + 1) * tx, x1), min(oy + (q + 1) * ty, y1))

    def planes(self, tile):
        """The samples in a tile, after the level shift and the component transformation."""
        planes = []
        for c in self.components:
            x0, y0 = up(self.origin[0], c.dx), up(self.origin[1], c.dy)
            part = np.s_[up(tile[1], c.dy) - y0:up(tile[3], c.dy) - y0, up(tile[0], c.dx) - x0:up(tile[2], c.dx) - x0]
            samples = c.samples[part].astype(np.int64) - (0 if c.signed else 1 << c.bits - 1)
            if not self.coding_of(c).reversible:
                samples = samples.astype(float)
            planes.append(samples)
        if self.transform:
            r, g, b = planes[:3]
            if self.coding_of(self.components[0]).reversible:
                planes[:3] = [r + 2 * g + b >> 2, b - g, r - g]
            else:
                planes[:3] = [0.299 * r + 0.587 * g + 0.114 * b, -0.16875 * r - 0.33126 * g + 0.5 * b,
                              0.5 * r - 0.41869 * g - 0.08131 * b]
        return planes

    def resolutions(self, tile, index, plane):
        """Precincts of each resolution level: their grids of code-blocks."""
        c = self.components[index]
        coding = self.coding_of(c)
        transformed = int(self.transform and index in (1, 2) and coding.reversible)
        x0, y0 = up(tile[0], c.dx), up(tile[1], c.dy)
        bands, at = [], (x0, y0)
        low = plane
        region = None
        if c.region is not None:
            # The region is a part of the code-blocks of all levels here.
            region = c.region
        for level in range(1, coding.levels + 1):
            parts = {}
            if low.size:
                below, above = forward(low, at[1], coding.reversible)
                for name, part in (("L", below), ("H", above)):
                    if part.size:
                        left, right = forward(part.T, at[0], coding.reversible)
                        parts["L" + name], parts["H" + name] = left.T, right.T
            bands.append((level, at, low.shape, {k: parts.get(k, np.zeros((0, 0))) for k in ("HL", "LH", "HH")}))
            low = parts.get("LL", np.zeros((0, 0)))
            at = up(at[0], 2), up(at[1], 2)
        result = []
        for r in range(coding.levels + 1):
            if r == 0:
                origin, shape, own = at, low.shape, {"LL": low}
                number = coding.levels
            else:
                number, origin, shape, own = bands[coding.levels - r]
            w, h = up(tile[2], c.dx * 2 ** (coding.levels - r)), up(tile[3], c.dy * 2 ** (coding.levels - r))
            px, py = coding.precinct(r)
            precincts = []
            if w > origin[0] and h > origin[1]:
                first = origin[0] >> px, origin[1] >> py
                count = up(w, 1 << px) - first[0], up(h, 1 << py) - first[1]
                for v in range(count[1]):
                    for u in range(count[0]):
                        precincts.append([])
                        for i, (kind, values) in enumerate(own.items()):
                            half = int(r > 0)
                            high = int(kind[0] == "H"), int(kind[1] == "H")
                            scale = 1 << number
                            bx = up(x0 - scale // 2 * high[0], scale)
                            by = up(y0 - scale // 2 * high[1], scale)
                            exponent, mantissa = coding.step(0 if r == 0 else 3 * r - 2 + i, c.bits, kind, transformed)
                            planes = coding.guard + exponent - 1
                            if coding.reversible:
                                numbers = values.astype(np.int64)
                            else:
                                step = 2.0 ** (c.bits + sum(high) - exponent) * (1 + mantissa / 2048)
                                numbers = (np.sign(values) * np.floor(abs(values) / step)).astype(np.int64)
                            if coding.shift:
                                assert coding.shift >= planes
                                yy, xx = np.mgrid[:numbers.shape[0], :numbers.shape[1]]
                                inside = region(xx * scale, yy * scale)
                                numbers = np.where(inside, numbers << coding.shift, numbers)
                                planes += coding.shift
                            area = [(first[0] + u) << px - half, (first[1] + v) << py - half,
                                    (first[0] + u + 1) << px - half, (first[1] + v + 1) << py - half]
                            area = [max(area[0], bx), max(area[1], by), min(area[2], bx + numbers.shape[1]),
                                    min(area[3], by + numbers.shape[0])]
                            cw, ch = min(coding.block[0], px - half), min(coding.block[1], py - half)
                            grid = []
                            if area[0] < area[2] and area[1] < area[3]:
                                for m in range(area[1] >> ch, up(area[3], 1 << ch)):
                                    row = []
                                    for n in range(area[0] >> cw, up(area[2], 1 << cw)):
                                        part = numbers[max(m << ch, area[1]) - by:min(m + 1 << ch, area[3]) - by,
                                                       max(n << cw, area[0]) - bx:min(n + 1 << cw, area[2]) - bx]
                                        row.append(Block(*code_block(part, planes, kind, coding.style), self))
                                    grid.append(row)
                            precincts[-1].append(Grid(grid))
            result.append({"precincts": precincts, "origin": origin, "size": (w, h)})
        return result

    def order_of(self, tile, resolutions, volume, done):
        """The packets of a volume in the words of B.12.1."""
        (r0, r1), (c0, c1), layers, order = volume
        most = max(self.coding_of(c).levels for c in self.components) + 1
        cs, rs, ls = range(c0, min(c1, len(self.components))), range(r0, min(r1, most)), range(min(layers, self.layers))

        def existing(i, r):
            return resolutions[i][r]["precincts"] if r < len(resolutions[i]) else []

        def starts(i, r, x, y):
            """The precinct that begins at a position of the grid."""
            if not existing(i, r):
                return
            c, coding = self.components[i], self.coding_of(self.components[i])
            n, (px, py) = coding.levels - r, coding.precinct(r)
            (rx, ry), (w, _) = resolutions[i][r]["origin"], resolutions[i][r]["size"]
            if not (y % (c.dy << py + n) == 0 or y == tile[1] and (ry << n) % (1 << py + n)):
                return
            if not (x % (c.dx << px + n) == 0 or x == tile[0] and (rx << n) % (1 << px + n)):
                return
            across = up(w, 1 << px) - (rx >> px)
            k = (up(x, c.dx << n) >> px) - (rx >> px) + across * ((up(y, c.dy << n) >> py) - (ry >> py))
            if k < len(existing(i, r)):
                yield k

        ys, xs = range(tile[1], tile[3]), range(tile[0], tile[2])
        if order == LRCP:
            packets = ((i, r, k, l) for l in ls for r in rs for i in cs for k in range(len(existing(i, r))))
        elif order == RLCP:
            packets = ((i, r, k, l) for r in rs for l in ls for i in cs for k in range(len(existing(i, r))))
        elif order == RPCL:
            packets = ((i, r, k, l) for r in rs for y in ys for x in xs for i in cs for k in starts(i, r, x, y)
                       for l in ls)
        elif order == PCRL:
            packets = ((i, r, k, l) for y in ys for x in xs for i in cs for r in rs for k in starts(i, r, x, y)
                       for l in ls)
        else:
            packets = ((i, r, k, l) for i in cs for y in ys for x in xs for r in rs for k in starts(i, r, x, y)
                       for l in ls)
        for packet in packets:
            if packet not in done:
                done.add(packet)
                yield packet

    def encode(self):
        wide = len(self.components) >= 257
        assert not wide
        size = struct.pack(">HIIIIIIIIH", 0, *self.size, *self.origin, *self.tile, *self.tile_origin,
                           len(self.components))
        for c in self.components:
            size += bytes([c.bits - 1 | c.signed << 7, c.dx, c.dy])
        main = b"\xff\x4f" + marker(0xFF51, size)
        flags = 2 * self.sop | 4 * self.eph
        style = struct.pack(">BHB", self.order, self.layers, self.transform)
        cod = marker(0xFF52, bytes([flags | (self.coding.precincts is not None)]) + style + self.coding.spcod())
        first = self.components[0]
        settings = cod + marker(0xFF5C, self.coding.quantization(first.bits, 0))
        for i, c in enumerate(self.components):
            coding = self.coding_of(c)
            if c.coding:
                settings += marker(0xFF53, bytes([i, coding.precincts is not None]) + coding.spcod())
            transformed = int(self.transform and i in (1, 2) and coding.reversible)
            if c.coding or coding.steps is None and c.bits + transformed != first.bits:
                settings += marker(0xFF5D, bytes([i]) + coding.quantization(c.bits, transformed))
            if coding.shift:
                settings += marker(0xFF5E, bytes([i, 0, coding.shift]))
        if self.in_tiles:
            # The main header says something else, which the tiles change.
            other = Coding(levels=1, block=(5, 5))
            main += marker(0xFF52, bytes([0, 0, 0, 1, 0]) + other.spcod()) + marker(0xFF5C, other.quantization(8, 0))
            main += marker(0xFF53, bytes([0, 0]) + other.spcod())
        else:
            main += settings

        def changes(volumes):
            return marker(0xFF5F, b"".join(
                struct.pack(">BBHBBB", r[0], c[0], l, r[1], c[1], o) for r, c, l, o in volumes))

        if self.volumes:
            main += changes(self.volumes)
        main += marker(0xFF64, b"\0\1Telchar test")
        tiles = []
        for t, tile in enumerate(self.tiles()):
            resolutions = [self.resolutions(tile, i, p) for i, p in enumerate(self.planes(tile))]
            all_ = ((0, 33), (0, 256), self.layers, self.order)
            volumes = self.tile_volumes or self.volumes or [all_]
            done, packets = set(), []
            for volume in volumes:
                for i, r, k, l in self.order_of(tile, resolutions, volume, done):
                    head, body = packet(resolutions[i][r]["precincts"][k], l)
                    head += b"\xff\x92" * self.eph
                    start = b"\xff\x91" + struct.pack(">HH", 4, len(packets) % 65536) if self.sop else b""
                    packets.append((start, head, body))
            missing = [(i, r, k, l) for i, c in enumerate(resolutions) for r, x in enumerate(c)
                       for k in range(len(x["precincts"])) for l in range(self.layers)]
            assert done == set(missing), "the volumes shall contain all packets"
            cuts = [0] + [p for p in self.parts if p < len(packets)] + [len(packets)]
            tiles.append([packets[a:b] for a, b in zip(cuts, cuts[1:])])
        # The tile-parts of all tiles alternate.
        data, all_headers = b"", b""
        places = [(part, t) for t, parts in enumerate(tiles) for part in range(len(parts))]
        if self.alternate:
            places.sort()
        for part, t in places:
            parts = tiles[t]
            header = b""
            if part == 0:
                header += settings * self.in_tiles + (changes(self.tile_volumes) if self.tile_volumes else b"")
            heads = b"".join(h for _, h, _ in parts[part])
            if self.headers == "PPT":
                middle = len(parts[part][0][1])
                # OpenJPEG needs other numbers in each tile-part.
                header += marker(0xFF61, bytes([2 * part]) + heads[:middle])
                header += marker(0xFF61, bytes([2 * part + 1]) + heads[middle:])
            elif self.headers == "PPM":
                all_headers += struct.pack(">I", len(heads)) + heads
            header += b"\xff\x93"
            body = b"".join(s + (b"" if self.headers else h) + b for s, h, b in parts[part])
            data += struct.pack(">HHHIBB", 0xFF90, 10, t, 12 + len(header) + len(body), part, len(parts))
            data += header + body
        if self.headers == "PPM":
            middle = len(all_headers) // 2  # somewhere, also within a length
            main += marker(0xFF60, b"\0" + all_headers[:middle]) + marker(0xFF60, b"\1" + all_headers[middle:])
        return main + data + b"\xff\xd9"


class Block:
    """A code-block with its passes divided into layers."""

    def __init__(self, zero_planes, segments, encoder):
        self.zero_planes = zero_planes
        # A segment can go on in the next layers.
        pieces = [(n, data) for n, data in segments]
        self.layers = [[] for _ in range(encoder.layers)]
        total = sum(n for n, _ in pieces)
        cuts = sorted(map(int, encoder.random.integers(0, total + 1, encoder.layers - 1))) + [total] if total else []
        passed, number = 0, 0
        for n, data in pieces:
            while n:
                while cuts[number] <= passed:
                    number += 1
                count = min(n, cuts[number] - passed)
                # The bytes for these passes; the decoder only needs all of them.
                length = len(data) if count == n else len(data) * count // n
                while count < n and length and data[length - 1] == 0xFF:
                    length -= 1
                self.layers[number].append((count, data[:length]))
                data, n, passed = data[length:], n - count, passed + count
        self.first = next((l for l, p in enumerate(self.layers) if p), encoder.layers)
        self.length_bits = 3


class Grid:
    def __init__(self, rows):
        self.rows = rows
        if rows:
            self.included = Tree([[b.first for b in row] for row in rows])
            self.zeros = Tree([[b.zero_planes for b in row] for row in rows])


def packet(grids, layer):
    """Header and body of a packet (B.10)."""
    bits, body = Bits(), b""
    if not any(b.layers[layer] for g in grids for row in g.rows for b in row):
        bits.put(0)
        return bits.finish(), body
    bits.put(1)
    for grid in grids:
        for y, row in enumerate(grid.rows):
            for x, block in enumerate(row):
                pieces = block.layers[layer]
                if block.first < layer:
                    bits.put(bool(pieces))
                else:
                    grid.included.put(bits, y, x, layer + 1)
                if not pieces:
                    continue
                if block.first == layer:
                    grid.zeros.put(bits, y, x, block.zero_planes + 1)
                n = sum(count for count, _ in pieces)
                if n <= 2:
                    bits.number([0, 2][n - 1], n)
                elif n <= 5:
                    bits.number(0b1100 + n - 3, 4)
                elif n <= 36:
                    bits.number(0b1111 << 5 | n - 6, 9)
                else:
                    bits.number(0b111111111 << 7 | n - 37, 16)
                need = max(len(d).bit_length() - count.bit_length() + 1 for count, d in pieces)
                for _ in range(max(0, need - block.length_bits)):
                    bits.put(1)
                bits.put(0)
                block.length_bits = max(block.length_bits, need)
                for count, data in pieces:
                    bits.number(len(data), block.length_bits + count.bit_length() - 1)
                    body += data
    head = bits.finish()
    return head + (b"\0" if head[-1:] == b"\xff" else b""), body


def box(kind, data):
    return struct.pack(">I4s", len(data) + 8, kind) + data


def file(stream, components, space, extra=b"", brand=b"jp2 "):
    depths = bytes(c.bits - 1 | c.signed << 7 for c in components)
    w, h, x, y = struct.unpack(">IIII", stream[8:24])
    equal = len(set(depths)) == 1
    header = box(b"ihdr", struct.pack(">IIHBBBB", h - y, w - x, len(components), depths[0] if equal else 255, 7, 0, 0))
    if not equal:
        header += box(b"bpcc", depths)
    for color in space if isinstance(space, list) else [space]:
        header += box(b"colr", color if isinstance(color, bytes) else struct.pack(">BBBI", 1, 0, 0, color))
    return (box(b"jP  ", b"\r\n\x87\n") + box(b"ftyp", brand + b"\0\0\0\0" + brand + b"jp2 ")
            + box(b"jp2h", header + extra) + box(b"jp2c", stream))


def picture(w, h, seed, bits=8, signed=False):
    """Waves, edges and noise."""
    y, x = np.mgrid[:h, :w]
    top = (1 << bits) - 1
    a = 0.5 + 0.4 * np.sin((x * (seed + 2) + y * 3) / 11) * np.cos(y / (5 + seed))
    a[h // 4:h // 2, w // 5:w // 2] = 1
    a[h // 2:h * 3 // 4, w // 2:w * 4 // 5] = 0
    a += np.random.default_rng(seed).normal(0, 0.02, a.shape)
    return (a.clip(0, 1) * top).round().astype(np.int64) - (1 << bits - 1 if signed else 0)


def make():
    """Name, data, and the samples of the channels or None if they are lossy."""
    w, h = 61, 47
    gray = picture(w, h, 1)
    rgb = [picture(w, h, i) for i in range(3)]
    small = Coding(levels=2, block=(3, 4))

    def one(name, samples=gray, coding=small, **options):
        c = [Component(samples, coding=None)]
        return name, file(Encoder(c, (w, h), coding, **options).encode(), c, 17), [samples]

    # Each style of the code-blocks alone, and all of them.
    styles = {"bypass": BYPASS, "terminate": TERMINATE, "causal": CAUSAL | RESET, "segmentation": SEGMENTATION,
              "bypass-terminate": BYPASS | TERMINATE | PREDICTABLE, "all-styles": 63}
    for name, style in styles.items():
        yield one(name, coding=Coding(levels=1, block=(4, 4), style=style), layers=3)

    # A region of interest in the middle.
    c = [Component(gray, region=lambda x, y: (x > 15) & (x < 45) & (y > 8) & (y < 30))]
    coding = Coding(levels=2, block=(4, 4), shift=12)
    yield "region", file(Encoder(c, (w, h), coding).encode(), c, 17), [gray]

    # Packet headers elsewhere, markers, tile-parts, all progressions.
    precincts = [(2, 3), (4, 3), (5, 5)]
    tiles = dict(size=(w + 5, h + 3), origin=(5, 3), tile=(40, 30), tile_origin=(2, 1))
    for i, order in enumerate((LRCP, RLCP, RPCL, PCRL, CPRL)):
        name = ["lrcp", "rlcp", "rpcl", "pcrl", "cprl"][i]
        c = [Component(s) for s in rgb]
        # One component has fewer samples, and one has fewer levels.
        c[1] = Component(rgb[1][1::2, 1::2], dx=2, dy=2)
        c[2].coding = Coding(levels=1, block=(5, 3), precincts=[(3, 3), (5, 4)])
        stream = Encoder(c, coding=Coding(levels=2, block=(3, 4), precincts=precincts), order=order, layers=2,
                         sop=i % 2 == 0, eph=i > 1, parts=(3, 9), headers=[None, "PPT", "PPM"][i % 3],
                         in_tiles=i == 4, **tiles).encode()
        # The component begins at the second sample of the image.
        at = lambda n, start: np.maximum((np.arange(n) + start) // 2 - up(start, 2), 0)
        green = c[1].samples[np.ix_(at(h, 3), at(w, 5))]
        yield name, file(stream, c, 16), [rgb[0], green, rgb[2]]

    # Progression order changes, for the image and for tiles.
    volumes = [((0, 2), (0, 1), 1, RLCP), ((0, 3), (0, 3), 2, CPRL), ((1, 3), (1, 3), 3, PCRL), ((0, 3), (0, 3), 3, LRCP)]
    c = [Component(s) for s in rgb]
    yield "changes", file(Encoder(c, (w, h), small, layers=3, volumes=volumes, transform=True).encode(), c, 16), rgb
    c = [Component(s) for s in rgb]
    coding = Coding(levels=2, block=(3, 4), precincts=precincts)
    stream = Encoder(c, coding=coding, layers=3, volumes=volumes[-1:], tile_volumes=volumes, parts=(2, 5), **tiles)
    yield "changes-in-tiles", file(stream.encode(), c, 16), rgb

    # Different depths and signs, and opacity before the colours.
    c = [Component(picture(w, h, 3, 1), 1), Component(picture(w, h, 0, 12, True), 12, True),
         Component(picture(w, h, 1, 5), 5), Component(picture(w, h, 2, 16), 16)]
    definition = struct.pack(">H12H", 4, 0, 1, 0, 1, 0, 3, 2, 0, 2, 3, 0, 1)
    yield "depths", file(Encoder(c, (w, h), small).encode(), c, 16, box(b"cdef", definition)), [x.samples for x in c]

    # A palette; its fourth column is opacity.
    index = picture(w, h, 1, 3)
    c = [Component(index, 3)]
    table = np.random.default_rng(5).integers(0, 256, (6, 4))
    palette = struct.pack(">HB4B", 6, 4, 7, 7, 7, 7) + table.astype(np.uint8).tobytes()
    mapping = b"".join(struct.pack(">HBB", 0, 1, i) for i in range(4))
    definition = struct.pack(">H12H", 4, *[v for i in range(3) for v in (i, 0, i + 1)], 3, 1, 0)
    extra = box(b"pclr", palette) + box(b"cmap", mapping) + box(b"cdef", definition)
    yield "palette", file(Encoder(c, (w, h), small).encode(), c, 16, extra), [table[index.clip(0, 5), i] for i in range(4)]

    # Quantization: one step for all sub-bands, or one for each.
    derived = Coding(levels=3, block=(4, 4), reversible=False, steps=[(11, 300)], derived=True)
    c = [Component(s) for s in rgb]
    yield "derived", file(Encoder(c, (w, h), derived, transform=True).encode(), c, 16), None
    steps = [(10 - i // 4, 150 * i) for i in range(7)]
    expounded = Coding(levels=2, block=(4, 4), reversible=False, steps=steps, guard=3, style=BYPASS | CAUSAL)
    c = [Component(gray)]
    yield "expounded", file(Encoder(c, (w, h), expounded, layers=2).encode(), c, 17), None

    # One bit, for a stencil mask.
    c = [Component(picture(w, h, 2, 1), 1)]
    yield "bilevel", file(Encoder(c, (w, h), small).encode(), c, 17), [c[0].samples]

    # Colours with opacity, and multiplied with it.
    alpha = np.mgrid[:h, :w][1] * 255 // (w - 1)
    for name, kind, colors in [("opacity", 1, rgb), ("premultiplied", 2, [(s * alpha + 127) // 255 for s in rgb])]:
        c = [Component(s) for s in [*colors, alpha]]
        definition = struct.pack(">H12H", 4, *[v for i in range(3) for v in (i, 0, i + 1)], 3, kind, 0)
        stream = Encoder(c, (w, h), small).encode()
        yield name, file(stream, c, 16, box(b"cdef", definition)), [x.samples for x in c]

    # sYCC, with fewer samples for the colours.
    c = [Component(gray), Component(picture(31, 24, 2), dx=2, dy=2), Component(picture(31, 24, 3), dx=2, dy=2)]
    yield "sycc", file(Encoder(c, (w, h), small).encode(), c, 18), [
        gray, *(x.samples.repeat(2, 0).repeat(2, 1)[:h, :w] for x in c[1:])]

    # Files of OpenJPEG.
    pixels = np.stack(rgb, -1).astype(np.uint8)
    for name, mode, options in [
        ("openjpeg-lossless", "RGB", dict(irreversible=False, mct=1, progression="RPCL")),
        ("openjpeg-lossy", "RGB", dict(irreversible=True, mct=1, quality_mode="rates", quality_layers=[40, 10, 4])),
    ]:
        out = io.BytesIO()
        Image.fromarray(pixels, mode).save(out, "JPEG2000", **options)
        yield name, out.getvalue(), None if options["irreversible"] else rgb

    # CMYK, which PDF permits in addition.
    cmyk = [*rgb, picture(w, h, 4)]
    c = [Component(s) for s in cmyk]
    yield "cmyk", file(Encoder(c, (w, h), small).encode(), c, 12, brand=b"jpx "), cmyk


def opened(data):
    with Image.open(io.BytesIO(data)) as image:
        samples = np.array(image).astype(np.int64)
    return samples.reshape(*samples.shape[:2], -1).transpose(2, 0, 1)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for name, data, samples in make():
        try:
            other = opened(data)
        except Exception as error:
            other, note = None, f"OpenJPEG (Pillow): {error}"
        if samples is None:
            samples, note = other, "samples of OpenJPEG"
        elif other is not None:
            found = [int(abs(a - b).max()) for a, b in zip(other, samples)]
            same = len(other) == len(samples) and not any(found)
            note = "same samples in OpenJPEG" if same else f"OpenJPEG (Pillow) differs by {found}"
        print(f"{name}: {len(data)} bytes, {note}")
        (OUT / f"{name}.jp2").write_bytes(data)
        (OUT / f"{name}.bin").write_bytes(np.stack(samples).astype("<i4" if np.max(samples) > 32767 else "<i2").tobytes())


if __name__ == "__main__":
    main()
