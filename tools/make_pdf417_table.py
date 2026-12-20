"""Makes crates/telchar-barcodes/src/pdf417/patterns.rs: the bars of the 929
codewords of PDF417 in its three clusters (ISO/IEC 15438, Annex A). Development
tool only.

The patterns are read from symbols that the encoder in MuPDF (ZXing) draws for
numbers. Their codewords are calculated here, including those for error
correction, so that a wrong pattern would be a contradiction. At the end, the
widths of the bars are compared with the rule for the cluster.

usage: python -I tools/make_pdf417_table.py
"""
import random

import numpy as np
import pymupdf
from pymupdf import mupdf

OUT = "crates/telchar-barcodes/src/pdf417/patterns.rs"
CHANCE = random.Random(417)


def modules(text, level):
    """The rows of a symbol, each once."""
    pixmap = pymupdf.Pixmap(mupdf.fz_new_barcode_pixmap(mupdf.FZ_BARCODE_PDF417, text, 0, level, 0, 0))
    image = np.frombuffer(pixmap.samples, np.uint8).reshape(pixmap.height, pixmap.stride)[:, ::pixmap.n] < 128
    ys, xs = np.flatnonzero(image.any(1)), np.flatnonzero(image.any(0))
    image = image[ys[0]:ys[-1] + 1, xs[0]:xs[-1] + 1:2]
    return np.array([image[0]] + [b for a, b in zip(image, image[1:]) if (a != b).any()])


def numeric(digits):
    out = [902]
    for start in range(0, len(digits), 44):
        value, part = int("1" + digits[start:start + 44]), []
        while value:
            value, rest = divmod(value, 900)
            part.append(rest)
        out += part[::-1]
    return out


def correction(data, count):
    generator = [1]
    for i in range(1, count + 1):
        root = pow(3, i, 929)
        generator = [(a - b * root) % 929 for a, b in zip(generator + [0], [0] + generator)]
    rest = list(data) + [0] * count
    for at in range(len(data)):
        factor = rest[at]
        for i, value in enumerate(generator):
            rest[at + i] = (rest[at + i] - factor * value) % 929
    return [-value % 929 for value in rest[-count:]]


def cluster(pattern):
    """(b1 - b2 + b3 - b4) modulo 9, where b are the widths of the bars."""
    runs = [len(part) for part in f"{pattern:017b}".replace("01", "0 1").replace("10", "1 0").split()]
    assert len(runs) == 8 and max(runs) <= 6 and pattern >> 16 == 1
    return (runs[0] - runs[2] + runs[4] - runs[6]) % 9


def main():
    tables = [{}, {}, {}]
    while any(len(table) < 929 for table in tables):
        level = CHANCE.randrange(8)
        text = "".join(CHANCE.choice("0123456789") for _ in range(CHANCE.randrange(44, 1100)))
        try:
            symbol = modules(text, level)
        except mupdf.FzErrorBase:
            continue
        rows, columns = len(symbol), (symbol.shape[1] - 69) // 17
        data, count = numeric(text), 2 << level
        space = rows * columns - count
        if not 0 <= space - 1 - len(data) < columns:
            # The encoder chose another level.
            continue
        words = [space, *data] + [900] * (space - 1 - len(data))
        words += correction(words, count)
        for at, word in enumerate(words):
            row, left = at // columns, 17 * (at % columns + 2)
            pattern = int("".join("01"[int(m)] for m in symbol[row, left:left + 17]), 2)
            assert tables[row % 3].setdefault(word, pattern) == pattern, (row % 3, word)
    for number, table in enumerate(tables):
        assert len(set(table.values())) == 929 and {cluster(p) for p in table.values()} == {3 * number}
    lines = ["//! The bars of the codewords (ISO/IEC 15438, Annex A), made by", "//! `tools/make_pdf417_table.py`.", "",
             "/// The 17 modules of each codeword, by cluster. The first one is always dark", "/// and left out here.",
             "#[rustfmt::skip]", "pub(super) const PATTERNS: [[u16; 929]; 3] = ["]
    for table in tables:
        lines.append("    [")
        values = [f"{table[word] & 0xFFFF:#06X}".replace("0X", "0x") for word in range(929)]
        lines += ["        " + ", ".join(values[i:i + 12]) + "," for i in range(0, 929, 12)]
        lines.append("    ],")
    lines.append("];")
    with open(OUT, "w", encoding="utf-8", newline="\n") as file:
        file.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
