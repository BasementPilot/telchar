"""Independent check of the rich text example (development tool only).

pypdf and Python's XML parser read the strings, MuPDF and PDFium render the
appearances. Then the command line program fills in a field whose rich text,
style and fonts were replaced with pypdf.

usage: cargo build -p telchar-cli
       python -I tools/verify_rich_text.py
"""
import pathlib
import subprocess
import tempfile
import xml.etree.ElementTree as ElementTree

import fitz
import pypdfium2
from pypdf import PdfReader, PdfWriter
from pypdf.generic import DictionaryObject, NameObject, TextStringObject

OUT = pathlib.Path("examples/output")
TOOL = pathlib.Path("target/debug/telchar")
XHTML = "{http://www.w3.org/1999/xhtml}"
XFA = "{http://www.xfa.org/schema/xfa-data/1.0/}"
fitz.TOOLS.mupdf_display_errors(False)
fitz.TOOLS.mupdf_display_warnings(False)


def plain(xml):
    """The text without formats, from Python's XML parser."""
    body = ElementTree.fromstring(xml)
    assert body.tag == XHTML + "body" and body.get(XFA + "contentType") == "text/html"
    assert {e.tag.removeprefix(XHTML) for e in body.iter()} <= {"body", "p", "span", "sub", "sup", "br"}

    def text(e):
        out = "\t" if "xfa-tab-count" in e.get("style", "") else ""
        out += "\n" if e.tag == XHTML + "br" else ""
        inner = (e.text or "") + "".join(text(kid) + (kid.tail or "") for kid in e)
        return out + (inner.replace("\xa0", " ") if "xfa-spacerun:yes" in e.get("style", "") else inner)

    return "\n".join(text(p) for p in body)


def fields(reader):
    annotations = [a.get_object() for a in reader.pages[0]["/Annots"]]
    return {a["/T"]: a for a in annotations if a["/Subtype"] == "/Widget"}


def has_color(image, rect, test):
    """Whether a pixel of an area fits, at 2 pixels per point."""
    box = tuple(int(2 * v) for v in rect)
    return any(test(*p[:3]) for p in image.crop(box).convert("RGB").getdata())


def images(path):
    pix = fitz.open(path)[0].get_pixmap(matrix=fitz.Matrix(2, 2))
    yield "MuPDF", pix.pil_image() if hasattr(pix, "pil_image") else __import__("PIL.Image", fromlist=["x"]).frombytes(
        "RGB", (pix.width, pix.height), pix.samples
    )
    document = pypdfium2.PdfDocument(str(path))
    document.init_forms()
    yield "PDFium", document[0].render(scale=2, may_draw_forms=True).to_pil()


def check_files():
    for name, status in [("rich-text.pdf", "open"), ("rich-text-filled.pdf", "done")]:
        reader = PdfReader(OUT / name)
        for field in fields(reader).values():
            assert field["/Ff"] & 1 << 25 and "/DS" in field
            assert plain(field["/RV"]) == field["/V"], (plain(field["/RV"]), field["/V"])
        assert fields(reader)["status"]["/V"] == f"Status: {status}"
        for a in (a.get_object() for a in reader.pages[0]["/Annots"]):
            if a["/Subtype"] in ("/FreeText", "/Text"):
                assert plain(a["/RC"]) == a["/Contents"].replace("\r", "\n")
        page = fitz.open(OUT / name)[0]
        shown = {w.field_name: w.rect for w in page.widgets()}
        words = [w[4] for w in page.get_text("words", clip=shown["status"])]
        assert words == ["Status:", status], words
        for engine, image in images(OUT / name):
            letter = tuple(shown["letter"])
            assert has_color(image, letter, lambda r, g, b: r > 180 and g < 60 and b < 60), engine
            green = has_color(image, tuple(shown["status"]), lambda r, g, b: g > 100 and r < 60 and b < 60)
            assert green == (status == "done"), engine


def check_foreign_file(folder):
    """A form in the style of other programs: standard fonts, and the size
    after the name of the font."""
    writer = PdfWriter(clone_from=OUT / "rich-text.pdf")
    form = writer._root_object["/AcroForm"]
    fonts = form["/DR"]["/Font"]
    for key, font in [("/Helv", "/Helvetica"), ("/HeBo", "/Helvetica-Bold")]:
        fonts[NameObject(key)] = DictionaryObject(
            {
                NameObject("/Type"): NameObject("/Font"),
                NameObject("/Subtype"): NameObject("/Type1"),
                NameObject("/BaseFont"): NameObject(font),
                NameObject("/Encoding"): NameObject("/WinAnsiEncoding"),
            }
        )
    field = fields(writer)["status"]
    field[NameObject("/DA")] = TextStringObject("0 0 1 rg /Helv 0 Tf")
    field[NameObject("/DS")] = TextStringObject("font: bold Helvetica,sans-serif 14.0pt; text-align:center")
    field[NameObject("/RV")] = TextStringObject(
        '<body xmlns="http://www.w3.org/1999/xhtml"><p><b>Status:</b>\n <i>open</i></p></body>'
    )
    del field["/AP"]
    source, target = folder / "foreign.pdf", folder / "filled.pdf"
    writer.write(source)
    command = [TOOL, "fill", source, "status=closed now", "--output", target]
    subprocess.run(command, check=True, capture_output=True)
    page = fitz.open(target)[0]
    rect = next(w.rect for w in page.widgets() if w.field_name == "status")
    spans = [s for b in page.get_text("dict", clip=rect)["blocks"] for line in b["lines"] for s in line["spans"]]
    assert "".join(s["text"] for s in spans) == "closed now", spans
    assert {(s["font"], s["size"], s["color"]) for s in spans} == {("Helvetica-Bold", 14.0, 0x0000FF)}, spans
    middle = (spans[0]["bbox"][0] + spans[-1]["bbox"][2]) / 2
    assert abs(middle - (rect.x0 + rect.x1) / 2) < 1
    assert plain_value(fields(PdfReader(target))["status"]) == "closed now"
    subprocess.run([TOOL, "check", target], check=True, capture_output=True)


def plain_value(field):
    assert plain(field["/RV"]) == field["/V"]
    return field["/V"]


check_files()
with tempfile.TemporaryDirectory() as folder:
    check_foreign_file(pathlib.Path(folder))
print("rich text: ok")
