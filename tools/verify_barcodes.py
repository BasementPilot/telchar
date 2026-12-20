"""Independent check of barcodes (development tool only): reads thousands of
codes, and those in the example file, with the decoder in MuPDF (ZXing) and
QR codes also with OpenCV. Some codes are damaged before. Compares the
choice of the mask in QR codes with a calculation of its own, and Micro QR
codes and GS1 DataBar with those that MuPDF makes (zint): the same modules,
mask included. Where MuPDF makes another DataBar Expanded, it has chosen
other modes for the same content; both have to be read.

usage: cargo build -p telchar-barcodes --examples
       python -I tools/verify_barcodes.py [<file.pdf>...]
With files, prints the first code that is found on each page.
"""
import collections
import itertools
import multiprocessing
import os
import random
import re
import subprocess
import sys

import cv2
import numpy as np
import pymupdf
from pymupdf import mupdf

EXAMPLE = "examples/output/barcodes.pdf"
CONTROLS = {name: chr(i) for i, name in enumerate(
    "NUL SOH STX ETX EOT ENQ ACK BEL BS HT LF VT FF CR SO SI DLE DC1 DC2 DC3 DC4 NAK SYN ETB CAN EM SUB ESC FS GS RS US"
    .split())} | {"DEL": "\x7f"}
MASKS = [
    lambda x, y: (x + y) % 2, lambda x, y: y % 2, lambda x, y: x % 3, lambda x, y: (x + y) % 3,
    lambda x, y: (x // 3 + y // 2) % 2, lambda x, y: x * y % 2 + x * y % 3,
    lambda x, y: (x * y % 2 + x * y % 3) % 2, lambda x, y: ((x + y) % 2 + x * y % 3) % 2,
]


def decode(image):
    """Type and text of the code in an array of grey values."""
    height, width = image.shape
    pixmap = pymupdf.Pixmap(pymupdf.csGRAY, width, height, image.tobytes(), 0)
    try:
        text, kind = mupdf.fz_decode_barcode_from_pixmap(pixmap.this, 0)
    except Exception:
        return None, None
    return mupdf.fz_string_from_barcode_type(kind), text


def picture(modules, left, right, scale=3):
    is_matrix = len(modules) > 1
    if is_matrix:
        # MuPDF does not find codes that fill a picture.
        left, right = max(left, 1), max(right, 1)
    above = left if is_matrix else 0
    image = np.pad(np.where(modules, 0, 255).astype(np.uint8), ((above, above), (left, right)), constant_values=255)
    return image.repeat(scale, axis=1).repeat(scale if is_matrix else 60, axis=0)


def printed(text):
    """As MuPDF shows control characters: those in text have names."""
    return re.sub(r"<([A-Z0-9]{2,3})>", lambda m: CONTROLS.get(m[1], m[0]), text)


def full_ascii(text):
    """What readers make of pairs in Code 39."""
    def replace(m):
        sign, letter = m[0]
        n = ord(letter) - 64
        if sign == "$":
            return chr(n)
        if sign == "+":
            return letter.lower()
        if sign == "/":
            return ":" if letter == "Z" else chr(32 + n)
        if n > 20:
            return {"U": "\0", "V": "@", "W": "`"}.get(letter, "\x7f")
        return chr(n + (26 if n <= 5 else 53 if n <= 10 else 80 if n <= 15 else 107))
    return re.sub(r"[$+/%][A-Z]", replace, text)


def made_by_mupdf(kind, text, level=0):
    """The modules of the code that MuPDF makes: rows of a matrix code, or
    the bars."""
    kinds = {"MICROQRCODE": mupdf.FZ_BARCODE_MICROQRCODE, "DATABAR": mupdf.FZ_BARCODE_DATABAR,
             "GS1-DATABAREXPANDED": mupdf.FZ_BARCODE_DATABAREXPANDED}
    value = {"DATABAR": text[4:17], "GS1-DATABAREXPANDED": re.sub(r"\((\d+)\)", r"[\1]", text)}.get(kind, text)
    pixmap = mupdf.fz_new_barcode_pixmap(kinds[kind], value, 1, level, 0, 0)
    samples = np.frombuffer(bytes(mupdf.fz_pixmap_samples_memoryview(pixmap)), np.uint8)
    image = samples.reshape(pixmap.h(), pixmap.w(), pixmap.n())[:, :, 0] < 128
    return image if kind == "MICROQRCODE" else image[image.shape[0] // 2:image.shape[0] // 2 + 1]


def is_read(kind, text, found, what):
    if what is None:
        return False
    if kind == "DATABAR":
        return found == "databar" and what == text[4:]
    if kind.startswith("GS1-"):
        # Without parentheses; a separator follows a lot or serial number.
        # Values may contain brackets, but not an identifier in them.
        split = re.split(r"\((\d{2,4})\)", text)[1:]
        parts = list(zip(split[::2], split[1::2]))
        plain = "".join(i + v + ("\x1d" if i in ("10", "21") else "") for i, v in parts).rstrip("\x1d")
        return found == kind[4:].lower() and printed(what) == plain
    if kind == "EAN13" and text.startswith("0"):
        return (found, what) == ("upca", text[1:])
    if kind == "CODE39":
        return found == "code39" and any(t in (what, printed(what)) for t in (text, full_ascii(text)))
    return found == kind.lower().removesuffix("-logo").removesuffix("-low") and text in (what, printed(what))


def penalty(modules):
    """The rules of ISO/IEC 18004, 7.8.3.1."""
    total = 0
    for lines in (modules, modules.T):
        for line in lines:
            total += sum(n - 2 for n in (len(list(run)) for _, run in itertools.groupby(line)) if n >= 5)
            text = "0000" + "".join("01"[int(m)] for m in line) + "0000"
            total += 40 * len(re.findall("(?=10111010000|00001011101)", text))
    same = (modules[1:, 1:] == modules[:-1, 1:]) & (modules[1:, 1:] == modules[1:, :-1])
    total += 3 * int((same & (modules[1:, 1:] == modules[:-1, :-1])).sum())
    return total + int(abs(20 * int(modules.sum()) - 10 * modules.size) // modules.size) * 10


def format_bits(level, mask):
    data = level << 3 | mask
    rest = data << 10
    for i in range(4, -1, -1):
        if rest >> (10 + i) & 1:
            rest ^= 0x537 << i
    return (data << 10 | rest) ^ 0x5412


def format_places(side):
    first = [(8, i) for i in range(6)] + [(8, 7), (8, 8), (7, 8)] + [(14 - i, 8) for i in range(9, 15)]
    second = [(side - 1 - i, 8) for i in range(8)] + [(8, side - 15 + i) for i in range(8, 15)]
    return [(i, x, y) for places in (first, second) for i, (x, y) in enumerate(places)]


def has_best_mask(modules):
    """Puts the other masks on a symbol, and compares the penalties."""
    side = len(modules)
    places = format_places(side)
    found = sum(int(modules[y, x]) << i for i, x, y in places[:15])
    options = [(level, mask) for level in range(4) for mask in range(8) if format_bits(level, mask) == found]
    if len(options) != 1:
        return False
    level, used = options[0]
    version = (side - 17) // 4
    fixed = np.zeros((side, side), bool)
    fixed[6, :] = fixed[:, 6] = True
    fixed[:9, :9] = fixed[:9, side - 8:] = fixed[side - 8:, :9] = True
    if version > 6:
        fixed[:6, side - 11:side - 8] = fixed[side - 11:side - 8, :6] = True
    # Alignment patterns: where the module in the middle is in its ring.
    if version > 1:
        count = version // 7 + 2
        step = 26 if version == 32 else -(-(4 * version + 4) // (2 * count - 2)) * 2
        centres = [6] + [side - 7 - i * step for i in range(count - 1)][::-1]
        for x, y in itertools.product(centres, centres):
            if (x, y) not in ((6, 6), (6, side - 7), (side - 7, 6)):
                fixed[y - 2:y + 3, x - 2:x + 3] = True
    ys, xs = np.indices((side, side))
    penalties = []
    for mask in range(8):
        other = modules ^ (((MASKS[mask](xs, ys) == 0) ^ (MASKS[used](xs, ys) == 0)) & ~fixed)
        for i, x, y in places:
            other[y, x] = format_bits(level, mask) >> i & 1
        penalties.append(penalty(other))
    return penalties[used] == min(penalties)


def check_sample(line):
    """The results of the checks of a code, by name."""
    kind, content, width, left, right, modules = line.split()
    left, right, text = int(left), int(right), bytes.fromhex(content).decode()
    modules = np.array([c == "1" for c in modules]).reshape(-1, int(width))
    image = picture(modules, left, right)
    checks = {"read": is_read(kind, text, *decode(image))}
    if kind == "DATABAR" and not checks["read"]:
        # Some cannot be read by ZXing, even as MuPDF draws them itself.
        own = mupdf.fz_new_barcode_pixmap(mupdf.FZ_BARCODE_DATABAR, text[4:17], 3, 0, 1, 0)
        try:
            found = mupdf.fz_string_from_barcode_type(mupdf.fz_decode_barcode_from_pixmap(own, 0)[1])
        except Exception:
            found = "none"
        if found == "none":
            checks = {"not read, as MuPDF's own": True}
    if kind == "MICROQRCODE" and text.isascii() or kind in ("DATABAR", "GS1-DATABAREXPANDED"):
        theirs = None
        # The level of Micro QR codes is not in the samples: one of the same
        # size.
        for level in range(4 if kind == "MICROQRCODE" else 1):
            try:
                made = made_by_mupdf(kind, text, level)
            except Exception:
                # MuPDF does not make all, for example not values with brackets.
                continue
            if theirs is None or made.shape == modules.shape and (made == modules).all():
                theirs = made
        is_same_mode = theirs is not None and theirs.shape == modules.shape and (theirs == modules).all()
        if theirs is not None and (kind != "GS1-DATABAREXPANDED" or is_same_mode):
            checks["as made by MuPDF"] = theirs.shape == modules.shape and bool((theirs == modules).all())
    # M1 only detects errors.
    is_correcting = kind != "MICROQRCODE" or len(modules) > 11
    if len(modules) > 1 and not kind.endswith(("-LOGO", "-LOW")) and is_correcting:
        # A spot: the correction has to work. The place avoids patterns.
        side = min(modules.shape)
        size = max(1, side // 16)
        chance = random.Random(line)
        y, x = (chance.randrange(side // 2, side * 3 // 4) for _ in range(2))
        if kind == "MICROQRCODE":
            # Below and right of the finder pattern and the format.
            y, x = (chance.randrange(9, side) for _ in range(2))
        if kind == "AZTEC":
            # Left of the rings.
            x = chance.randrange(max(side // 2 - 7 - size, 1))
        damaged = modules.copy()
        damaged[y:y + size, x:x + size] ^= True
        checks["read with damage"] = is_read(kind, text, *decode(picture(damaged, left, right)))
    if kind == "QRCODE":
        if len(modules) < 60:
            checks["best mask"] = has_best_mask(modules)
        if text.isascii():
            # OpenCV does not read all codes, but shall not read other texts.
            found = cv2.QRCodeDetector().detectAndDecode(image)[0]
            checks["no other text in OpenCV"] = found in ("", text)
            if found:
                checks["read by OpenCV"] = found == text
    problems = [(kind, modules.shape, name, ascii(text)[:100]) for name, ok in checks.items() if not ok]
    return [f"{kind}: {name}" for name, ok in checks.items() if ok], problems


def check_samples(path):
    lines = subprocess.run([path], capture_output=True, check=True, text=True).stdout.splitlines()
    counts, wrong = collections.Counter(), []
    with multiprocessing.Pool(min(6, multiprocessing.cpu_count())) as pool:
        for passed, problems in pool.imap(check_sample, lines, 50):
            counts.update(passed)
            wrong += problems
    for name, count in sorted(counts.items()):
        print(f"{count:6} {name}")
    return wrong


def grey(page):
    """The page with 300 pixels per inch."""
    pixmap = page.get_pixmap(dpi=300, colorspace=pymupdf.csGRAY, alpha=False)
    return np.frombuffer(pixmap.samples, np.uint8).reshape(pixmap.height, pixmap.width)


def check_file(path):
    doc = pymupdf.open(path)
    scale = 300 / 25.4
    image = grey(doc[0])
    expected = [
        ("qrcode", "BCD\n002\n1\nSCT\n\nMusterdruck GmbH\nDE02120300000000202051\nEUR1586.27\n\n\nRechnung 2026-0107",
         (25, 215, 35, 35)),
        ("qrcode", "https://example.org/größe", (85, 215, 35, 35)),
        ("datamatrix", "Telchar 2026", (145, 225, 15, 15)),
        ("datamatrix", "Telchar 2026", (25, 190, 26, 12)),
        ("datamatrix", "01095011015300031727123110AB-123", (85, 187, 15, 15)),
        ("ean13", "4006381333931", (25, 150, 31.35, 22.85)),
        ("ean8", "96385074", (85, 150, 22.11, 18.23)),
        ("upca", "036000291452", (135, 150, 31.35, 22.85)),
        ("code128", "Telchar-0107", (25, 115, 55, 15)),
        ("code39", "TELCHAR 39", (100, 115, 75, 15)),
        ("code128", "01095011015300031727123110AB-123", (25, 75, 100, 25)),
        ("itf", "15400141288763", (25, 30, 137, 32)),
    ]
    wrong = []
    first = len(expected)
    # In colours, with a logo, on the second page, and more.
    logos = grey(doc[1])
    expected += [("qrcode", "https://example.org/telchar", (20 + 60 * i, 200, 50, 50)) for i in range(3)]
    boarding = "M1MUSTER/ERIKA        E0107AB NUEBERXY 0107 110Y012A0001 100"
    expected += [("pdf417", boarding, (20, 160, 70, 22)), ("aztec", boarding, (120, 157, 25, 25))]
    article = "01095011015300031727123110AB-123"
    expected += [
        ("microqrcode", "TELCHAR-0107", (20, 110, 15, 15)),
        ("qrcode", "https://example.com/01/09501101530003/10/AB-123?17=271231", (60, 100, 30, 30)),
        ("qrcode", article, (120, 100, 30, 30)),
        ("databar", "09501101530003", (20, 45, 40, 14)),
        ("databarexpanded", article, (80, 45, 93, 11.5)),
    ]
    for i, (kind, text, (x, y, w, h)) in enumerate(expected):
        image = logos if i >= first else image
        margin = 3
        box = [int(v * scale) for v in (297 - y - h - margin, 297 - y + margin, max(x - (5 if w == 50 else 9), 0), x + w + (5 if w == 50 else 9))]
        found, what = decode(np.ascontiguousarray(image[box[0]:box[1], box[2]:box[3]]))
        if found != kind or what is None or text not in (what, printed(what)):
            wrong.append((path, kind, text, found, what))
    print(f"{len(expected) - len(wrong):6} codes of {path}")
    return wrong


def main():
    if len(sys.argv) > 1:
        for path in sys.argv[1:]:
            for page in pymupdf.open(path):
                print(path, page.number + 1, *(ascii(v) for v in decode(grey(page))))
        return
    suffix = ".exe" if sys.platform == "win32" else ""
    wrong = check_samples(os.path.abspath(f"target/debug/examples/samples{suffix}")) + check_file(EXAMPLE)
    for what in wrong[:20]:
        print("WRONG", *(ascii(w) for w in what))
    if wrong:
        sys.exit(f"{len(wrong)} problems")
    print("barcodes: all as expected")


if __name__ == "__main__":
    main()
