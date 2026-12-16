"""Checks examples/output/hybrid.pdf with other programs (development tool).

New programs find the hidden objects with the cross-reference stream. A
program that knows no such streams does not know the entry `XRefStm` either;
with another name for this entry the current programs behave in the same way.

Run from the repository root: python -I tools/verify_hybrid.py
"""
import io
import re
import subprocess
import sys
import tempfile

import fitz
import pypdfium2
from pypdf import PdfReader

PATH = "examples/output/hybrid.pdf"
HIDDEN = {"/StructTreeRoot", "/OCProperties", "/Requirements"}
failed = False


def check(name, ok):
    global failed
    failed |= not ok
    print("ok  " if ok else "FAIL", name)


def qpdf(data):
    with tempfile.NamedTemporaryFile(suffix=".pdf", delete=False) as file:
        file.write(data)
    result = subprocess.run(["C:/Program Files/qpdf 12.2.0/bin/qpdf.exe", "--check", file.name], capture_output=True)
    return result.returncode == 0


def table(data, at):
    """The entries of a cross-reference table, and its trailer."""
    entries = {}
    match = re.compile(rb"xref\n(\d+) (\d+)\n").match(data, at)
    first, count = int(match[1]), int(match[2])
    for i in range(count):
        line = data[match.end() + 20 * i:match.end() + 20 * i + 20]
        assert re.fullmatch(rb"\d{10} \d{5} [nf] \n", line)
        entries[first + i] = int(line[:10]) if line[17:18] == b"n" else None
    end = data.index(b"startxref", match.end())
    return entries, data[match.end() + 20 * count:end]


def pages(data):
    doc = fitz.open(stream=data, filetype="pdf")
    assert not doc.is_repaired
    return [(page.get_text(), page.get_pixmap().samples) for page in doc]


new = open(PATH, "rb").read()
old = new.replace(b"/XRefStm", b"/XRefOld")
last = int(re.search(rb"startxref\n(\d+)\n%%EOF\n$", new)[1])
update, trailer = table(new, last)
main, _ = table(new, int(re.search(rb"/Prev (\d+)", trailer)[1]))
check("the last table has no entries", update == {})
check("the main table has an entry for every number", sorted(main) == list(range(len(main))))
check("  and the right places", all(new.startswith(b"%d 0 obj" % n, at) for n, at in main.items() if at))
stream = int(re.search(rb"/XRefStm (\d+)", trailer)[1])
number = int(re.match(rb"(\d+) 0 obj", new[stream:])[1])
check("the cross-reference stream is a hidden object", main[number] is None)

full, reduced = PdfReader(io.BytesIO(new), strict=True), PdfReader(io.BytesIO(old))
root = full.trailer["/Root"]
hidden = {root.raw_get(key).idnum for key in HIDDEN if hasattr(root.raw_get(key), "idnum")}
check("the hidden objects are free in the main table", hidden and all(main[n] is None for n in hidden))
elements = root["/StructTreeRoot"]["/K"].get_object()
check("pypdf finds the structure", elements["/S"] == "/Document" and len(elements["/K"]) == 4)
check("  the layers and the requirements", len(root["/OCProperties"]["/OCGs"]) == len(root["/Requirements"]) == 1)
gone = [key for key in HIDDEN if reduced.trailer["/Root"][key] is None]
check("  and does not find the structure without the stream", "/StructTreeRoot" in gone)
check("pypdf reads the pages of both", [p.extract_text() for p in full.pages] == [p.extract_text() for p in reduced.pages])
check("qpdf finds no errors in either", qpdf(new) and qpdf(old))
check("MuPDF shows the same pages", pages(new) == pages(old) and "Old and new" in pages(old)[0][0])
renders = [[p.render().to_numpy().tobytes() for p in pypdfium2.PdfDocument(data)] for data in (new, old)]
check("PDFium shows the same pages", renders[0] == renders[1] and len(renders[0]) == 2)
sys.exit(failed)
