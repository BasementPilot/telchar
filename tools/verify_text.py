"""Independent check of the text of pages (development tool only).

    cargo build -p telchar-cli
    python -I tools/verify_text.py [--show] [<file.pdf>...]

Compares `telchar text` with MuPDF for the given files, or for all examples:

1. Each page has the same characters, apart from white space and the order.
   Where MuPDF finds others, pdfminer.six is asked: one of both has to agree.
2. Each word is at the same place: its middle is inside the area of the
   character that MuPDF found there.

The environment variable TELCHAR names another program than
target/debug/telchar. --show lists the differences of characters.
"""
import collections
import glob
import os
import re
import subprocess
import sys
import unicodedata

import fitz
from pdfminer.high_level import extract_pages
from pdfminer.layout import LAParams, LTChar, LTContainer

fitz.TOOLS.mupdf_display_errors(False)
TOOL = os.path.abspath(os.environ.get("TELCHAR") or "target/debug/telchar" + (".exe" if os.name == "nt" else ""))
# What is different for a reason: the file, and what it is.
EXPLAINED = {}


def plain(text):
    """The characters without white space, in the compatibility form."""
    # MuPDF makes a soft hyphen of the one at the end of a line.
    text = unicodedata.normalize("NFKC", text).replace("\N{SOFT HYPHEN}", "-")
    return collections.Counter(c for c in text if unicodedata.category(c) != "Cc" and not c.isspace() and c not in "­​﻿‎‏")


def ours(path):
    """The words of each page with their areas."""
    run = subprocess.run([TOOL, "text", path, "--positions"], capture_output=True, timeout=600)
    if run.returncode not in (0, 1):
        return None, run.stderr.decode("utf-8", "replace").strip()
    pages = collections.defaultdict(list)
    for line in run.stdout.decode("utf-8").split("\n"):
        if line:
            page, area, text = line.split("\t", 2)
            pages[int(page) - 1].append((fitz.Rect([float(v) for v in area.split()]), text))
    return pages, run.stderr.decode("utf-8", "replace").strip()


def middle(char, along):
    """The middle of a character on its baseline. Programs have different
    opinions about its height."""
    (x, y), box = char["origin"], fitz.Rect(char["bbox"])
    (u, v), center = along, (box.tl + box.br) / 2
    far = (center.x - x) * u + (center.y - y) * v
    return x + far * u, y + far * v


def miner(path, number):
    out = []

    def walk(item):
        if isinstance(item, LTChar):
            out.append(item.get_text())
        elif isinstance(item, LTContainer):
            for other in item:
                walk(other)

    for page in extract_pages(path, page_numbers=[number], laparams=None):
        walk(page)
    return re.sub(r"\(cid:\d+\)", "�", "".join(out))


def check(path, show):
    pages, faults = ours(path)
    if pages is None:
        return "cannot be read: " + faults
    found = []
    with fitz.open(path) as doc:
        if doc.needs_pass:
            return "encrypted"
        for page in doc:
            page.remove_rotation()
            number = page.number
            words = pages[number]
            flags = fitz.TEXT_PRESERVE_LIGATURES | fitz.TEXT_PRESERVE_WHITESPACE
            raw = page.get_text("rawdict", flags=flags, clip=fitz.INFINITE_RECT())
            chars = [
                # MuPDF has vertical writing up to one glyph too low.
                (c["c"], middle(c, line["dir"]), span["size"] if line["wmode"] else 0)
                for block in raw["blocks"]
                for line in block.get("lines", [])
                for span in line["spans"]
                for c in span["chars"]
            ]
            mine, theirs = plain("".join(t for _, t in words)), plain("".join(c for c, _, _ in chars))
            if mine != theirs:
                other = plain(miner(path, number))
                if mine != other:
                    more, less = mine - theirs, theirs - mine
                    found.append(f"page {number + 1}: {sum(more.values())} more, {sum(less.values())} fewer of {sum(theirs.values())}")
                    if show:
                        found.append(f"    more {dict(more.most_common(12))} fewer {dict(less.most_common(12))}")
                        found.append(f"    pdfminer: more {dict((mine - other).most_common(8))} fewer {dict((other - mine).most_common(8))}")
                    continue
            # The same place: words are turned to the space of MuPDF.
            matrix = page.transformation_matrix
            lost = 0
            for area, text in words:
                area = area * matrix
                area.normalize()
                near = fitz.Rect(area.x0 - 1, area.y0 - 1, area.x1 + 1, area.y1 + 1)

                def is_near(point, more):
                    x, y = point
                    return near.x0 - more <= x <= near.x1 + more and near.y0 <= y <= near.y1 + more

                there = plain("".join(c for c, point, more in chars if is_near(point, more)))
                # Where pdfminer agreed, MuPDF can have other characters.
                if (plain(text) & theirs) - there and "�" not in text:
                    lost += 1
                    if show and lost < 4:
                        found.append(f"    {text!r} is not at {[round(v, 1) for v in area]}")
            if lost:
                found.append(f"page {number + 1}: {lost} of {len(words)} words are at another place")
    return "\n".join(found)


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    show = "--show" in sys.argv
    files = [a for a in sys.argv[1:] if a != "--show"]
    own = not files
    files = files or sorted(glob.glob("examples/output/*.pdf"))
    wrong = skipped = 0
    for path in files:
        result = check(path, show)
        if result == "encrypted" or (own and "encrypted" in path) or result.startswith("cannot be read: error: InvalidPassword"):
            skipped += 1
            continue
        reason = EXPLAINED.get(os.path.basename(path)) if own else None
        if result and not reason:
            wrong += 1
            print(f"{path}:\n  " + result.replace("\n", "\n  "))
    print(f"{len(files) - skipped} files compared, {wrong} with differences")
    print("text ok" if not wrong else "text FAILED")
    sys.exit(bool(wrong))


main()
