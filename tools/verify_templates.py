"""Checks the examples templates.pdf and templates-filled.pdf with other
programs (development tool): fields on templates, and pages made from them.

Run from the repository root: python -I tools/verify_templates.py
"""
import subprocess
import sys

import fitz
import pypdfium2
from pypdf import PdfReader

PLAIN, FILLED = (f"examples/output/{name}.pdf" for name in ("templates", "templates-filled"))
failed = False


def check(name, ok):
    global failed
    failed |= not ok
    print("ok  " if ok else "FAIL", name)


def same(a, b):
    return a.raw_get("/Contents") == b.raw_get("/Contents") and a["/MediaBox"] == b["/MediaBox"]


plain, filled = PdfReader(PLAIN, strict=True), PdfReader(FILLED, strict=True)
templates = plain.trailer["/Root"]["/Names"]["/Templates"]["/Names"]
template = templates[1].get_object()
check("pypdf finds the template", templates[0] == "Item" and template["/Type"] == "/Template")
widgets = [a.get_object() for a in template["/Annots"]]
check("  with three widgets", [w["/Subtype"] for w in widgets] == ["/Widget"] * 3)
roots = {r.idnum for r in plain.trailer["/Root"]["/AcroForm"]["/Fields"]}
check("  that are not in the form", all(w.raw_get("/Parent").idnum not in roots for w in widgets))
check("the document has one page with four fields",
      len(plain.pages) == 1 and set(plain.get_fields()) == {"item", "item.article", "item.color", "item.gift", "customer"})

check("the new document has three pages", len(filled.pages) == 3)
second, third = filled.pages[1], filled.pages[2]
check("the second one is the template", same(second, filled.trailer["/Root"]["/Names"]["/Templates"]["/Names"][1].get_object())
      and second["/TemplateInstantiated"] == "/Item")
values = {name: field.get("/V") for name, field in filled.get_fields().items() if "/FT" in field}
expected = {
    "item.article": "Pencil", "item.color": "Red", "item.gift": "/Off", "customer": "Erika Mustermann",
    "P2_Item.item.article": "Notebook", "P2_Item.item.color": "Green", "P2_Item.item.gift": "/Yes",
    "P3_Item.item.article": "Ruler", "P3_Item.item.color": "Blue", "P3_Item.item.gift": "/Yes",
}
check("pypdf finds the values of the form data", values == expected)
customer = [f.get_object() for f in filled.trailer["/Root"]["/AcroForm"]["/Fields"] if f.get_object()["/T"] == "customer"]
places = [k.get_object()["/P"] for k in customer[0]["/Kids"]]
check("the customer has a widget on two pages", len(customer) == 1 and places == [filled.pages[0], third])

doc = fitz.open(FILLED)
shown = [{w.field_name: w.field_value for w in page.widgets()} for page in doc]
check("MuPDF finds the fields of each page", [len(s) for s in shown] == [4, 3, 4])
check("  with their values", {k: v for s in shown for k, v in s.items()} == {k: v.strip("/") for k, v in expected.items()})
text = [page.get_text() for page in doc]
check("  and shows them", "Notebook" in text[1] and "Ruler" in text[2] and "Erika Mustermann" in text[2])
pixels = doc[2].get_pixmap()
check("  and the strip of the other document", pixels.pixel(10, pixels.height - 10) == (242, 229, 178))
pdfium = pypdfium2.PdfDocument(FILLED)
pdfium.init_forms()
text = [page.get_textpage().get_text_bounded() for page in pdfium]
check("PDFium opens it", len(pdfium) == 3 and "Another item" in text[1] and "Customer" in text[2])
for path in (PLAIN, FILLED):
    result = subprocess.run(["C:/Program Files/qpdf 12.2.0/bin/qpdf.exe", "--check", path], capture_output=True)
    check(f"qpdf finds no errors in {path}", result.returncode == 0)
sys.exit(failed)
