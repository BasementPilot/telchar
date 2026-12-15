"""Independent check of the document parts example with pypdf and MuPDF
(development tool only). The readers know nothing about document parts, so
the rules of 14.12 are checked here on the objects that pypdf reads: the tree,
the pages of each part, names, metadata and files, the actions that go to
parts, and the requirements.

usage: python -I tools/verify_parts.py
"""
import re

import fitz
from pypdf import PdfReader

PATH = "examples/output/parts.pdf"
# Level, pages and some metadata of each part.
EXPECTED = [
    (0, None, {"/JobName": "Letters", "/Copies": 1}),
    (1, None, {"/Kind": "Index"}),
    (2, (0, 0), {}),
    (1, None, {"/Recipient": "Jane Example", "/Duplex": True}),
    (2, (1, 1), {}),
    (2, (2, 2), {}),
    (1, None, {"/Recipient": "Jörg Muster", "/Duplex": False}),
    (2, (3, 3), {}),
    (1, None, {"/Recipient": "名前 One", "/Duplex": True}),
    (2, (4, 4), {}),
    (2, (5, 6), {}),
]


def main():
    reader = PdfReader(PATH)
    catalog = reader.trailer["/Root"]
    pages = {p.indirect_reference.idnum: i for i, p in enumerate(reader.pages)}
    root_ref = catalog.raw_get("/DPartRoot")
    root = root_ref.get_object()
    assert (root["/Type"], root["/RecordLevel"]) == ("/DPartRoot", 1)
    assert list(root["/NodeNameList"]) == ["/Job", "/Letter", "/Section"]

    found, owners, names = [], {}, []

    def walk(ref, parent, level):
        part = ref.get_object()
        assert part["/Type"] == "/DPart" and part.raw_get("/Parent").idnum == parent.idnum
        span = None
        if "/Start" in part:
            assert "/DParts" not in part
            start = pages[part.raw_get("/Start").idnum]
            end = pages[part.raw_get("/End").idnum] if "/End" in part else start
            assert (end > start) == ("/End" in part)
            span = (start, end)
            for page in range(start, end + 1):
                assert page not in owners
                owners[page] = ref.idnum
        found.append((level, span, part.get("/DPM", {})))
        names.extend(f.get_object()["/UF"] for f in part.get("/AF", []))
        for group in part.get("/DParts", []):
            assert len(group) > 0
            for child in group:
                walk(child, ref, level + 1)

    walk(root.raw_get("/DPartRootNode"), root_ref, 0)
    assert len(found) == len(EXPECTED), found
    for (level, span, metadata), (expected_level, expected_span, entries) in zip(found, EXPECTED):
        assert (level, span) == (expected_level, expected_span), (level, span)
        for key, value in entries.items():
            actual = metadata[key]
            actual = actual.value if hasattr(actual, "value") else actual
            assert actual == value, (key, actual)
    assert found[3][2]["/Media"]["/Format"] == "A5" and float(found[3][2]["/Media"]["/Weight"]) == 90.5
    assert re.match(r"D:20260701090000", str(found[3][2]["/Posted"]))
    assert names == ["letter-1.xml", "letter-2.xml", "letter-3.xml"], names
    # Depth-first order is page order, and the pages know their parts.
    assert list(owners) == list(range(len(reader.pages)))
    for index, page in enumerate(reader.pages):
        assert page.raw_get("/DPart").idnum == owners[index]

    targets = []
    for annotation in reader.pages[0]["/Annots"]:
        action = annotation.get_object()["/A"]
        assert action["/S"] == "/GoToDp"
        targets.append(pages[action["/Dp"].raw_get("/Start").idnum])
    assert targets == [1, 3, 4], targets

    requirements = [(r["/S"], r.get("/V"), r["/Penalty"]) for r in catalog["/Requirements"]]
    assert requirements == [("/DPartInteract", "/2.0", 10), ("/Attachment", None, 0)], requirements

    doc = fitz.open(PATH)
    text = [page.get_text() for page in doc]
    for target, number in zip(targets, range(1, 4)):
        assert f"Letter {number}" in text[target] and "Page 1 of" in text[target]
    assert not fitz.TOOLS.mupdf_warnings()
    print("parts, metadata, files, actions and requirements are correct")


main()
