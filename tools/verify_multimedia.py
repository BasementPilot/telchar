"""Independent check of the multimedia example with pypdf, MuPDF and PDFium
(development tool only). None of them plays media or shows 3D artwork, so the
files are extracted and decoded here, the references are followed as a viewer
would do it, and the posters are compared with a projection that is calculated
again with NumPy from the matrices in the file.

usage: python -I tools/verify_multimedia.py
"""
import hashlib
import io
import math
import struct
import wave

import fitz
import numpy as np
import pypdfium2 as pdfium
from pypdf import PdfReader
from pypdf.generic import ByteStringObject, IndirectObject, TextStringObject

FILE = "examples/output/multimedia.pdf"
BOX = (4.0, 2.0, 1.5)


def raw(value):
    """The bytes of a string object."""
    if isinstance(value, ByteStringObject):
        return bytes(value)
    assert isinstance(value, TextStringObject)
    return value.original_bytes


def names(tree):
    tree = tree.get_object()
    out = list(zip(tree.get("/Names", [])[::2], tree.get("/Names", [])[1::2]))
    for kid in tree.get("/Kids", []):
        out += names(kid)
    return out


def annotations(page, subtype):
    found = [(a, a.get_object()) for a in page["/Annots"]]
    return [(r, a) for r, a in found if a["/Subtype"] == subtype]


def wav(data):
    with wave.open(io.BytesIO(data)) as sound:
        assert (sound.getnchannels(), sound.getsampwidth(), sound.getframerate()) == (1, 1, 8000)
        samples = np.frombuffer(sound.readframes(sound.getnframes()), np.uint8).astype(float) - 128
    assert len(samples) == 8000
    for half, frequency in ((samples[:4000], 440), (samples[4000:], 660)):
        assert abs(np.argmax(np.abs(np.fft.rfft(half))) * 2 - frequency) <= 2


def u3d(data):
    """The file header block of ECMA-363."""
    kind, size, metadata, _, _, declaration, length, encoding = struct.unpack("<IIIIIIQI", data)
    assert kind == 0x00443355 and size == 24 and metadata == 0
    assert declaration == length == len(data) and encoding == 106


def segments(page, rect):
    """The blue and red lines that MuPDF finds in a rectangle."""
    out = {"blue": [], "red": []}
    for drawing in page.get_drawings():
        color = drawing.get("color")
        if not color or drawing["type"] != "s":
            continue
        for item in drawing["items"]:
            if item[0] == "l" and item[1] in rect and item[2] in rect:
                out["red" if color[0] > 0.5 else "blue"].append((tuple(item[1]), tuple(item[2])))
    return out


def project(view, rect, point):
    """13.6.5 and Table 316, with homogeneous matrices."""
    matrix = np.eye(4)
    matrix[:, :3] = np.array([float(v) for v in view["/C2W"]]).reshape(4, 3)
    x, y, z, _ = np.array([*point, 1.0]) @ np.linalg.inv(matrix)
    projection = view["/P"]
    width = float(rect[2]) - float(rect[0])
    if projection["/Subtype"] == "/P":
        assert projection["/PS"] == "/W"
        scale = width / 2 / math.tan(math.radians(float(projection["/FOV"])) / 2) / z
    else:
        scale = float(projection["/OS"])
    return (float(rect[0]) + float(rect[2])) / 2 + x * scale, (float(rect[1]) + float(rect[3])) / 2 + y * scale


def check_poster(page, annotation, view):
    """The twelve edges of the box shall be drawn where the view shows them."""
    rect = annotation["/Rect"]
    height = page.rect.height
    corners = [[BOX[a] if i >> a & 1 else 0.0 for a in range(3)] for i in range(8)]
    expected = []
    for i in range(8):
        for a in range(3):
            if not i >> a & 1:
                ends = [project(view, rect, corners[j]) for j in (i, i | 1 << a)]
                expected.append([(x, height - y) for x, y in ends])
    # MuPDF only lists drawings of the page, so the annotations are drawn into it.
    area = fitz.Rect(float(rect[0]), height - float(rect[3]), float(rect[2]), height - float(rect[1]))
    found = segments(page, area)["blue"]
    for ends in expected:
        # An edge along the line of sight is a point.
        if math.dist(*ends) < 0.01:
            continue
        near = [s for s in found if max(min(math.dist(p, q) for q in s) for p in ends) < 0.05]
        assert near, ends
    return len(expected)


reader = PdfReader(FILE)
drawn = fitz.open(FILE)
drawn.bake()
sound, artwork, rich = reader.pages
catalog = reader.trailer["/Root"]

# Renditions.
((player_ref, player),) = annotations(sound, "/Screen")
assert player["/P"].raw_get("/Type") == "/Page" and player["/T"] == "Player"
tree = names(catalog["/Names"]["/Renditions"])
assert [raw(k) for k, _ in tree] == sorted(raw(k) for k, _ in tree)
assert all(raw(k).startswith(b"\xfe\xff") and raw(k) == raw(v.get_object()["/N"]) for k, v in tree)
play = player["/A"]
assert play["/S"] == "/Rendition" and play["/OP"] == 0 and play.raw_get("/AN") == player_ref
clip = play["/R"]["/C"]
assert clip["/S"] == "/MCD" and clip["/CT"] == "audio/wav" and clip["/D"]["/Type"] == "/Filespec"
wav(clip["/D"]["/EF"]["/F"].get_data())
assert play["/R"]["/SP"]["/BE"]["/W"] == 2
operations = {a["/A"]["/OP"]: a["/A"] for _, a in annotations(sound, "/Link")}
assert sorted(operations) == [0, 1, 2, 3]
selector = operations[0]["/R"]
assert selector["/S"] == "/SR" and len(selector["/R"]) == 2
section = selector["/R"][0].get_object()["/C"]
assert section["/S"] == "/MCS" and section["/BE"]["/B"]["/T"]["/V"] == 0.5
assert section["/D"]["/D"]["/F"] == "tones.wav" and section["/D"]["/S"] == "/MCD"
assert player["/AA"]["/PC"]["/OP"] == 1

# 3D artwork.
((model_ref, model),) = annotations(artwork, "/3D")
stream = model["/3DD"]
u3d(stream.get_data())
views = [v.get_object() for v in stream["/VA"]]
assert [v["/XN"] for v in views] == ["Corner", "Front", "Cut"]
edges = check_poster(drawn[1], model, views[0])
for view in views:
    rotation = np.array([float(v) for v in view["/C2W"][:9]]).reshape(3, 3)
    assert np.allclose(rotation @ rotation.T, np.eye(3), atol=1e-4) and np.linalg.det(rotation) > 0
    # The centre of the box is in the middle of each view.
    x, y = project(view, [-50, -50, 50, 50], [v / 2 for v in BOX])
    assert abs(x) < 0.01 and abs(y) < 0.01
assert views[0]["/CO"] == 10.5 and views[2]["/SA"][0]["/O"].count(None) <= 1
((_, note),) = annotations(artwork, "/Text")
comment = note["/ExData"]
assert comment["/Subtype"] == "/Markup3D" and comment.raw_get("/3DA") == model_ref
assert comment.raw_get("/3DV") == stream["/VA"][1]
assert raw(comment["/MD5"]) == hashlib.md5(stream.get_data()).digest()
((value_ref, value),) = annotations(artwork, "/Projection")
measurement = value["/ExData"].raw_get("/M3DREF")
assert measurement == views[1]["/MA"][0] and measurement.get_object().raw_get("/S") == value_ref
size = measurement.get_object()
length = math.dist(*([float(v) for v in size[k]] for k in ("/A1", "/A2")))
assert math.isclose(length, float(size["/V"])) and size["/U"] == "m"
height = drawn[1].rect.height
ends = [project(views[0], model["/Rect"], [float(v) for v in size[k]]) for k in ("/A1", "/A2")]
((start, end),) = segments(drawn[1], drawn[1].rect)["red"]
assert all(math.dist(p, (x, height - y + 4)) < 0.05 for p, (x, y) in zip((start, end), ends))
place = model["/GEO"]
globe, local = (np.array([float(v) for v in place[k]]).reshape(-1, 3) for k in ("/GPTS", "/LPTS"))
assert place["/Subtype"] == "/GEO" and np.allclose(globe - globe[0], local - local[0], atol=0.01)
targets = [a["/A"] for _, a in annotations(artwork, "/Link")]
assert [t["/V"] for t in targets] == ["corner", 1, "/N"] and all(t.raw_get("/TA") == model_ref for t in targets)
assert views[0]["/IN"] == "corner"

# Rich media.
((media_ref, media),) = annotations(rich, "/RichMedia")
content = media["/RichMediaContent"]
assets = dict(names(content["/Assets"]))
assert list(assets) == ["box.u3d", "start.js", "tones.wav"]
for name, file in assets.items():
    assert isinstance(file, IndirectObject) and file.get_object()["/F"] == file.get_object()["/UF"] == name
u3d(assets["box.u3d"].get_object()["/EF"]["/F"].get_data())
configurations = content["/Configurations"]
activation = media["/RichMediaSettings"]["/Activation"]
assert activation.raw_get("/Configuration") == configurations[0]
assert activation.raw_get("/View") == content["/Views"][0]
assert activation["/Scripts"][0] == assets["start.js"]
instance = configurations[0].get_object()["/Instances"][0]
assert instance.get_object().raw_get("/Asset") == assets["box.u3d"]
front = content["/Views"][0].get_object()
assert front["/Params"][0].raw_get("/Instance") == instance
check_poster(drawn[2], media, front)
command = annotations(rich, "/Link")[0][1]["/A"]
assert command["/S"] == "/RichMediaExecute" and command.raw_get("/TA") == media_ref
assert command.raw_get("/TI") == instance and command["/CMD"]["/C"] == "turn" and command["/CMD"]["/A"] == 0.25

# PDFium shows the same posters.
for index, page in enumerate(pdfium.PdfDocument(FILE)):
    a = np.asarray(page.render(scale=1).to_pil().convert("L"), float)
    pixels = fitz.open(FILE)[index].get_pixmap(colorspace=fitz.csGRAY)
    b = np.frombuffer(pixels.samples, np.uint8).reshape(pixels.h, pixels.w).astype(float)
    rows, columns = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
    difference = np.abs(a[:rows, :columns] - b[:rows, :columns]).mean()
    assert a.min() < 200 and difference < 2, (index, difference)

print(f"ok: sounds, {len(views)} views, {edges} edges of the posters, comments, measurement, rich media")
