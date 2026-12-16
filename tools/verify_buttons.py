"""Independent check of the buttons example (development tool only).

MuPDF and PDFium render the page: the icons have the right place and size for
every arrangement and icon fit. pypdf exchanges the appearances, so that both
also show the looks for the cursor and for the pressed button. pdfminer and
pypdf read the form data. Then pypdf makes icons and form data of its own.

usage: cargo build -p telchar-cli
       python -I tools/verify_buttons.py [<page rendered by another engine>]

The page is a picture of examples/output/buttons.pdf, for example from
tools/render_windows.ps1.
"""
import io
import pathlib
import subprocess
import sys
import tempfile

import fitz
import numpy
import pypdfium2
from PIL import Image
from pypdf import PdfReader, PdfWriter
from pypdf.generic import NameObject

OUT = pathlib.Path("examples/output")
TOOL = pathlib.Path("target/debug/telchar")
ORANGE, GREEN, BLUE = (230, 128, 0), (0, 153, 51), (0, 51, 204)
HEIGHT = 595.276
fitz.TOOLS.mupdf_display_errors(False)
fitz.TOOLS.mupdf_display_warnings(False)


def images(data):
    pix = fitz.open(stream=data, filetype="pdf")[0].get_pixmap(matrix=fitz.Matrix(4, 4))
    yield "MuPDF", Image.frombytes("RGB", (pix.width, pix.height), pix.samples)
    document = pypdfium2.PdfDocument(data)
    document.init_forms()
    yield "PDFium", document[0].render(scale=4, may_draw_forms=True).to_pil().convert("RGB")


def extent(image, rect, color):
    """The box of a colour inside of a rectangle, in points from its corner."""
    scale = image.width / 419.528
    x0, y0, x1, y1 = rect
    box = [round(v * scale) for v in (x0, HEIGHT - y1, x1, HEIGHT - y0)]
    pixels = numpy.asarray(image.crop(box)).astype(int)
    ys, xs = numpy.nonzero((abs(pixels - color) < 40).all(axis=2))
    if len(xs) == 0:
        return None
    height = box[3] - box[1]
    return [v / scale for v in (xs.min(), height - 1 - ys.max(), xs.max() + 1, height - ys.min())]


def close(a, b, tolerance=0.6):
    return a is not None and all(abs(x - y) <= tolerance for x, y in zip(a, b))


def rect(i):
    x, y = 30 + 130 * (i % 3), 480 - 70 * (i // 3)
    return x, y, x + 110, y + 50


def check_arrangements(engine, image, color):
    # The space within the border is 108 x 48 points, the icon 2 : 1.
    assert extent(image, rect(0), color) is None, engine
    for i in (1, 6):
        assert close(extent(image, rect(i), color), (7, 1, 103, 49)), (engine, i, extent(image, rect(i), color))
    below, above, right, left = (extent(image, rect(i), color) for i in (2, 3, 4, 5))
    for box in (below, above, right, left):
        assert abs((box[2] - box[0]) / (box[3] - box[1]) - 2) < 0.05, (engine, box)
    # The caption gets its line, the icon the rest of the space.
    assert abs(below[3] - 49) < 0.6 and 10 < below[1] < 20 and abs(below[0] + below[2] - 110) < 1, (engine, below)
    assert abs(above[1] - 1) < 0.6 and 30 < above[3] < 40, (engine, above)
    assert abs(right[0] - 1) < 0.6 and 70 < right[2] < 88 and abs(right[1] + right[3] - 50) < 1, (engine, right)
    assert abs(left[2] - 109) < 0.6 and 22 < left[0] < 40, (engine, left)


def check_page(engine, image):
    check_arrangements(engine, image, ORANGE)
    # 20 x 10 points, in the corner.
    corner = extent(image, (160, 340, 270, 390), ORANGE)
    assert close(corner, (89, 39, 109, 49)), (engine, corner)


def exchanged(key):
    """The document, with the appearance `key` as the normal one."""
    writer = PdfWriter(clone_from=OUT / "buttons.pdf")
    for annotation in writer.pages[0]["/Annots"]:
        appearances = annotation.get_object()["/AP"]
        if key in appearances:
            appearances[NameObject("/N")] = appearances.raw_get(key)
    out = io.BytesIO()
    writer.write(out)
    return out.getvalue()


def check_looks():
    for key, color, background in (("/R", GREEN, (255, 230, 128)), ("/D", BLUE, (51, 128, 255))):
        data = exchanged(key)
        words = fitz.open(stream=data, filetype="pdf")[0].get_text().split()
        assert words.count("Wait") == (5 if key == "/D" else 0), words
        for engine, image in images(data):
            check_arrangements(engine, image, color)
            assert extent(image, (290, 350, 320, 380), background) is not None, engine


def fields(path):
    return PdfReader(path).get_fields()


def widget(reader, name):
    for annotation in reader.pages[0]["/Annots"]:
        if annotation.get_object().get("/T") == name:
            return annotation.get_object()


def check_dictionaries():
    reader = PdfReader(OUT / "buttons.pdf")
    group = reader.trailer["/Root"]["/AcroForm"]["/Fields"][0].get_object()
    codes = [kid.get_object()["/MK"].get("/TP", 0) for kid in group["/Kids"]]
    assert codes == [0, 1, 2, 3, 4, 5, 6], codes
    fit = widget(reader, "corner")["/MK"]["/IF"]
    assert fit["/SW"] == "/B" and fit["/A"] == [1, 1]
    action = widget(reader, "submit")["/A"]
    # IncludeNoValueFields and IncludeAppendSaves (Table 240).
    assert action["/Flags"] == 2 | 64 and action["/CharSet"] == "utf-16"
    assert action["/F"]["/FS"] == "/URL"


def check_form_data():
    data = (OUT / "buttons-data.fdf").read_bytes()
    with fitz.open(stream=data, filetype="pdf") as doc:
        root = int(data.split(b"/Root ")[1].split()[0])
        updates = int(doc.xref_get_key(root, "FDF/Differences")[1].split()[0])
        original = (OUT / "buttons.pdf").read_bytes()
        signed = original + doc.xref_stream(updates)
    assert fields(io.BytesIO(signed))["name"]["/V"] == "Zoë"

    result = OUT / "buttons-imported.pdf"
    found = fields(result)
    assert found["name"]["/V"] == "Zoë" and found["city"]["/V"] == "Linz"
    assert found["city"]["/Opt"] == ["Linz", "Graz"]
    reader = PdfReader(result)
    for name in ("submit", "empty"):
        mk = widget(reader, name)["/MK"]
        assert mk["/I"]["/Subtype"] == "/Form" and mk["/TP"] == 4, mk
    for engine, image in images(result.read_bytes()):
        check_page(engine, image)
        page = extent(image, (160, 250, 270, 300), BLUE)
        assert page and abs((page[2] - page[0]) / (page[3] - page[1]) - 2) < 0.05, (engine, page)
        assert abs(page[0] - 1) < 0.6, (engine, page)
        assert extent(image, (30, 270, 140, 300), ORANGE), engine


def check_other_icons(folder):
    """Form data in the style of other programs: a turned form as icon."""
    data = folder / "icon.fdf"
    data.write_bytes(
        b"%FDF-1.2\r1 0 obj<</FDF<</Fields[<</T(empty)/AP<</N 2 0 R>>/IF<</SW/A/S/A/A[.5 .5]/FB true>>>>]>>>>endobj\r"
        b"2 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 10 30]/Matrix[0 1 -1 0 0 0]/Resources<<>>/Length 33>>stream\r\n"
        b".9 .5 0 rg 0 0 10 30 re f        \r\nendstream endobj\rtrailer<</Root 1 0 R>>\r%%EOF\r"
    )
    output = folder / "icon.pdf"
    subprocess.run([TOOL, "import", OUT / "buttons.pdf", data, "--output", output], check=True, capture_output=True)
    subprocess.run([TOOL, "check", output], check=True, capture_output=True)
    for engine, image in images(output.read_bytes()):
        # It fills the height, over the border, next to the caption.
        box = extent(image, (160, 250, 270, 300), ORANGE)
        assert box and box[1] < 0.6 and box[3] > 49.4 and box[0] < 0.6 and 70 < box[2] < 90, (engine, box)


check_dictionaries()
for engine, image in images((OUT / "buttons.pdf").read_bytes()):
    check_page(engine, image)
if len(sys.argv) > 1:
    check_page(sys.argv[1], Image.open(sys.argv[1]).convert("RGB"))
check_looks()
check_form_data()
with tempfile.TemporaryDirectory() as folder:
    check_other_icons(pathlib.Path(folder))
print("buttons: ok")
