"""Independent check of the measure example with pypdf and MuPDF (development
tool only). The readers do not interpret measures, so the lengths, areas and
positions are calculated here again from the objects that pypdf reads, and
compared with the texts and with where MuPDF finds the drawing.

usage: python -I tools/verify_measure.py
"""
import math
import re

import fitz
from pypdf import PdfReader

FILE = "examples/output/measure.pdf"


def floats(values):
    return [float(v) for v in values]


def pairs(values):
    values = floats(values)
    assert len(values) % 2 == 0
    return list(zip(values[::2], values[1::2]))


def check_formats(formats):
    assert len(formats) > 0
    for item in formats:
        item = item.get_object()
        assert item["/Type"] == "/NumberFormat" and item["/U"] and float(item["/C"]) > 0


def number_in(text, unit):
    match = re.fullmatch(r"(-?[\d,]+(?:\.\d+)?) " + re.escape(unit), text)
    assert match, text
    return float(match[1].replace(",", ""))


def measured(annotation):
    """The value that an annotation shall show, calculated from its points."""
    measure = annotation["/Measure"]
    scale = float(measure["/X"][0]["/C"])
    if annotation["/Subtype"] == "/Line":
        (x1, y1), (x2, y2) = pairs(annotation["/L"])
        return math.hypot(x2 - x1, y2 - y1) * scale * float(measure["/D"][0]["/C"]), measure["/D"][0]["/U"]
    corners = pairs(annotation["/Vertices"])
    area = sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(corners, corners[1:] + corners[:1]))
    return abs(area) / 2 * scale**2 * float(measure["/A"][0]["/C"]), measure["/A"][0]["/U"]


reader = PdfReader(FILE)
shown = fitz.open(FILE)
plan, island = reader.pages

# The floor plan: dimension lines and the area.
expected = [12.0, 9.0, 7.25, 5.5, 12.0 * 5.5 + 7.25 * 3.5]
annotations = [a.get_object() for a in plan["/Annots"]]
assert len(annotations) == 5
for annotation, real in zip(annotations, expected):
    intent = {"/Line": "/LineDimension", "/Polygon": "/PolygonDimension"}[annotation["/Subtype"]]
    assert annotation["/IT"] == intent and annotation["/Measure"]["/Subtype"] == "/RL"
    value, unit = measured(annotation)
    assert abs(value - real) < 1e-6, (value, real)
    assert abs(number_in(annotation["/Contents"], unit) - real) <= 0.005, annotation["/Contents"]
page = shown[0]
kinds = [a.type[1] for a in page.annots()]
assert kinds == ["Line"] * 4 + ["Polygon"], kinds
for annotation in page.annots():
    if annotation.type[1] == "Line":
        assert annotation.info["content"] in annotation.get_text(), "the caption shows the length"

# The viewports of the plan and the diagram.
viewports = plan["/VP"]
assert [v["/Name"] for v in viewports] == ["Floor plan", "Temperature"]
for viewport in viewports:
    assert viewport["/Type"] == "/Viewport"
    measure = viewport["/Measure"]
    assert measure["/Type"] == "/Measure" and measure["/R"]
    for key in "XDA":
        check_formats(measure["/" + key])
    for key in "YTS":
        if "/" + key in measure:
            check_formats(measure["/" + key])
diagram = viewports[1]
assert "/Y" in diagram["/Measure"] and "/CYX" not in diagram["/Measure"]
box = floats(diagram["/BBox"])
assert abs((box[2] - box[0]) * float(diagram["/Measure"]["/X"][0]["/C"]) - 12) < 1e-6
assert abs((box[3] - box[1]) * float(diagram["/Measure"]["/Y"][0]["/C"]) - 30) < 1e-6

# The map: labels are where the positions say.
(viewport,) = island["/VP"]
measure = viewport["/Measure"]
assert measure["/Subtype"] == "/GEO" and measure["/GCS"]["/Type"] == "/GEOGCS" and measure["/GCS"]["/WKT"].startswith('GEOGCS["WGS 84"')
assert list(measure["/PDU"]) == ["/KM", "/SQKM", "/DEG"]
corners = dict(zip(pairs(measure["/LPTS"]), pairs(measure["/GPTS"])))
south, west = corners[(0.0, 0.0)]
north, east = corners[(1.0, 1.0)]
assert corners[(0.0, 1.0)] == (north, west) and corners[(1.0, 0.0)] == (south, east)
x0, y0, x1, y1 = floats(viewport["/BBox"])
data = viewport["/PtData"]
assert data["/Type"] == "/PtData" and data["/Subtype"] == "/Cloud"
assert list(data["/Names"]) == ["/LAT", "/LON", "/ALT", "/Place"]
page = shown[1]
height = page.rect.height
for latitude, longitude, _, name in data["/XPTS"]:
    x = x0 + (float(longitude) - west) / (east - west) * (x1 - x0)
    y = y0 + (float(latitude) - south) / (north - south) * (y1 - y0)
    (found,) = page.search_for(str(name))
    assert abs(found.x0 - (x + 6)) < 1.5, (name, found, x)
    assert found.y0 < height - y < found.y1, (name, found, y)
for word in ("54.42° N", "12.04° E"):
    (found,) = page.search_for(word)
    if "N" in word:
        y = y0 + (54.42 - south) / (north - south) * (y1 - y0)
        assert found.y0 < height - y < found.y1
    else:
        x = x0 + (12.04 - west) / (east - west) * (x1 - x0)
        assert found.x0 < x < found.x1

for page in shown:
    for block in page.get_text("dict")["blocks"]:
        for line in block.get("lines", []):
            assert all(sum(span["color"].to_bytes(3, "big")) < 400 for span in line["spans"]), "dark labels"

print("measure ok:", ", ".join(a["/Contents"] for a in annotations))
