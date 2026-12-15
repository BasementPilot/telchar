"""Independent check of the print-control example (development tool only):
overprinting as separations, shapes and colours with MuPDF, the dictionaries
with pypdf, and functions of the dictionaries computed here.

usage: python -I tools/verify_print_control.py
       python -I tools/verify_print_control.py <CMYK profile> <file.pdf>

The second form compares a file that the example wrote with this profile with
the colours that LittleCMS (Pillow) computes for the rendering intents.
"""
import io
import sys

import pymupdf
import pypdf
from pymupdf import mupdf

PATH = "examples/output/print-control.pdf"


def separations(doc, number):
    """The inks of a page: cyan, magenta, yellow, black, then spot colours."""
    page = mupdf.fz_load_page(doc.this, number)
    spots = mupdf.fz_page_separations(page)
    count = mupdf.fz_count_separations(spots)
    for i in range(count):
        mupdf.fz_set_separation_behavior(spots, i, mupdf.FZ_SEPARATION_SPOT)
    area = mupdf.fz_make_irect(0, 0, 300, 300)
    pixmap = mupdf.fz_new_pixmap_with_bbox(mupdf.fz_device_cmyk(), area, spots, 0)
    mupdf.fz_clear_pixmap(pixmap)
    device = mupdf.fz_new_draw_device(mupdf.FzMatrix(), pixmap)
    mupdf.fz_run_page(page, device, mupdf.FzMatrix(), mupdf.FzCookie())
    mupdf.fz_close_device(device)
    parts, stride = mupdf.fz_pixmap_components(pixmap), mupdf.fz_pixmap_stride(pixmap)
    return lambda x, y: tuple(mupdf.fz_samples_get(pixmap, (300 - y) * stride + x * parts + k) > 127 for k in range(parts))


def overprinting(doc):
    """8.6.7: which inks are where two squares overlap."""
    ink = separations(doc, 0)
    found = [["".join(n for n, v in zip("CMYKS", ink(50 + 90 * i, y)) if v) for i in range(3)] for y in (240, 160, 80)]
    # Columns: no overprinting, mode 0, mode 1. With mode 0, a colour in
    # DeviceCMYK sets all process colours; with mode 1, only those that are
    # not 0. Spot colours are not touched by them, and do not touch them.
    assert found == [["M", "M", "CM"], ["S", "CS", "CS"], ["M", "MS", "MS"]], found


def drawings(doc):
    page = doc[1]
    pixmap = page.get_pixmap()

    def gray(x, y):
        return pixmap.pixel(x, 300 - y)[0]

    # The shape with v and y, and the one with c.
    shapes = [[gray(x + dx, y) for y in range(110, 190) for x in range(15, 140)] for dx in (0, 150)]
    assert shapes[0] == shapes[1] and 0 in shapes[0], "the shapes differ"
    # A function that its Range clips, and one with cubic interpolation, for
    # which linear interpolation between the samples is also accepted.
    for x in range(105, 275, 5):
        t = (x + 0.5 - 100) / 180
        low, rest = int(t * 4) / 4, t * 4 % 1
        linear = low ** 2 + rest * ((low + 0.25) ** 2 - low ** 2)
        assert abs(gray(x, 270) - 255 * max(0, 2 * t - 1)) <= 4, (x, gray(x, 270))
        assert min(abs(gray(x, 230) - 255 * v) for v in (linear, t * t)) <= 4, (x, gray(x, 230))
    words = page.get_text("words")
    assert [w[4] for w in words] == ["Operators", "have", "short", "forms"], words
    lines = [w[3] for w in words[:3]]
    assert abs(lines[1] - lines[0] - 20) < 0.1 and abs(lines[2] - lines[1] - 20) < 0.1, lines
    # The font of the graphics state, without the operator Tf after it.
    content = page.read_contents()
    assert content.count(b"/F1 14 Tf") == 1
    doc.update_stream(page.get_contents()[0], content.replace(b"/F1 14 Tf", b""))
    page = doc.reload_page(page)
    span = [b for b in page.get_text("dict")["blocks"] if "lines" in b][0]["lines"][0]["spans"][0]
    assert span["font"].startswith("Inter") and abs(span["size"] - 14) < 0.1, span


def reference(doc):
    """The proxy, its layer, and the page that it stands for."""
    def look(x, y):
        return round(doc[2].get_pixmap().pixel(x, y)[0] / 10)

    assert (look(150, 150), look(110, 150)) == (20, 0)
    doc.set_layer_ui_config(doc.layer_ui_configs()[0]["number"], 2)
    assert look(110, 150) == 20, "the layer inside of the form is off"

    reader = pypdf.PdfReader(PATH)
    form = reader.pages[2]["/Resources"]["/XObject"]
    form = next(iter(form.values())).get_object()["/Ref"]
    target = form["/F"]["/EF"]["/F"].get_object().get_data()
    read = pypdf.PdfReader(io.BytesIO(target))
    assert [bytes(a.original_bytes) for a in form["/ID"]] == [bytes(a.original_bytes) for a in read.trailer["/ID"]]
    page = pymupdf.open(stream=target)[int(form["/Page"])]
    assert page.get_pixmap().pixel(50, 50) == (0, 255, 0)


def dictionaries():
    reader = pypdf.PdfReader(PATH)
    states = reader.pages[1]["/Resources"]["/ExtGState"]
    state = next(iter(states.values())).get_object()
    halftone = state["/HT"].get_object()
    angles = {name: halftone[name].get_object()["/Angle"] for name in ("/Cyan", "/Magenta", "/Yellow", "/Black")}
    assert angles == {"/Cyan": 15, "/Magenta": 75, "/Yellow": 0, "/Black": 45}, angles
    assert halftone["/HalftoneType"] == 5
    assert all(halftone[n].get_object()["/TransferFunction"] == "/Identity" for n in ("/Default", "/Varnish"))
    assert state["/Font"][0].get_object()["/Type"] == "/Font" and state["/Font"][1] == 14
    assert state["/TR"] == "/Identity" and list(state["/HTO"]) == [0, 0]
    assert state["/BG"].get_object().get_data().split() == b"{ dup mul }".split()
    for pattern in reader.pages[1]["/Resources"]["/Pattern"].values():
        assert pattern.get_object()["/ExtGState"]["/RI"] == "/Perceptual"


def intents(profile, path):
    from PIL import Image, ImageCms

    page = pymupdf.open(path)[0].get_pixmap()
    colors = [(0, 0, 0, 0), (255, 0, 0, 0), (0, 255, 255, 0), (76.5, 51, 51, 25.5), (0, 0, 0, 255)]
    intent = ImageCms.Intent
    rows = [intent.PERCEPTUAL, intent.RELATIVE_COLORIMETRIC, intent.SATURATION, intent.ABSOLUTE_COLORIMETRIC]
    rows = [(i, 0) for i in rows] + [(intent.RELATIVE_COLORIMETRIC, ImageCms.Flags.BLACKPOINTCOMPENSATION)]
    srgb, found = ImageCms.createProfile("sRGB"), []
    for row, (mode, flags) in enumerate(rows):
        flags = int(flags) | int(ImageCms.Flags.NOOPTIMIZE)
        transform = ImageCms.buildTransform(profile, srgb, "CMYK", "RGB", mode, flags)
        for column, color in enumerate(colors):
            pixel = Image.new("CMYK", (1, 1), tuple(round(v) for v in color))
            want = ImageCms.applyTransform(pixel, transform).getpixel((0, 0))
            got = page.pixel(30 + 60 * column, 30 + 60 * row)
            assert all(abs(a - b) <= 3 for a, b in zip(want, got)), (mode, color, want, got)
            found.append(got)
    print(f"{len(found)} colours as expected, {len(set(found))} different ones")


if __name__ == "__main__":
    if len(sys.argv) == 3:
        intents(*sys.argv[1:])
    else:
        with pymupdf.open(PATH) as document:
            overprinting(document)
            drawings(document)
            reference(document)
        dictionaries()
        print("overprinting, operators, functions, halftones and the reference are as expected")
