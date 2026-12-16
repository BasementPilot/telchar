"""Generates crates/telchar-document/src/east_asian.bin (development only).

The characters of the double-byte codes of Shift JIS, Big Five, GBK and
Unified Hangul Code, which FDF files can use (ISO 32000-2 Table 246), from the
code pages 932, 950, 936 and 949 of Python. Four tables follow each other in
one zlib stream. Each has a row for every first byte from 81 to FE with 191
UTF-16 units (big-endian) for the second bytes 40 to FE, 0 for invalid codes.
"""
import zlib

out = bytearray()
for name in ("cp932", "cp950", "gbk", "cp949"):
    count = 0
    for first in range(0x81, 0xFF):
        for second in range(0x40, 0xFF):
            try:
                text = bytes([first, second]).decode(name)
            except UnicodeDecodeError:
                text = ""
            if len(text) != 1:  # Shift JIS also has single bytes in this range.
                text = "\0"
            count += text != "\0"
            out += text.encode("utf-16-be")
    print(name, count)
data = zlib.compress(bytes(out), 9)
with open("crates/telchar-document/src/east_asian.bin", "wb") as f:
    f.write(data)
print(len(out), "->", len(data))
