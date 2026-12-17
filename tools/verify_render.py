"""Compares pictures of pages (crate telchar-render) with those of MuPDF and
PDFium.

    cargo build -p telchar-cli
    python -I tools/verify_render.py [--all] [--show <folder>] [<file.pdf>...]

Without files, the examples are used. The three programs smooth edges in
different ways, so that a picture is right if it is not further away from the
nearer of the two others than these are from each other, plus a small margin.
MuPDF draws with and without ICC profiles, and whatever is nearer counts in each
place: with them, it also has one of its own for DeviceCMYK, which no standard
names.
Pages with warnings of Telchar are only drawn, unless `--all` is given.
The variable `TELCHAR` names another program than target/debug/telchar. Needs PyMuPDF,
pypdfium2, Pillow and NumPy; nothing of it is used by Telchar itself.
"""

import os
import pathlib
import subprocess
import sys
import tempfile

import fitz
import numpy as np
import pypdfium2
from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parent.parent
PROGRAM = os.path.abspath(os.environ.get("TELCHAR", ROOT / "target/debug/telchar")) + ".exe" * (os.name == "nt")
TILE = 8
# The margins: the mean difference, and the largest one of a tile.
MEAN, LARGEST = 0.25, 14
PAGES = 4
# Where both others are wrong. The second glyph of this font is the one of the
# example in 9.6.4: its uncoloured outline has the current stroke colour. MuPDF
# and PDFium paint it with the colour for filling, the engine of Windows black.
# In redaction-marked.pdf, a form field and a mark have the same edge. MuPDF and
# PDFium paint form fields last, Telchar in the order of the page's list.
EXPLAINED = {"type3.pdf": (0.9, 110), "redaction-marked.pdf": (0.4, 45)}
# What is not compared, as left, top, right and bottom in points on the first
# page: an annotation with the entry BM, which only Telchar observes (12.5.2,
# ADR 0027).
IGNORED = {"annotation-options.pdf": (448, 399, 522, 424)}


def own(path, page, dpi, folder):
    out = pathlib.Path(folder) / "page.png"
    command = [PROGRAM, "render", path, "--page", str(page + 1), "--dpi", str(dpi), "--output", out]
    result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
    if result.returncode:
        return None, result.stderr.strip()
    notes = [line.removeprefix("not exact: ") for line in result.stdout.splitlines()[1:]]
    picture = Image.open(out)
    picture.load()
    return np.asarray(picture.convert("RGB")).astype(np.float32), notes


def mupdf(path, page, dpi, profiles):
    fitz.TOOLS.set_icc(profiles)
    with fitz.open(path) as doc:
        picture = doc[page].get_pixmap(dpi=dpi, annots=True)
        return np.frombuffer(picture.samples, np.uint8).reshape(picture.height, picture.width, 3).astype(np.float32)


def pdfium(doc, page, dpi):
    picture = doc[page].render(scale=dpi / 72, may_draw_forms=True, draw_annots=True)
    return np.asarray(picture.to_pil().convert("RGB")).astype(np.float32)


def tiles(picture):
    height, width = picture.shape[0] // TILE, picture.shape[1] // TILE
    return picture[: height * TILE, : width * TILE].reshape(height, TILE, width, TILE, 3).mean(axis=(1, 3))


def distance(a, others):
    """The mean and the largest difference of small areas to the nearest of the
    others. They can be moved by one pixel: programs do not agree on which
    pixels an edge is."""
    best = np.min([differences(a, b) for b in others], axis=0)
    return float(best.mean()), float(best.max())


def apart(a, others):
    distances = [distance(a, [b]) for b in others]
    return max(mean for mean, _ in distances), max(largest for _, largest in distances)


def differences(a, b):
    height, width = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
    a, b = a[:height, :width], b[:height, :width]
    a = np.pad(a, ((0, -height % TILE), (0, -width % TILE), (0, 0)), mode="edge")
    b = np.pad(b, ((1, -height % TILE + 1), (1, -width % TILE + 1), (0, 0)), mode="edge")
    still = tiles(a)
    moved = [tiles(b[y : y + a.shape[0], x : x + a.shape[1]]) for y in range(3) for x in range(3)]
    return np.min([np.abs(still - m).max(axis=2) for m in moved], axis=0)


def main():
    arguments = sys.argv[1:]
    everything = "--all" in arguments
    arguments = [a for a in arguments if a != "--all"]
    show = None
    if "--show" in arguments:
        at = arguments.index("--show")
        show = pathlib.Path(arguments[at + 1])
        show.mkdir(parents=True, exist_ok=True)
        del arguments[at : at + 2]
    files = arguments or sorted((ROOT / "examples/output").glob("*.pdf"))
    fitz.TOOLS.mupdf_display_errors(False)
    compared = drawn = failures = 0
    with tempfile.TemporaryDirectory() as folder:
        for path in files:
            name = pathlib.Path(path).name
            try:
                mu = fitz.open(path)
            except fitz.FileDataError:
                continue  # an encryption that MuPDF does not know
            if mu.needs_pass:
                continue
            other = pypdfium2.PdfDocument(path)
            other.init_forms()
            for page in range(min(len(mu), PAGES)):
                for dpi in (96, 24, 200) if page == 0 else (96,):
                    picture, notes = own(path, page, dpi, folder)
                    if picture is None:
                        failures += 1
                        print(f"FAIL {name} page {page + 1}, {dpi} dpi: {notes}")
                        continue
                    drawn += 1
                    both = [mupdf(path, page, dpi, profiles) for profiles in (True, False)]
                    a, b = both[0], pdfium(other, page, dpi)
                    if page == 0 and name in IGNORED:
                        left, top, right, bottom = (round(v * dpi / 72) for v in IGNORED[name])
                        for one in (picture, *both, b):
                            one[top:bottom, left:right] = 255
                    size = max(abs(picture.shape[i] - a.shape[i]) for i in (0, 1))
                    if notes and not everything and size <= 1:
                        continue
                    compared += 1
                    first, second, between = distance(picture, both), distance(picture, [b]), apart(b, both)
                    mean, largest = (min(first[i], second[i]) for i in (0, 1))
                    explained = EXPLAINED.get(name, (0, 0))
                    limits = max(between[0] + MEAN, explained[0]), max(between[1] + LARGEST, explained[1])
                    if size <= 1 and mean <= limits[0] and largest <= limits[1]:
                        continue
                    failures += 1
                    print(
                        f"FAIL {name} page {page + 1}, {dpi} dpi: to MuPDF %.2f/%.0f, to PDFium %.2f/%.0f, "
                        "between them %.2f/%.0f" % (*first, *second, *between),
                        "; ".join(notes),
                    )
                    if show:
                        height = min(p.shape[0] for p in (picture, a, b))
                        row = np.concatenate([p[:height] for p in (picture, a, b)], axis=1)
                        Image.fromarray(row.astype(np.uint8)).save(show / f"{name}-{page + 1}-{dpi}.png")
    print(f"{drawn} pictures, {compared} compared with MuPDF and PDFium, {failures} failures")
    if failures or not compared:
        sys.exit(1)
    print("render ok")


if __name__ == "__main__":
    main()
