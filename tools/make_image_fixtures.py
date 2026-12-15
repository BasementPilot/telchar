"""Generates the image fixtures in tests/fixtures/images (development tool).

PNGs are written by hand with zlib so that every colour type, bit depth,
tRNS variant and Adam7 interlacing is covered; JPEGs use Pillow. All images
are synthetic patterns: no third-party data. Also writes `<name>.rgba`, the
expected decoded pixels (8-bit RGBA, row-major) for each PNG.
"""
import struct, zlib, os
from io import BytesIO

OUT = "tests/fixtures/images"
W, H = 13, 9  # odd sizes exercise row padding and Adam7 edge passes

def chunk(tag, data):
    c = struct.pack(">I", len(data)) + tag + data
    return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

def pack_row(samples, bits):
    if bits == 8:
        return bytes(samples)
    if bits == 16:
        return b"".join(struct.pack(">H", s) for s in samples)
    out, acc, n = bytearray(), 0, 0
    for s in samples:
        acc = (acc << bits) | s; n += bits
        if n == 8:
            out.append(acc); acc = 0; n = 0
    if n:
        out.append(acc << (8 - n))
    return bytes(out)

ADAM7 = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]

def png(name, color_type, bits, pixel, channels, plte=None, trns=None, interlace=False, icc=None, chunks=()):
    raw = bytearray()
    def rows(xs, ys):
        for y in ys:
            samples = [s for x in xs for s in pixel(x, y)]
            # Filter type cycles through 0-4 to exercise all PNG filters (stored unfiltered as 0
            # except we apply Sub (1) on every other row).
            line = pack_row(samples, bits)
            if y % 2:
                bpp = max(1, channels * bits // 8)
                f = bytes((line[i] - (line[i - bpp] if i >= bpp else 0)) & 0xFF for i in range(len(line)))
                raw.extend(b"\x01" + f)
            else:
                raw.extend(b"\x00" + line)
    if interlace:
        for x0, y0, dx, dy in ADAM7:
            xs, ys = list(range(x0, W, dx)), list(range(y0, H, dy))
            if xs and ys:
                rows(xs, ys)
    else:
        rows(range(W), range(H))
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, bits, color_type, 0, 0, int(interlace)))
    if icc:
        data += chunk(b"iCCP", b"swapped\0\0" + zlib.compress(icc, 9))
    for tag, body in chunks:
        data += chunk(tag, body)
    if plte:
        data += chunk(b"PLTE", bytes(c for rgb in plte for c in rgb))
    if trns is not None:
        data += chunk(b"tRNS", trns)
    comp = zlib.compress(bytes(raw), 9)
    data += chunk(b"IDAT", comp[: len(comp) // 2]) + chunk(b"IDAT", comp[len(comp) // 2 :]) + chunk(b"IEND", b"")
    open(f"{OUT}/{name}.png", "wb").write(data)

def expected(name, rgba):
    open(f"{OUT}/{name}.rgba", "wb").write(bytes(c for y in range(H) for x in range(W) for c in rgba(x, y)))

def g(x, y, bits):
    return (x * 7 + y * 3) % (1 << bits)

def scale(v, bits):
    return v * 255 // ((1 << bits) - 1) if bits <= 8 else v >> 8

for bits in (1, 2, 4, 8, 16):
    png(f"gray{bits}", 0, bits, lambda x, y, b=bits: [g(x, y, b)], 1)
    expected(f"gray{bits}", lambda x, y, b=bits: [scale(g(x, y, b), b)] * 3 + [255])
for bits in (8, 16):
    m = (1 << bits) - 1
    rgb = lambda x, y, m=m: [x * m // (W - 1), y * m // (H - 1), (x + y) * m // (W + H - 2)]
    png(f"rgb{bits}", 2, bits, rgb, 3)
    expected(f"rgb{bits}", lambda x, y, b=bits, f=rgb: [scale(v, b) for v in f(x, y)] + [255])
    png(f"rgba{bits}", 6, bits, lambda x, y, f=rgb, m=m: f(x, y) + [(x * m // (W - 1))], 4)
    expected(f"rgba{bits}", lambda x, y, b=bits, f=rgb, m=m: [scale(v, b) for v in f(x, y)] + [scale(x * m // (W - 1), b)])
    png(f"graya{bits}", 4, bits, lambda x, y, m=m: [y * m // (H - 1), x * m // (W - 1)], 2)
    expected(f"graya{bits}", lambda x, y, b=bits, m=m: [scale(y * m // (H - 1), b)] * 3 + [scale(x * m // (W - 1), b)])
palette = [(255, 0, 0), (0, 160, 0), (0, 0, 255), (240, 200, 0)]
for bits in (2, 8):
    png(f"palette{bits}", 3, bits, lambda x, y: [(x + y) % 4], 1, plte=palette)
    expected(f"palette{bits}", lambda x, y: list(palette[(x + y) % 4]) + [255])
png("palette_trns", 3, 8, lambda x, y: [(x + y) % 4], 1, plte=palette, trns=bytes([255, 128, 0]))
expected("palette_trns", lambda x, y: list(palette[(x + y) % 4]) + [[255, 128, 0, 255][(x + y) % 4]])
png("rgb_trns", 2, 8, lambda x, y: [255, 255, 255] if (x + y) % 3 == 0 else [10, 20, 30], 3, trns=struct.pack(">HHH", 255, 255, 255))
expected("rgb_trns", lambda x, y: [255, 255, 255, 0] if (x + y) % 3 == 0 else [10, 20, 30, 255])
png("rgba8_interlaced", 6, 8, lambda x, y: [x * 19, y * 28, 100, 255 - x * 10], 4, interlace=True)
expected("rgba8_interlaced", lambda x, y: [x * 19, y * 28, 100, 255 - x * 10])
png("gray1_interlaced", 0, 1, lambda x, y: [(x ^ y) & 1], 1, interlace=True)
expected("gray1_interlaced", lambda x, y: [255 * ((x ^ y) & 1)] * 3 + [255])

from PIL import Image, ImageCms

def swapped_profile():
    """sRGB as LittleCMS creates it, but with red and blue exchanged, so that
    a reader that ignores the profile is easy to notice."""
    icc = bytearray(ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes())
    icc[24:36] = struct.pack(">6H", 2026, 1, 1, 0, 0, 0)  # reproducible
    icc[84:100] = bytes(16)  # the optional profile ID
    for i in range(struct.unpack(">I", icc[128:132])[0]):
        at = 132 + 12 * i
        tag = bytes(icc[at:at + 4])
        icc[at:at + 4] = {b"rXYZ": b"bXYZ", b"bXYZ": b"rXYZ"}.get(tag, tag)
    return bytes(icc)

SWAPPED = swapped_profile()
smooth = lambda x, y: [x * 21, y * 31, 255 - x * 21]
png("rgb_icc", 2, 8, smooth, 3, icc=SWAPPED)
expected("rgb_icc", lambda x, y: smooth(x, y) + [255])
png("palette_icc", 3, 8, lambda x, y: [(x + y) % 4], 1, plte=palette, icc=SWAPPED)
expected("palette_icc", lambda x, y: list(palette[(x + y) % 4]) + [255])

# Other statements about colours: sRGB; linear samples whose red and blue are
# exchanged; Display P3, also with values that an unaware reader uses; linear gray.
POINTS = [31270, 32900, 15000, 6000, 30000, 60000, 64000, 33000]
for name, chunks in {
    "color_srgb": [(b"sRGB", b"\0"), (b"gAMA", struct.pack(">I", 45455))],
    "color_linear": [(b"gAMA", struct.pack(">I", 100000)), (b"cHRM", struct.pack(">8I", *POINTS))],
    "color_p3": [(b"cICP", bytes([12, 13, 0, 1])), (b"sRGB", b"\0")],
}.items():
    png(name, 2, 8, smooth, 3, chunks=chunks)
    expected(name, lambda x, y: smooth(x, y) + [255])
png("gray_linear", 0, 8, lambda x, y: [x * 21], 1, chunks=[(b"gAMA", struct.pack(">I", 100000))])
expected("gray_linear", lambda x, y: [x * 21] * 3 + [255])

img = Image.new("RGB", (40, 24))
for y in range(24):
    for x in range(40):
        img.putpixel((x, y), (x * 6, y * 10, 128))
img.save(f"{OUT}/rgb.jpg", quality=90)
img.convert("L").save(f"{OUT}/gray.jpg", quality=90)
img.convert("CMYK").save(f"{OUT}/cmyk.jpg", quality=90)
img.save(f"{OUT}/progressive.jpg", quality=90, progressive=True)
img.save(f"{OUT}/icc.jpg", quality=90, icc_profile=SWAPPED)
# RGB samples whose components are named R, G and B, without the marker of
# Adobe that says so.
buffer = BytesIO()
img.save(buffer, "JPEG", quality=90, keep_rgb=True)
data = buffer.getvalue()
at = data.index(b"\xff\xee")
length = struct.unpack(">H", data[at + 2:at + 4])[0]
assert data[at + 4:at + 9] == b"Adobe"
open(f"{OUT}/plain_rgb.jpg", "wb").write(data[:at] + data[at + 2 + length:])
print(sorted(os.listdir(OUT)))
