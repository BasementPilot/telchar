"""Compares the plates of pages (`telchar render --plates`) with those of
MuPDF: process colours, spot colours and what overprints (ISO 32000-2 8.6.7).

    cargo build -p telchar-cli
    python -I tools/verify_plates.py [--show <folder>] [<file.pdf>...]

Without files, the examples with inks are used. The variable `TELCHAR` names
another program than target/debug/telchar. Needs PyMuPDF, Pillow and NumPy.
"""

import os
import pathlib
import subprocess
import sys
import tempfile

import numpy as np
import pymupdf
from PIL import Image
from pymupdf import mupdf

ROOT = pathlib.Path(__file__).resolve().parent.parent
PROGRAM = os.path.abspath(os.environ.get("TELCHAR", ROOT / "target/debug/telchar")) + ".exe" * (os.name == "nt")
EXAMPLES = ("print-control.pdf", "production.pdf", "pdfx4.pdf")
# MuPDF converts a DeviceN space with process and spot colours to its alternate
# space, although all of its inks are there (8.6.6.5). What the example has in
# such a space is compared with the tints of its source: the position, the size
# and the tints of cyan and the spot colour. The same goes for DeviceCMYK, which
# MuPDF converts there because the output intent is sRGB.
COLORS = [(0.6, 0), (0, 1), (0.6, 1), (0.2, 0.5)]
TINTS = {
    "production.pdf": [
        *((60, 270 - 40 * i, 60, 30, t) for i, t in enumerate(COLORS)),
        *((130, 270 - 40 * i, 60, 30, (c, 0, o / 2, o)) for i, (c, o) in enumerate(COLORS)),
        *((120 + 20 * i, 10, 20, 10, t) for i, t in enumerate([(1, 0), (0.5, 0), (0, 1), (0, 0.5)])),
    ]
}
DPI = 96
TILE = 8
# Of 255: the mean difference, and the largest one of a tile.
MEAN, LARGEST = 1.0, 24


def own(path, page):
    with tempfile.TemporaryDirectory() as folder:
        command = [PROGRAM, "render", path, "--page", str(page + 1), "--dpi", str(DPI), "--box", "crop"]
        command += ["--plates", folder, "--print"]
        result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
        if result.returncode:
            raise SystemExit(f"FAIL {path} page {page + 1}: {result.stderr}")
        plates = {}
        for line in result.stdout.splitlines():
            if line.startswith("not exact: "):
                print(f"     {pathlib.Path(path).name} page {page + 1}: {line}")
                continue
            file, rest = line.split(".png: ", 1)
            with Image.open(file + ".png") as picture:
                plates[rest.rsplit(", at most", 1)[0]] = 255 - np.asarray(picture.convert("L")).astype(np.float32)
        return plates


def others(doc, number, profiles):
    """The inks of the output intent, so that DeviceCMYK stays as it is."""
    pymupdf.TOOLS.set_icc(profiles)
    space = mupdf.fz_document_output_intent(doc.this)
    if not profiles or not space.m_internal or mupdf.fz_colorspace_n(space) != 4:
        space = mupdf.fz_device_cmyk()
    page = mupdf.fz_load_page(doc.this, number)
    spots = mupdf.fz_page_separations(page)
    count = mupdf.fz_count_separations(spots)
    names = ["Cyan", "Magenta", "Yellow", "Black"]
    for i in range(count):
        mupdf.fz_set_separation_behavior(spots, i, mupdf.FZ_SEPARATION_SPOT)
        names.append(mupdf.fz_separation_name(spots, i))
    matrix = mupdf.fz_scale(DPI / 72, DPI / 72)
    area = mupdf.fz_round_rect(mupdf.fz_transform_rect(mupdf.fz_bound_page(page), matrix))
    pixmap = mupdf.fz_new_pixmap_with_bbox(space, area, spots, 0)
    mupdf.fz_clear_pixmap(pixmap)
    device = mupdf.fz_new_draw_device(mupdf.FzMatrix(), pixmap)
    mupdf.fz_run_page(page, device, matrix, mupdf.FzCookie())
    mupdf.fz_close_device(device)
    width, height = mupdf.fz_pixmap_width(pixmap), mupdf.fz_pixmap_height(pixmap)
    parts, stride = mupdf.fz_pixmap_components(pixmap), mupdf.fz_pixmap_stride(pixmap)
    data = np.frombuffer(bytes(mupdf.fz_pixmap_samples_memoryview(pixmap)), np.uint8)
    data = data.reshape(height, stride)[:, : width * parts].reshape(height, width, parts).astype(np.float32)
    return {name: data[:, :, i] for i, name in enumerate(names)}


def differences(a, b):
    """The mean differences of tiles. Edges can be one pixel away."""
    height, width = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
    b = np.pad(b[:height, :width], 1, mode="edge")
    a = a[:height, :width]
    rows, columns = height // TILE, width // TILE

    def tiles(p):
        return p[: rows * TILE, : columns * TILE].reshape(rows, TILE, columns, TILE).mean(axis=(1, 3))

    moved = [tiles(b[y : y + height, x : x + width]) for y in range(3) for x in range(3)]
    return np.min([np.abs(tiles(a) - m) for m in moved], axis=0)


def main():
    arguments = sys.argv[1:]
    show = None
    if "--show" in arguments:
        at = arguments.index("--show")
        show = pathlib.Path(arguments[at + 1])
        show.mkdir(parents=True, exist_ok=True)
        del arguments[at : at + 2]
    files = arguments or [str(ROOT / "examples/output" / name) for name in EXAMPLES]
    pymupdf.TOOLS.mupdf_display_errors(False)
    compared = failures = 0
    for path in files:
        name = pathlib.Path(path).name
        doc = pymupdf.open(path)
        for number in range(len(doc)):
            ours = own(path, number)
            both = [others(doc, number, profiles) for profiles in (True, False)]
            for x, y, w, h, tints in TINTS.get(name, []):
                scale, bottom = DPI / 72, doc[number].rect.height
                left, right = round(x * scale), round((x + w) * scale)
                top, end = round((bottom - y - h) * scale), round((bottom - y) * scale)
                wanted = dict(zip(("Cyan", "Telchar Orange", "Magenta", "Yellow"), tints))
                for ink, plate in ours.items():
                    inside = plate[top + 2 : end - 2, left + 2 : right - 2]
                    if np.abs(inside - 255 * wanted.get(ink, 0)).max() > 1:
                        failures += 1
                        print(f"FAIL {name} page {number + 1}, {ink} at {x}, {y}: {inside.min()} to {inside.max()}")
                for plates in (ours, *both):
                    for plate in plates.values():
                        plate[top - 2 : end + 2, left - 2 : right + 2] = 0
            blank = np.zeros_like(ours["Black"])
            for ink in sorted(set(ours) | set(both[0])):
                a, (b, c) = ours.get(ink, blank), [plates.get(ink, blank) for plates in both]
                compared += 1
                difference = np.minimum(differences(a, b), differences(a, c))
                mean, largest = float(difference.mean()), float(difference.max())
                if mean <= MEAN and largest <= LARGEST:
                    continue
                failures += 1
                print(f"FAIL {name} page {number + 1}, {ink}: {mean:.2f}/{largest:.0f} of 255")
                if show:
                    height, width = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
                    row = 255 - np.concatenate([p[:height, :width] for p in (a, b, c)], axis=1)
                    Image.fromarray(row.astype(np.uint8)).save(show / f"{name}-{number + 1}-{ink}.png")
    print(f"{compared} plates compared with MuPDF, {failures} failures")
    if failures or not compared:
        sys.exit(1)
    print("plates ok")


if __name__ == "__main__":
    main()
