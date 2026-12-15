"""Independent check of annotations (development tool only).

- pypdf and MuPDF read the types, texts, authors and replies of the examples;
- MuPDF shows the appearances: colours at known places, and that every
  annotation that can be seen changes the page only near its rectangle;
- MuPDF draws the same line endings and quadrilaterals itself;
- MuPDF adds annotations to a file of Telchar, and Telchar reads them.

usage: python -I tools/verify_annotations.py   (after `cargo build -p telchar-cli`)
"""
import os
import subprocess
import tempfile
from collections import Counter

import fitz
import pypdf

PLAIN, REVIEWED = "examples/output/annotations.pdf", "examples/output/annotations-reviewed.pdf"
CLI = os.path.abspath("target/debug/telchar" + (".exe" if os.name == "nt" else ""))
TYPES = {
    "Highlight": 1, "Underline": 1, "Squiggly": 1, "StrikeOut": 1, "Popup": 1, "Caret": 2, "Text": 7,
    "FileAttachment": 1, "Line": 7, "Square": 2, "Circle": 2, "Polygon": 2, "PolyLine": 1, "Ink": 1,
    "FreeText": 3, "Stamp": 3, "Redact": 1, "Watermark": 1, "PrinterMark": 1,
}


def telchar(*args, ok=(0,)):
    result = subprocess.run([CLI, *args], capture_output=True, text=True, encoding="utf-8")
    assert result.returncode in ok, (args, result.stdout, result.stderr)
    return result.stdout


def annotations(path):
    return [[a.get_object() for a in page["/Annots"]] for page in pypdf.PdfReader(path).pages]


def read():
    first, second = annotations(PLAIN)
    found = Counter(a["/Subtype"][1:] for a in first + second)
    assert found == TYPES, found
    # MuPDF leaves out windows, as its documentation says.
    doc = fitz.open(PLAIN)
    for page, expected in zip(doc, (first, second)):
        names = [a.type[1] for a in page.annots()]
        assert names == [a["/Subtype"][1:] for a in expected if a["/Subtype"] != "/Popup"], names
    highlight = next(a for a in doc[0].annots() if a.type[1] == "Highlight")
    assert (highlight.info["content"], highlight.info["title"]) == ("Highlight", "Ada"), highlight.info
    assert highlight.info["creationDate"] == "D:20261215100000Z", highlight.info
    line_ends = [a.line_ends for a in doc[0].annots() if a.type[1] == "Line"][:5]
    assert line_ends == [(1, 2), (3, 4), (6, 5), (9, 7), (0, 8)], line_ends
    # The marked areas contain the marked words.
    for annot in doc[0].annots():
        if annot.type[1] in ("Highlight", "Underline", "Squiggly", "StrikeOut"):
            x = [v[0] for v in annot.vertices]
            y = [v[1] for v in annot.vertices]
            words = doc[0].get_text(clip=fitz.Rect(min(x), min(y), max(x), max(y))).split()
            assert words[0] == "These" and len(words) >= 4, words

    before, after = annotations(PLAIN), annotations(REVIEWED)
    assert [len(a) - len(b) for a, b in zip(after, before)] == [2, 2]
    reply, state = after[0][-2:]
    assert (reply["/Contents"], reply["/T"], reply["/IRT"]["/Subtype"]) == ("I agree.", "Grace", "/Highlight")
    assert (state["/State"], state["/StateModel"], state["/IRT"]["/Subtype"]) == ("Accepted", "Review", "/Squiggly")
    with open(PLAIN, "rb") as a, open(REVIEWED, "rb") as b:
        assert b.read().startswith(a.read()), "not an incremental update"


def near(color, expected, tolerance=6):
    return all(abs(a - b) <= tolerance for a, b in zip(color, expected))


def look():
    doc = fitz.open(PLAIN)
    pages = [page.get_pixmap(dpi=144) for page in doc]

    def color(page, x, y):
        return pages[page].pixel(int(x * 2), int((842 - y) * 2))

    pale, blue, white = (255, 247, 204), (26, 77, 179), (255, 255, 255)
    assert near(color(0, 110, 420), pale)                        # rectangle
    assert near(color(0, 234, 422), tuple(255 - 0.4 * (255 - c) for c in blue))  # transparent ellipse
    assert near(color(0, 356, 422), white)                       # cloud without interior
    assert near(color(0, 478, 422), pale)                        # elliptic cloud
    assert near(color(1, 200, 700), pale) and near(color(1, 450, 705), white)    # text boxes
    assert near(color(1, 506, 14), (0, 0, 0))                # printer's mark
    # Multiplied: black text below of the highlight stays black.
    area = [color(0, 60 + x / 2, 741 + y / 2) for x in range(400) for y in range(24)]
    assert min(sum(c) for c in area) < 60 and any(near(c, (255, 217, 51), 30) for c in area)

    # Each annotation changes the page, and only inside of its rectangle.
    for number in range(2):
        page = doc[number]
        count = len(list(page.annots()))
        for index in range(count):
            doc = fitz.open(PLAIN)
            page = doc[number]
            annot = list(page.annots())[index]
            kind, rect = annot.type[1], annot.rect + (-1, -1, 1, 1)
            page.delete_annot(annot)
            pixmap = page.get_pixmap(dpi=144)
            width, bytes_per_row = pixmap.width, pixmap.stride
            old, new = pages[number].samples, pixmap.samples
            changed = [
                (i % width / 2, i // width / 2)
                for row in range(pixmap.height)
                if old[row * bytes_per_row:(row + 1) * bytes_per_row] != new[row * bytes_per_row:(row + 1) * bytes_per_row]
                for i in range(row * width, (row + 1) * width)
                if old[3 * i:3 * i + 3] != new[3 * i:3 * i + 3]
            ]
            assert changed, (number, index, kind, "cannot be seen")
            if kind != "Watermark":
                outside = [p for p in changed if not fitz.Point(p) in rect]
                assert not outside, (number, index, kind, rect, outside[:5])


def added_by_others(folder):
    path = os.path.join(folder, "mupdf.pdf")
    doc = fitz.open(PLAIN)
    page = doc[1]
    page.add_highlight_annot(page.search_for("nobody")[0]).set_info(content="by MuPDF", title="Eve")
    page.add_freetext_annot(fitz.Rect(60, 500, 200, 540), "free text")
    page.add_circle_annot(fitz.Rect(300, 500, 340, 540))
    page.add_polyline_annot([(400, 500), (420, 540), (440, 500)])
    page.add_text_annot((500, 500), "a note")
    doc.save(path)
    listed = telchar("annotations", path)
    second = listed.split("page 2")[1]
    for text in ("Highlight", "by Eve", "by MuPDF", "free text", "Circle", "PolyLine", "a note"):
        assert text in second, (text, second)
    print("telchar check of the file that MuPDF changed:", telchar("check", path, ok=(0, 1)).strip() or "clean")


def main():
    read()
    look()
    listed = telchar("annotations", REVIEWED)
    assert "Text [35 737 55 757], by Grace, answers number 1" in listed, listed
    assert "state Accepted" in listed
    with tempfile.TemporaryDirectory() as folder:
        added_by_others(folder)
    print("annotations ok")


main()
