"""Independent check of borders, curves, own appearances, blending, visible
links and projection annotations (development tool only).

- pypdf reads the entries of `examples/output/annotation-options.pdf`;
- PDFium reads borders, the down and rollover appearances and the points;
- MuPDF reads border styles;
- MuPDF and PDFium render the page: borders are completely inside of their
  rectangles, curves are where `Path` says (evaluated here), and own icons,
  links and blend modes look as expected.

usage: python -I tools/verify_annotation_options.py [<page rendered by another engine>]

The optional image is the page in any resolution, for example from
`powershell -File tools/render_windows.ps1 examples/output/annotation-options.pdf <dir>`.
"""
import ctypes
import sys

import fitz
import pypdf
import pypdfium2 as pdfium
import pypdfium2.raw as raw
from PIL import Image

PATH = "examples/output/annotation-options.pdf"
BLUE, PALE, GREEN, WHITE = (26, 77, 179), (255, 247, 204), (26, 128, 51), (255, 255, 255)
SCALE = 4


def near(color, expected, tolerance=8):
    return all(abs(a - b) <= tolerance for a, b in zip(color, expected))


def numbers(array):
    return [float(v) for v in array]


def entries(annotations):
    styles = ["/S", "/D", "/B", "/I", "/U"]
    squares = [a for a in annotations if a["/Subtype"] == "/Square" and "/BS" in a]
    texts = [a for a in annotations if a["/Subtype"] == "/FreeText" and "/BS" in a]
    assert [a["/BS"]["/S"] for a in squares[:5]] == styles and [a["/BS"]["/S"] for a in texts] == styles
    assert numbers(squares[1]["/BS"]["/D"]) == [8, 2, 2, 2] and squares[1]["/BS"]["/W"] == 3
    rounded = [a for a in annotations if a["/Subtype"] in ("/Square", "/FreeText") and "/BS" not in a]
    assert [numbers(a["/Border"][:3]) for a in rounded] == [[15, 10, 3], [15, 15, 1]]
    assert numbers(rounded[1]["/Border"][3]) == [4, 2]
    kinds = {a["/Subtype"]: a for a in annotations if "/Path" in a}
    assert set(kinds) == {"/Polygon", "/PolyLine", "/Ink"}
    assert kinds["/Polygon"]["/IT"] == "/PolygonDimension" and "cm" in kinds["/Polygon"]["/Contents"]
    assert [len(s) for s in kinds["/Polygon"]["/Path"]] == [2, 6, 6, 6]
    icons = {a["/Subtype"]: a["/Name"] for a in annotations if "/Name" in a}
    assert icons == {"/Text": "/Lamp", "/FileAttachment": "/Data"}, icons
    assert [a["/BM"] for a in annotations if "/BM" in a] == ["/Multiply"]
    links = [a for a in annotations if a["/Subtype"] == "/Link"]
    assert [a.get("/H") for a in links] == ["/I", "/O", "/N", "/P", None]
    assert [sorted(a["/AP"]) for a in links] == [["/N"]] * 4 + [["/D", "/N"]]
    projection = next(a for a in annotations if a["/Subtype"] == "/Projection")
    assert "/AP" not in projection and projection["/Contents"] == "2 m"
    # Everything else has an appearance, and says that it has no border.
    for a in annotations:
        assert a["/Subtype"] == "/Projection" or "/N" in a["/AP"], a
        assert "/BS" in a or "/Border" in a, a
    return kinds


def pdfium_reads(page, annotations):
    """What PDFium says about borders, points and appearances."""
    for index, a in enumerate(annotations):
        annot = raw.FPDFPage_GetAnnot(page, index)
        if "/Border" in a:
            h, v, w = (ctypes.c_float() for _ in range(3))
            assert raw.FPDFAnnot_GetBorder(annot, h, v, w)
            assert [h.value, v.value, w.value] == numbers(a["/Border"][:3]), (a, h, v, w)
        content = {}
        for key, mode in (("/N", 0), ("/R", 1), ("/D", 2)):
            size = raw.FPDFAnnot_GetAP(annot, mode, None, 0)
            buffer = (ctypes.c_ushort * (size // 2))()
            raw.FPDFAnnot_GetAP(annot, mode, buffer, size)
            content[key] = bytes(buffer).decode("utf-16-le").rstrip("\0")
            if "/AP" in a and key in a["/AP"] and a["/AP"][key].get_data():
                assert content[key].strip() == a["/AP"][key].get_data().decode("latin-1").strip(), (index, key)
        if a["/Subtype"] in ("/Polygon", "/PolyLine"):
            assert raw.FPDFAnnot_GetVertices(annot, None, 0) == len(a["/Vertices"]) // 2 > len(a["/Path"])
        if a["/Subtype"] == "/Ink":
            assert raw.FPDFAnnot_GetInkListCount(annot) == 1
            assert raw.FPDFAnnot_GetInkListPath(annot, 0, None, 0) == len(a["/InkList"][0]) // 2
        raw.FPDFPage_CloseAnnot(annot)


def mupdf_reads():
    borders = [a.border for a in fitz.open(PATH)[0].annots() if a.type[1] == "Square"][:5]
    assert [b["style"] for b in borders] == ["S", "D", "B", "I", "U"], borders
    assert all(b["width"] == 3 for b in borders) and tuple(borders[1]["dashes"]) == (8, 2, 2, 2), borders


def on_path(path):
    """Points on the lines and curves of a path."""
    segments = [numbers(s) for s in path]
    at = tuple(segments[0])
    for s in segments[1:]:
        for i in range(21):
            t = i / 20
            if len(s) == 2:
                yield at[0] + (s[0] - at[0]) * t, at[1] + (s[1] - at[1]) * t
            else:
                weights = ((1 - t) ** 3, 3 * t * (1 - t) ** 2, 3 * t * t * (1 - t), t ** 3)
                points = (at, s[0:2], s[2:4], s[4:6])
                yield tuple(sum(w * p[axis] for w, p in zip(weights, points)) for axis in (0, 1))
        at = tuple(s[-2:])


def look(image, kinds, name, draws_links=True, draws_notes=True):
    scale = image.width / 595.276
    height = image.height / scale

    def color(x, y):
        return image.getpixel((min(int(x * scale), image.width - 1), min(int((height - y) * scale), image.height - 1)))

    def around(x, y, expected, tolerance=60):
        reach = range(-max(1, round(scale)), max(1, round(scale)) + 1)
        return any(near(color(x + i / scale, y + j / scale), expected, tolerance) for i in reach for j in reach)

    for i in range(5):
        x = 60 + 80 * i
        assert near(color(x + 35, 707), PALE), (name, i)
        assert near(color(x + 35, 691.5), BLUE, 60) or i == 1, (name, i)         # at the bottom
        assert near(color(x + 35, 723.5), PALE if i == 4 else BLUE, 60) or i == 1, (name, i)
        for point in ((x - 1.5, 707), (x + 71.5, 707), (x + 35, 688.5), (x + 35, 726.5)):
            assert near(color(*point), WHITE), (name, i, point, "outside of the rectangle")
    # Dashes of 8, 2 and 2 points with gaps of 2.
    dashes = {near(color(140 + d / 4, 691.5), BLUE, 60) for d in range(8, 260)}
    assert dashes == {True, False}, name
    # Light comes from the upper left.
    assert near(color(224.5, 707), WHITE, 25) and near(color(285.5, 707), (128, 128, 128), 25), name
    assert near(color(304.5, 707), (128, 128, 128), 25) and near(color(365.5, 707), (191, 191, 191), 25), name
    assert near(color(461, 724), WHITE) and near(color(461.5, 707), BLUE, 60), (name, "round corners")

    for kind, expected in (("/Polygon", BLUE), ("/PolyLine", GREEN), ("/Ink", (217, 26, 26))):
        missing = [p for p in on_path(kinds[kind]["/Path"]) if not around(*p, expected)]
        assert not missing, (name, kind, missing[:3])
    assert near(color(100, 530), PALE) and near(color(300, 550), WHITE), name

    if draws_notes:
        assert near(color(72, 436), (255, 204, 0)), (name, "own icon")
    assert near(color(195, 420), (128, 128, 128)) and near(color(305, 420), (51, 51, 51)), (name, "appearances")
    assert near(color(365, 430), (0, 255, 0)) and near(color(400, 430), (255, 255, 0)), (name, "blend mode")
    print(f"{name}: the entry BM is", "applied" if near(color(465, 430), (0, 255, 0)) else "ignored")
    if draws_links:
        assert around(100, 343.5, BLUE) and around(280, 357, WHITE), (name, "links")


def main():
    # It complains that it cannot draw projection annotations itself.
    fitz.TOOLS.mupdf_display_errors(False)
    annotations = [a.get_object() for a in pypdf.PdfReader(PATH).pages[0]["/Annots"]]
    assert pypdf.PdfReader(PATH).trailer["/Root"]["/OCProperties"]["/D"]["/ListMode"] == "/VisiblePages"
    kinds = entries(annotations)
    mupdf_reads()
    document = pdfium.PdfDocument(PATH)
    page = document[0]
    pdfium_reads(page.raw, annotations)
    look(page.render(scale=SCALE).to_pil().convert("RGB"), kinds, "PDFium")
    pixmap = fitz.open(PATH)[0].get_pixmap(matrix=fitz.Matrix(SCALE, SCALE))
    # MuPDF does not draw links.
    look(Image.frombytes("RGB", (pixmap.width, pixmap.height), pixmap.samples), kinds, "MuPDF", draws_links=False)
    if len(sys.argv) > 1:
        # The Windows PDF engine has an icon of its own for all notes.
        look(Image.open(sys.argv[1]).convert("RGB"), kinds, sys.argv[1], draws_notes=False)
    print("annotation options ok")


main()
