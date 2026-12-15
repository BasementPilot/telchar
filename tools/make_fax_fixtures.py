"""Generates tests/fixtures/fax/: an image as packed bits (1 is black) and its fax
data written by libtiff (development tool; needs Pillow). The names tell the parameters.
"""
import io
import os
import random

from PIL import Image, ImageDraw

W, H = 2700, 40
OUT = "tests/fixtures/fax/"
os.makedirs(OUT, exist_ok=True)

image = Image.new("1", (W, H), 0)
draw = ImageDraw.Draw(image)
random.seed(4)
draw.ellipse((3, 2, 70, 37), fill=1)
draw.line((60, 0, 400, 39), fill=1, width=3)
for x in range(400, 900, 9):
    draw.rectangle((x, 5 + x % 7, x + x % 5, 30), fill=1)
for y in range(8, 20):
    for x in range(900, 1100):
        image.putpixel((x, y), random.random() < 0.5)
for i, length in enumerate(range(1, 64, 5)):
    draw.line((1100, i * 3, 1100 + length * 9, i * 3), fill=1)
# Long runs of both colours, up to the whole line.
draw.rectangle((0, 38, W, 38), fill=1)
draw.rectangle((1, 36, 2650, 36), fill=1)
draw.rectangle((W - 1, 0, W, 20), fill=1)

# libtiff encodes the value 1 as black.
open(OUT + "pixels.bin", "wb").write(image.tobytes())

for name, compression, options in [
    ("group4", "group4", {}),
    ("group3-1d-eol", "group3", {292: 0}),
    ("group3-2d-eol", "group3", {292: 1}),
    ("group3-1d-eol-aligned", "group3", {292: 4}),
    ("group3-2d-eol-aligned", "group3", {292: 5}),
    ("huffman-aligned", "tiff_ccitt", {}),
]:
    stream = io.BytesIO()
    image.save(stream, "TIFF", compression=compression, tiffinfo={278: H, **options})
    tiff = Image.open(io.BytesIO(stream.getvalue()))
    tags = tiff.tag_v2
    assert len(tags[273]) == 1 and tags.get(266, 1) == 1, "one strip, high bit first"
    start, length = tags[273][0], tags[279][0]
    open(f"{OUT}{name}.bin", "wb").write(stream.getvalue()[start:start + length])
    print(name, length, "bytes, options", tags.get(292), "photometric", tags[262])
