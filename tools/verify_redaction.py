"""Checks applied redactions (ISO 32000-2 12.5.6.23) with MuPDF, PDFium, pypdf,
pdfminer and, if it is installed, qpdf. Development only.

    cargo build -p telchar-cli
    cargo run -p telchar --example redaction
    python -I tools/verify_redaction.py [<seed> [<file.pdf>...]]

1. Nothing of the marked content of the example is left in any object, and no
   program finds it.
2. Other files (by default all examples) get random marks from MuPDF. Then no
   character may remain in a marked area, all characters next to it have to be
   where they were, the area has to be empty, and everything else has to look
   like before.
"""

import pathlib
import random
import re
import shutil
import subprocess
import sys
import tempfile

import fitz
import numpy
import pypdfium2
from pdfminer.high_level import extract_text
from pypdf import PdfReader

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "examples" / "output"
TOOL = next(p for p in (ROOT / "target/debug").glob("telchar*") if p.name in ("telchar", "telchar.exe"))
QPDF = shutil.which("qpdf") or next(iter(pathlib.Path("C:/Program Files").glob("qpdf*/bin/qpdf.exe")), None)
SCALE = 2
fitz.TOOLS.mupdf_display_errors(False)


def everything(path):
    """All objects and all decoded streams of a file."""
    doc = fitz.open(path)
    out = [path.read_bytes()]
    for xref in range(1, doc.xref_length()):
        out.append(doc.xref_object(xref).encode())
        if doc.xref_is_stream(xref):
            out.append(doc.xref_stream_raw(xref))
            out.append(doc.xref_stream(xref) or b"")
    return b"\n".join(out)


def render(path, number, annotations=False):
    """A page as arrays of RGB values, by two engines."""
    page = fitz.open(path)[number]
    pix = page.get_pixmap(matrix=fitz.Matrix(SCALE, SCALE), annots=annotations)
    yield "MuPDF", numpy.frombuffer(pix.samples, numpy.uint8).reshape(pix.h, pix.w, 3).astype(int)
    page = pypdfium2.PdfDocument(path)[number]
    image = page.render(scale=SCALE, may_draw_forms=annotations, draw_annots=annotations).to_pil().convert("RGB")
    yield "PDFium", numpy.asarray(image).astype(int)


def check_example():
    path = OUT / "redaction.pdf"
    data = everything(path)
    for secret in ["DE00", "1234", "5678", "Husum", "Lindenweg"]:
        for form in (secret.encode(), secret.encode("utf-16-be"), secret.encode("utf-16-be").hex().encode()):
            assert form not in data and form.upper() not in data, secret
    # Only in the title of the outline item.
    assert data.count(b"Quandt") == 2, data.count(b"Quandt")
    texts = {
        "MuPDF": fitz.open(path)[0].get_text(),
        "PDFium": pypdfium2.PdfDocument(path)[0].get_textpage().get_text_range(),
        "pypdf": PdfReader(path).pages[0].extract_text(),
        "pdfminer": extract_text(path),
    }
    for engine, text in texts.items():
        for secret in ["Adelheid", "Quandt", "Linden", "Husum", "DE00"]:
            assert secret not in text, (engine, secret)
        for kept in ["Witness protection office", "Dear Ms", "your new address is", "Please do not tell anyone"]:
            assert kept in text, (engine, kept, text)
    page = PdfReader(path).pages[0]
    assert "/Annots" not in page
    assert data.count(b"%%EOF") == 1 and b"/Redact " not in data and b"/Redact/" not in data
    # The samples under the mark are the same everywhere, and not only masked.
    (image,) = [i for i in page["/Resources"]["/XObject"].values() if i.get_object()["/Subtype"] == "/Image"]
    image = image.get_object()
    width, height = image["/Width"], image["/Height"]
    samples = numpy.frombuffer(image.get_data(), numpy.uint8).reshape(height, width, 3)
    left, right = int(width * 40 / 160), int(numpy.ceil(width * 100 / 160))
    top, bottom = int(height * 30 / 120), int(numpy.ceil(height * 90 / 120))
    assert (samples[top:bottom, left:right] == 255).all()
    assert len(numpy.unique(samples.reshape(-1, 3), axis=0)) > 20
    if QPDF:
        subprocess.run([QPDF, "--check", path], check=True, capture_output=True)


def characters(page, vertical=False):
    """Every character with its origin, its box and its size."""
    out = []
    for block in page.get_text("rawdict", flags=fitz.TEXT_PRESERVE_WHITESPACE)["blocks"]:
        for line in block.get("lines", []):
            # MuPDF states other boxes for vertical text than it draws.
            if line["wmode"] and not vertical:
                continue
            for span in line["spans"]:
                for c in span["chars"]:
                    out.append((c["c"], fitz.Point(c["origin"]), fitz.Rect(c["bbox"]), span["size"]))
    return out


def marks(page, rng):
    """Some areas, at words if there are any."""
    words = page.get_text("words")
    area = page.rect
    out = []
    for _ in range(rng.randint(1, 3)):
        if words and rng.random() < 0.7:
            rect = fitz.Rect(rng.choice(words)[:4])
            rect += (rng.uniform(-9, 9), rng.uniform(-9, 9), rng.uniform(-9, 9), rng.uniform(-9, 9))
        else:
            x, y = rng.uniform(0, area.width * 0.8), rng.uniform(0, area.height * 0.8)
            rect = fitz.Rect(x, y, x + rng.uniform(3, area.width / 3), y + rng.uniform(3, area.height / 3))
        rect = rect.normalize() & area
        if rect.width > 2 and rect.height > 2:
            out.append(rect)
    return out


def prepare(path, folder, rng):
    """A copy without annotations, with marks by MuPDF."""
    doc = fitz.open(path)
    areas = {}
    for page in doc:
        doc.xref_set_key(page.xref, "Annots", "null")
        page.set_rotation(0)
    clean = folder / "clean.pdf"
    doc.save(clean)
    doc = fitz.open(clean)
    for page in doc:
        areas[page.number] = marks(page, rng)
        for rect in areas[page.number]:
            page.add_redact_annot(rect, fill=False)
    marked = folder / "marked.pdf"
    doc.save(marked)
    return clean, marked, areas


def check_text(before, after, areas, name):
    old, new = characters(before), characters(after)
    # MuPDF rounds the widths of glyphs, which adds up over a line.
    steps = [(i, j) for i in range(-4, 5) for j in (-1, 0, 1)]
    known = {(c, round(p.x * 5) + i, round(p.y * 5) + j) for c, p, _, _ in new for i, j in steps}
    removed = kept = 0
    for c, origin, box, size in old:
        if c.isspace() or box.is_empty:
            continue
        there = (c, round(origin.x * 5), round(origin.y * 5)) in known
        middle = fitz.Rect(box) + (box.width * 0.2, box.height * 0.3, -box.width * 0.2, -box.height * 0.3)
        if any(middle.intersects(r) for r in areas):
            assert not there, f"{name}: {c!r} at {origin} is still there"
            removed += 1
        # Fonts state their heights in several ways.
        elif not any((box + (-1, -size / 2, 1, size / 2)).intersects(r) for r in areas):
            assert there, f"{name}: {c!r} at {origin} is missing"
            kept += 1
    return removed, kept


def beyond(a, b):
    """Where pixels of `a` look like none of the same place in `b`. Engines
    round the positions of glyphs, so that the one next to it counts."""
    wide = numpy.pad(b, ((1, 1), (1, 1), (0, 0)), mode="edge")
    height, width = b.shape[:2]
    near = [wide[y : y + height, x : x + width] for y in range(3) for x in range(3)]
    low, high = numpy.min(near, axis=0), numpy.max(near, axis=0)
    return ((a < low - 60) | (a > high + 60)).any(axis=2)


def check_pixels(clean, result, number, areas, name):
    page = fitz.open(clean)[number]
    # Shadings with meshes contain data like images. They go as a whole.
    meshes = re.search(rb"/ShadingType\s+[4-7]", everything(clean))
    cells = []
    spared = []
    edges = []
    for drawing in page.get_drawings():
        # Thick lines lose a little more, because they are cut in the middle.
        width = drawing.get("width") or 0
        if "s" in drawing["type"]:
            spared.append((drawing["rect"] + (-width, -width, width, width), width))
        if "f" in drawing["type"] and any(drawing["rect"].intersects(r) for r in areas):
            edges.append(drawing["rect"])
    for info in page.get_image_info(xrefs=True):
        if info["xref"] and page.parent.xref_get_key(info["xref"], "SMaskInData")[0] != "null":
            # The engines show opacity in JPEG 2000 files wrongly, but not afterwards (ADR 0022).
            spared.append((fitz.Rect(info["bbox"]), 100))
        # Whole samples are removed.
        matrix = fitz.Matrix(info["transform"])
        cell = max(abs(matrix.a) + abs(matrix.c), abs(matrix.b) + abs(matrix.d)) / min(info["width"], info["height"])
        cells.append((fitz.Rect(info["bbox"]), cell))
    for (engine, old), (_, new) in zip(render(clean, number), render(result, number)):
        assert old.shape == new.shape, (name, engine)
        same = numpy.zeros(old.shape[:2], bool)
        for r in areas:
            grow = max([c for box, c in cells if box.intersects(r)], default=0) * SCALE + 3
            x0, y0, x1, y1 = (v * SCALE for v in r)
            inner = new[int(y0) + 3 : int(y1) - 3, int(x0) + 3 : int(x1) - 3]
            if inner.size and (inner < 250).any():
                yield f"{name} {engine}: {tuple(round(v, 1) for v in r)} is not empty"
            same[max(int(y0 - grow), 0) : int(y1 + grow) + 1, max(int(x0 - grow), 0) : int(x1 + grow) + 1] = True
            for box, width in spared:
                if not box.intersects(r):
                    continue
                x0, y0, x1, y1 = (int(v * SCALE) for v in box)
                if width < 4:
                    grow = 2 * width + 2
                    x0, y0, x1, y1 = (int(v * SCALE) for v in r + (-grow, -grow, grow, grow))
                same[max(y0 - 2, 0) : y1 + 3, max(x0 - 2, 0) : x1 + 3] = True
        # PDFium extends rectangles to whole pixels, but not other shapes,
        # such as what a mark leaves of a rectangle.
        for box in edges if engine == "PDFium" else []:
            x0, y0, x1, y1 = (int(v * SCALE) for v in box)
            rows, columns = slice(max(y0 - 1, 0), y1 + 2), slice(max(x0 - 1, 0), x1 + 2)
            for y in (y0, y1):
                same[max(y - 1, 0) : y + 2, columns] = True
            for x in (x0, x1):
                same[rows, max(x - 1, 0) : x + 2] = True
        # Glyphs at the edge of an area go as a whole.
        for _, origin, box, size in characters(page, vertical=True):
            if any((box + (-1, -1.5 * size, 1, 1.5 * size)).intersects(r) for r in areas):
                x0, y0, x1, y1 = (v * SCALE for v in box)
                pad = int(1.5 * size * SCALE)
                same[max(int(y0) - pad, 0) : int(y1) + pad, max(int(x0) - pad, 0) : int(x1) + pad] = True
        different = (beyond(old, new) | beyond(new, old)) & ~same
        if different.sum() > 4 and not meshes:
            y, x = numpy.argwhere(different)[0]
            yield f"{name} {engine}: {different.sum()} other pixels, first at {x / SCALE:.1f}, {y / SCALE:.1f}"


def check_file(path, folder, rng):
    clean, marked, areas = prepare(path, folder, rng)
    result = folder / "result.pdf"
    result.unlink(missing_ok=True)
    if not any(areas.values()):
        return None
    options = ["--remove-signatures", "--decrypt"]
    run = subprocess.run([TOOL, "redact", marked, "--output", result, *options], capture_output=True, text=True)
    if run.returncode == 2:
        return f"error {run.stderr.strip()}"
    problems = []
    counts = [0, 0]
    before, after = fitz.open(clean), fitz.open(result)
    for number, rects in areas.items():
        if not rects:
            continue
        name = f"{path.name} page {number + 1}"
        for i, count in enumerate(check_text(before[number], after[number], rects, name)):
            counts[i] += count
        problems.extend(check_pixels(clean, result, number, rects, name))
    if QPDF:
        checked = subprocess.run([QPDF, "--check", result], capture_output=True, text=True)
        assert checked.returncode == 0, (path.name, checked.stdout, checked.stderr)
    assert not problems, "\n".join(problems)
    return f"{counts[0]} characters removed, {counts[1]} kept"


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    check_example()
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    files = [pathlib.Path(p) for p in sys.argv[2:]]
    files = files or [p for p in sorted(OUT.glob("*.pdf")) if "encrypted" not in p.name and "redaction" not in p.name]
    failed = 0
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        for path in files:
            rng = random.Random(f"{seed} {path.name}")
            try:
                print(f"{path.name}: {check_file(path, pathlib.Path(folder), rng)}")
            except AssertionError as error:
                failed += 1
                print(f"{path.name}: FAILED\n{error}")
    print("redaction: ok" if not failed else f"redaction: {failed} FAILED")
    sys.exit(failed > 0)


main()
