"""Independent check of the PDF/X-4 example (development tool only).

No free validator for PDF/X-4 is known, and veraPDF has no profile for it.
This program therefore reads the facts with pypdf and the pixels with MuPDF,
LittleCMS and PDFium (if it is installed), and gives copies with faults, made
by pypdf, to `telchar pdfx`. It does not prove conformance to ISO 15930-7.

usage: cargo build -p telchar-cli
       python -I tools/verify_pdfx.py [<file that names PDF/X-4>...]

Files on the command line, such as those of the Ghent Workgroup and of the
Altona Test Suite, shall have no messages; list them with `--show` in front to
see their messages instead.
"""
import io
import os
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

import pymupdf
import pypdf
from pymupdf import mupdf
from PIL import Image, ImageCms
from pypdf.generic import (ArrayObject, DecodedStreamObject, DictionaryObject, FloatObject, NameObject, NumberObject,
                           TextStringObject)

PATH = "examples/output/pdfx4.pdf"
TOOL = os.path.abspath("target/debug/telchar" + (".exe" if os.name == "nt" else ""))
RDF = "{http://www.w3.org/1999/02/22-rdf-syntax-ns#}"
HEIGHT = 240


def messages(path):
    run = subprocess.run([TOOL, "pdfx", path], capture_output=True, timeout=600)
    lines = run.stdout.decode("utf-8").splitlines()
    assert run.stderr == b"" and run.returncode in (0, 1), run
    return [] if lines[0] == "no problems found" else lines


def facts():
    data = open(PATH, "rb").read()
    assert data.startswith(b"%PDF-1.6"), data[:8]
    reader = pypdf.PdfReader(io.BytesIO(data))
    root = reader.trailer["/Root"]
    assert "/Encrypt" not in reader.trailer

    xmp = root["/Metadata"].get_data().decode("utf-8")
    assert data.count(xmp.encode("utf-8")) == 1, "the metadata shall not be compressed"
    found = {}
    for description in ET.fromstring(xmp).iter(RDF + "Description"):
        for element in description:
            found[element.tag.split("}")[-1]] = ("".join(element.itertext()).strip(), element.tag)
    version = found["GTS_PDFXVersion"]
    assert version == ("PDF/X-4", "{http://www.npes.org/pdfx/ns/id/}GTS_PDFXVersion"), version
    assert found["Trapped"][0] == "False" and reader.trailer["/Info"]["/Trapped"] == "/False"
    assert found["title"][0] == "A card for print production"
    for name in ("CreateDate", "ModifyDate", "MetadataDate", "VersionID", "RenditionClass"):
        assert found[name][0], name
    identifier = found["DocumentID"][0]
    assert re.fullmatch(r"uuid:[0-9a-f]{8}-[0-9a-f]{4}-8[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", identifier)

    intents = root["/OutputIntents"]
    assert len(intents) == 1 and intents[0].get_object()["/S"] == "/GTS_PDFX"
    profile = intents[0].get_object()["/DestOutputProfile"].get_object()
    header = profile.get_data()
    assert (header[12:16], header[16:20], profile["/N"]) == (b"prtr", b"CMYK", 4)

    page = reader.pages[0]
    media, bleed, trim = ([float(v) for v in page[k]] for k in ("/MediaBox", "/BleedBox", "/TrimBox"))
    assert "/ArtBox" not in page
    for outer, inner in ((media, bleed), (bleed, trim)):
        assert all(a < b for a, b in zip(outer[:2], inner)) and all(a > b for a, b in zip(outer[2:], inner[2:]))
    marks = [a.get_object() for a in page["/Annots"]]
    assert len(marks) == 8 and all(m["/Subtype"] == "/PrinterMark" for m in marks)
    for mark in marks:
        x1, y1, x2, y2 = (float(v) for v in mark["/Rect"])
        assert x2 <= bleed[0] or x1 >= bleed[2] or y2 <= bleed[1] or y1 >= bleed[3], "a mark is in the bleed"
    for font in page["/Resources"]["/Font"].values():
        assert "/FontFile2" in font.get_object()["/DescendantFonts"][0].get_object()["/FontDescriptor"]
    return header


def pixels(header):
    """Solid inks look as LittleCMS says that they look with the profile of
    the output intent, in engines that use it."""
    cmyk = ImageCms.ImageCmsProfile(io.BytesIO(header))
    convert = ImageCms.buildTransform(cmyk, ImageCms.createProfile("sRGB"), "CMYK", "RGB",
                                      ImageCms.Intent.RELATIVE_COLORIMETRIC, flags=ImageCms.Flags.BLACKPOINTCOMPENSATION)
    ink = Image.new("CMYK", (1, 1), (0, 255, 0, 0))
    magenta = ImageCms.applyTransform(ink, convert).getpixel((0, 0))

    with pymupdf.open(PATH) as doc:
        pix = doc[0].get_pixmap(dpi=144)
        mupdf = Image.frombytes("RGB", (pix.width, pix.height), pix.samples)
        text = doc[0].get_text()
        assert "Ready for the press" in text, text
    images = {"MuPDF": mupdf}
    try:
        import pypdfium2
        images["PDFium"] = pypdfium2.PdfDocument(PATH)[0].render(scale=2).to_pil().convert("RGB")
    except ImportError:
        print("PDFium is not installed")
    for engine, image in images.items():
        def look(x, y):
            return image.getpixel((int(2 * x), int(2 * (HEIGHT - y))))
        got = look(60, 160)
        if engine == "MuPDF":
            assert max(abs(a - b) for a, b in zip(got, magenta)) <= 12, (engine, got, magenta)
        assert got[0] > got[2] > got[1], (engine, got)
        orange, both, paper = look(130, 155), look(90, 130), look(10, 120)
        assert orange[0] > orange[1] > orange[2], (engine, orange)
        assert sum(both) < sum(got) and sum(both) < sum(orange), (engine, "multiply", both)
        assert paper == (255, 255, 255), (engine, paper)
        # The bleed is painted, and the marks are outside of it.
        assert look(30, 120) != paper and look(28, 200) != paper, (engine, "bleed")
        assert min(look(34, 15)) < 200 or min(look(33.75, 15)) < 200, (engine, "cut mark", look(34, 15))


def below_text(data):
    """The mean of cyan on its plate where the text is solid black."""
    with pymupdf.open(stream=data) as doc:
        # MuPDF would convert from the output intent to a CMYK of its own.
        doc.xref_set_key(doc.pdf_catalog(), "OutputIntents", "null")
        data = doc.tobytes()
    with pymupdf.open(stream=data) as doc:
        page, scale = mupdf.fz_load_page(doc.this, 0), 4
        spots = mupdf.fz_page_separations(page)
        for i in range(mupdf.fz_count_separations(spots)):
            mupdf.fz_set_separation_behavior(spots, i, mupdf.FZ_SEPARATION_SPOT)
        area = mupdf.fz_make_irect(50 * scale, (HEIGHT - 75) * scale, 200 * scale, (HEIGHT - 50) * scale)
        pixmap = mupdf.fz_new_pixmap_with_bbox(mupdf.fz_device_cmyk(), area, spots, 0)
        mupdf.fz_clear_pixmap(pixmap)
        matrix = mupdf.fz_scale(scale, scale)
        device = mupdf.fz_new_draw_device(matrix, pixmap)
        mupdf.fz_run_page(page, device, mupdf.FzMatrix(), mupdf.FzCookie())
        mupdf.fz_close_device(device)
        parts, count = mupdf.fz_pixmap_components(pixmap), 150 * scale * 25 * scale
        samples = bytes(mupdf.fz_samples_get(pixmap, i) for i in range(count * parts))
    cyan = [samples[i] for i in range(0, len(samples), parts) if samples[i + 3] == 255]
    assert len(cyan) > 1000, len(cyan)
    return sum(cyan) / len(cyan)


def overprinting():
    """Black text keeps the background, and not without overprinting."""
    writer = pypdf.PdfWriter(clone_from=PATH)
    states = [s.get_object() for s in writer.pages[0]["/Resources"]["/ExtGState"].values()]
    state, = [s for s in states if "/OPM" in s]
    assert state["/op"] == True and state["/OPM"] == 1, state  # noqa: E712 (an object of pypdf)
    with_it = below_text(open(PATH, "rb").read())
    state[NameObject("/OPM")] = NumberObject(0)
    copy = io.BytesIO()
    writer.write(copy)
    without = below_text(copy.getvalue())
    assert with_it > 30 and without < 1, (with_it, without)


def stream(entries, data):
    result = DecodedStreamObject()
    result.set_data(data)
    result.update({NameObject(k): v for k, v in entries.items()})
    return result


def faults():
    """Copies of the example with one fault each, and what shall be found."""
    name, number, text = NameObject, NumberObject, TextStringObject

    def paint(writer, page, operators, resources=()):
        for category, key, value in resources:
            own = page["/Resources"].setdefault(name(category), DictionaryObject()).get_object()
            own[name(key)] = value
        contents = page["/Contents"]
        contents = list(contents) if isinstance(contents.get_object(), ArrayObject) else [page.raw_get("/Contents")]
        page[name("/Contents")] = ArrayObject([*contents, writer._add_object(stream({}, operators))])

    def rgb(writer, root, page):
        paint(writer, page, b"1 0 0 rg 0 0 9 9 re f")

    def rgb_in_form(writer, root, page):
        form = stream({"/Type": name("/XObject"), "/Subtype": name("/Form"),
                       "/BBox": ArrayObject([number(v) for v in (0, 0, 9, 9)])}, b"0 0 1 RG 0 0 9 9 re S")
        paint(writer, page, b"/Bad Do", [("/XObject", "/Bad", writer._add_object(form))])

    def font(writer, root, page):
        helvetica = DictionaryObject({name("/Type"): name("/Font"), name("/Subtype"): name("/Type1"),
                                      name("/BaseFont"): name("/Helvetica")})
        paint(writer, page, b"BT /Bad 9 Tf (x) Tj ET", [("/Font", "/Bad", helvetica)])

    def transfer(writer, root, page):
        state = DictionaryObject({name("/TR"): name("/Identity")})
        paint(writer, page, b"/Bad gs", [("/ExtGState", "/Bad", state)])

    def trim(writer, root, page):
        del page["/TrimBox"]

    def art(writer, root, page):
        page[name("/ArtBox")] = page["/TrimBox"]

    def large(writer, root, page):
        page[name("/TrimBox")] = ArrayObject([FloatObject(v) for v in (24, 34, 286, 206)])

    def intent(writer, root, page):
        del root["/OutputIntents"]

    def external(writer, root, page):
        del root["/OutputIntents"][0].get_object()["/DestOutputProfile"]

    def title(writer, root, page):
        writer._info.get_object()[name("/Title")] = text("Another title")

    def version(writer, root, page):
        old = root["/Metadata"].get_data()
        assert old.count(b">PDF/X-4<") == 1
        new = stream({"/Type": name("/Metadata"), "/Subtype": name("/XML")}, old.replace(b">PDF/X-4<", b">PDF/X-3<"))
        root[name("/Metadata")] = writer._add_object(new)

    def script(writer, root, page):
        writer.add_js("app.beep()")

    def note(writer, root, page):
        rect = ArrayObject([number(v) for v in (50, 50, 60, 60)])
        page["/Annots"].append(DictionaryObject({name("/Type"): name("/Annot"), name("/Subtype"): name("/Square"),
                                                 name("/Rect"): rect}))

    def attached(writer, root, page):
        writer.add_attachment("a.txt", b"text")

    return [(lambda writer, root, page: None, None), (rgb, "a path uses DeviceRGB"), (rgb_in_form, "a path uses DeviceRGB"),
            (font, "Helvetica shall be embedded"), (transfer, "transfer functions"),
            (trim, "shall have a TrimBox"), (art, "both TrimBox and ArtBox"), (large, "beyond its BleedBox"),
            (intent, "but has 0"), (external, "shall be embedded"), (title, "Title is"),
            (version, 'is "PDF/X-3"'), (script, "JavaScript"), (note, "outside of the TrimBox"),
            (attached, "embedded file")]


def copies():
    cases = faults()
    with tempfile.TemporaryDirectory() as folder:
        for index, (change, expected) in enumerate(cases):
            writer = pypdf.PdfWriter(clone_from=PATH)
            change(writer, writer._root_object, writer.pages[0])
            path = os.path.join(folder, f"{index}.pdf")
            writer.write(path)
            found = messages(path)
            if expected is None:
                assert not found, found
            else:
                assert len(found) == 1 and expected in found[0], (change.__name__, expected, found)
    return len(cases) - 1


def main():
    arguments = sys.argv[1:]
    show = arguments[:1] == ["--show"]
    for path in arguments[show:]:
        found = messages(path)
        assert show or not found, (path, found)
        print(f"{path}: {len(found)} messages", *found, sep="\n    ")
    if arguments:
        return
    assert messages(PATH) == []
    pixels(facts())
    overprinting()
    print(f"pdfx ok: metadata, profile, boxes, fonts, pixels, overprinting, and {copies()} copies with faults")


if __name__ == "__main__":
    main()
