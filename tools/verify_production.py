"""Independent check of the production example (development tool only): colours
and inks of an NChannel space and the colour table with MuPDF, colours also
with PDFium if it is installed, dictionaries with pypdf, and the profile with
LittleCMS (Pillow).

usage: python -I tools/verify_production.py [<page rendered by another engine>]
"""
import hashlib
import io
import sys

import pymupdf
import pypdf
from PIL import Image, ImageCms
from pymupdf import mupdf

PATH = "examples/output/production.pdf"
SEPARATED = "examples/output/preseparated.pdf"
WIDTH, HEIGHT = 320, 340
ORANGE = "Telchar Orange"


def colours(image, engine):
    """The first column is painted in the NChannel space, the second in
    DeviceCMYK with the values that its tint transformation shall give, and
    the third in the Separation space of the spot colour alone."""
    scale = image.width / WIDTH

    def look(x, y):
        return image.getpixel((int(x * scale), int((HEIGHT - y) * scale)))

    rows = [[look(x, 285 - 40 * row) for x in (90, 160)] for row in range(4)]
    for left, right in rows:
        assert max(abs(a - b) for a, b in zip(left, right)) <= 1, (engine, rows)
    assert len({left for left, _ in rows}) == 4, (engine, rows)
    assert max(abs(a - b) for a, b in zip(look(230, 245), rows[1][0])) <= 1, (engine, "spot colour")
    # The table: red grows and green falls by 5 per field; sRGB. The Windows
    # engine is less exact with profiles.
    tolerance = 3 if engine in ("MuPDF", "PDFium") else 16
    for i in range(0, 50, 7):
        want, got = (5 * i, 255 - 5 * i, 128), look(62 + 4 * i, 115)
        assert max(abs(a - b) for a, b in zip(want, got)) <= tolerance, (engine, want, got)


def inks():
    """What MuPDF puts on each plate: the colourants of the NChannel space
    themselves, not the result of its tint transformation."""
    with pymupdf.open(PATH) as doc:
        # MuPDF composites in the space of the output intent, here RGB, which
        # has no plates. The pages are the same without it.
        doc.xref_set_key(doc.pdf_catalog(), "OutputIntents", "null")
        data = doc.tobytes()
    with pymupdf.open(stream=data) as doc:
        page = mupdf.fz_load_page(doc.this, 0)
        spots = mupdf.fz_page_separations(page)
        names = [mupdf.fz_separation_name(spots, i) for i in range(mupdf.fz_count_separations(spots))]
        assert ORANGE in names, names
        for i in range(len(names)):
            mupdf.fz_set_separation_behavior(spots, i, mupdf.FZ_SEPARATION_SPOT)
        area = mupdf.fz_make_irect(0, 0, WIDTH, HEIGHT)
        pixmap = mupdf.fz_new_pixmap_with_bbox(mupdf.fz_device_cmyk(), area, spots, 0)
        mupdf.fz_clear_pixmap(pixmap)
        device = mupdf.fz_new_draw_device(mupdf.FzMatrix(), pixmap)
        mupdf.fz_run_page(page, device, mupdf.FzMatrix(), mupdf.FzCookie())
        mupdf.fz_close_device(device)
        parts, stride = mupdf.fz_pixmap_components(pixmap), mupdf.fz_pixmap_stride(pixmap)
        spot = [n for n in names if n not in ("Cyan", "Magenta", "Yellow", "Black")].index(ORANGE) + 4

        def ink(x, y, part):
            return mupdf.fz_samples_get(pixmap, (HEIGHT - y) * stride + x * parts + part) / 255

        for row, (cyan, orange) in enumerate([(0.6, 0), (0, 1), (0.6, 1), (0.2, 0.5)]):
            y = 285 - 40 * row
            found = [ink(90, y, part) for part in (0, 1, 2, 3, spot)]
            wanted = [cyan, 0, 0, 0, orange]
            assert all(abs(a - b) < 0.01 for a, b in zip(found, wanted)), (found, wanted)
            # The same colour without the spot colour.
            found = [ink(160, y, part) for part in (0, 1, 2, 3, spot)]
            wanted = [cyan, orange / 2, orange, 0, 0]
            assert all(abs(a - b) < 0.01 for a, b in zip(found, wanted)), (found, wanted)


def check_space(space):
    """Table 70 to 72."""
    space = space.get_object()
    assert space[0] == "/DeviceN" and list(space[1]) == ["/Cyan", "/Telchar Orange"], space[1]
    attributes = space[4].get_object()
    assert attributes["/Subtype"] == "/NChannel"
    (key, colorant), = attributes["/Colorants"].items()
    colorant = colorant.get_object()
    assert colorant[0] == "/Separation" and colorant[1] == key == "/Telchar Orange"
    assert list(attributes["/Process"]["/Components"]) == ["/Cyan", "/Magenta", "/Yellow", "/Black"]
    assert attributes["/Process"]["/ColorSpace"] == "/DeviceCMYK"
    assert set(space[1]) <= set(attributes["/MixingHints"]["/PrintingOrder"])


def dictionaries():
    reader = pypdf.PdfReader(PATH)
    page = reader.pages[0]
    spaces = [s.get_object() for s in page["/Resources"]["/ColorSpace"].values()]
    check_space(next(s for s in spaces if s[0] == "/DeviceN"))
    indexed = next(s for s in spaces if s[0] == "/Indexed")
    assert len(indexed[3].get_object().get_data()) == 3 * (indexed[2] + 1) == 768
    profile = indexed[1].get_object()[1].get_object()
    assert (profile["/N"], profile["/Alternate"]) == (3, "/DeviceRGB")
    metadata = profile["/Metadata"].get_object()
    assert (metadata["/Type"], metadata["/Subtype"]) == ("/Metadata", "/XML")
    assert b"application/vnd.iccprofile" in metadata.get_data()

    intent = reader.trailer["/Root"]["/OutputIntents"][0].get_object()
    data = intent["/DestOutputProfile"].get_object().get_data()
    reference = intent["/DestOutputProfileRef"]
    assert bytes(reference["/CheckSum"].original_bytes) == hashlib.md5(data).digest()
    assert bytes(reference["/ICCVersion"].original_bytes) == data[8:12]
    assert bytes(reference["/ProfileCS"].original_bytes) == data[16:20]
    name = ImageCms.getProfileDescription(ImageCms.ImageCmsProfile(io.BytesIO(data))).strip()
    assert reference["/ProfileName"] == name, name
    url, = reference["/URLs"]
    assert url["/FS"] == "/URL" and url["/F"].startswith("https://")
    hints = intent["/MixingHints"]
    assert "/DotGain" not in hints and set(hints["/Solidities"]) <= set(hints["/PrintingOrder"])
    assert "/Trapped" not in (reader.trailer.get("/Info") or {})
    assert b"<pdf:Trapped>False</pdf:Trapped>" in reader.trailer["/Root"]["/Metadata"].get_object().get_data()

    trim, marks = page.trimbox, [a.get_object() for a in page["/Annots"]]
    assert [a["/MN"] for a in marks] == ["/CutMark"] * 4 + ["/ColorBar"]
    for mark in marks:
        assert mark["/F"] == 68
        left, bottom, right, top = mark["/Rect"]
        assert right <= trim.left or left >= trim.right or top <= trim.bottom or bottom >= trim.top
    states = marks[-1]["/AP"]["/N"]
    assert marks[-1]["/AS"] == "/Default" and set(states) == {"/Default", "/Solid"}
    for state in states.values():
        form = state.get_object()
        assert form["/MarkStyle"].startswith("Colour bar")
        assert [k for k, v in form["/Colorants"].items() if v.get_object()[1] == k] == ["/Telchar Orange"]
    # The state that is designated is shown: four fields, not two.
    with pymupdf.open(PATH) as doc:
        bar = doc[0].get_pixmap()
        assert len({bar.pixel(130 + 20 * i, HEIGHT - 15) for i in range(4)}) == 4


def separated():
    reader = pypdf.PdfReader(SEPARATED)
    assert reader.pdf_header == "%PDF-1.7" and reader.trailer["/Info"]["/Trapped"] == "/Unknown"
    infos = [page["/SeparationInfo"] for page in reader.pages]
    ids = [page.indirect_reference.idnum for page in reader.pages]
    for info in infos:
        assert [p.idnum for p in info["/Pages"].get_object()] == ids
        assert info["/ColorSpace"].get_object()[1] == info["/DeviceColorant"]
    assert [i["/DeviceColorant"] for i in infos] == ["/Cyan", "/Telchar Orange"]


if __name__ == "__main__":
    with pymupdf.open(PATH) as document:
        pixels = document[0].get_pixmap()
    colours(Image.frombytes("RGB", (pixels.width, pixels.height), pixels.samples), "MuPDF")
    try:
        import pypdfium2
    except ImportError:
        print("PDFium is not installed")
    else:
        colours(pypdfium2.PdfDocument(PATH)[0].render(scale=1).to_pil().convert("RGB"), "PDFium")
    if len(sys.argv) > 1:
        colours(Image.open(sys.argv[1]).convert("RGB"), "the other engine")
    inks()
    dictionaries()
    separated()
    print("colours, inks, marks, output intent and separations are as expected")
