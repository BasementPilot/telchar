"""Checks `telchar stamp` with another reader (development tool).

MuPDF makes pages that are turned by 0, 90, 180 and 270 degrees, some with a
crop box, and Telchar stamps texts at all nine places. Then MuPDF has to find
each text upright, at the margin from the edges of the page as it is shown,
and pypdf has to find the texts as well. The same for the examples, which
must keep their text.

Usage: python -I tools/verify_stamp.py
Before: cargo build -p telchar-cli. Requires PyMuPDF and pypdf.
"""
import os
import pathlib
import subprocess
import sys
import tempfile

import fitz
import pypdf

ROOT = pathlib.Path(__file__).resolve().parent.parent
FONT = str(ROOT / "tests/fixtures/fonts/Inter-Regular.ttf")
PLACES = ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"]
MARGIN = 20.0


def program():
    name = "telchar.exe" if os.name == "nt" else "telchar"
    found = [ROOT / "target" / profile / name for profile in ("release", "debug")]
    found = [path for path in found if path.exists()]
    if not found:
        sys.exit("build the program first: cargo build -p telchar-cli")
    # The one built last.
    return str(max(found, key=lambda path: path.stat().st_mtime))


def pages(path):
    doc = fitz.open()
    for turn, crop in [(0, None), (90, None), (180, None), (270, None), (90, (30, 40, 400, 520)), (0, (50, 60, 300, 700))]:
        page = doc.new_page(width=500, height=800)
        page.insert_text((100, 300), "Content", fontsize=12)
        if crop:
            page.set_cropbox(fitz.Rect(*crop))
        page.set_rotation(turn)
    doc.save(path)


def stamp(telchar, source, target):
    call = [telchar, "stamp", source, "--output", target, "--font", FONT, "--margin", str(MARGIN), "--angle", "0"]
    for place in PLACES:
        call += ["--at", place, "--text", f"{place}-{{page}}"]
    result = subprocess.run(call, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"telchar stamp {source}: {result.stderr}")


def check(path, problems):
    doc = fitz.open(path)
    reader = pypdf.PdfReader(path)
    for number, page in enumerate(doc):
        shown = page.rect  # the crop box as it is shown, turned
        matrix = page.rotation_matrix
        lines = {}
        for block in page.get_text("rawdict")["blocks"]:
            for line in block.get("lines", []):
                text = "".join(c["c"] for s in line["spans"] for c in s["chars"])
                lines[text] = (line, fitz.Rect(line["bbox"]) * matrix)
        extracted = reader.pages[number].extract_text()
        for place in PLACES:
            name = f"{place}-{number + 1}"
            if name not in extracted:
                problems.append(f"{path} page {number + 1}: pypdf does not find {name}")
            if name not in lines:
                problems.append(f"{path} page {number + 1}: MuPDF does not find {name}")
                continue
            line, box = lines[name]
            direction = fitz.Point(line["dir"]) * matrix - fitz.Point(0, 0) * matrix
            if abs(direction.x - 1) > 0.01 or abs(direction.y) > 0.01:
                problems.append(f"{path} page {number + 1}: {name} is not upright ({direction})")
            # Distances from the edges, as the page is shown; y goes down.
            left, right = box.x0 - shown.x0, shown.x1 - box.x1
            top, bottom = box.y0 - shown.y0, shown.y1 - box.y1
            wanted = {
                "left": ("left" in place and abs(left - MARGIN) < 1.5) or "left" not in place,
                "right": ("right" in place and abs(right - MARGIN) < 1.5) or "right" not in place,
                "top": ("top" in place and abs(top - MARGIN) < 4) or "top" not in place,
                "bottom": ("bottom" in place and abs(bottom - MARGIN) < 4) or "bottom" not in place,
                "middle": "left" in place or "right" in place or abs(left - right) < 1.5,
                "height": "top" in place or "bottom" in place or abs(top - bottom) < 6,
            }
            for what, ok in wanted.items():
                if not ok:
                    problems.append(f"{path} page {number + 1}: {name} has a wrong place ({what}): "
                                    f"{left:.1f} {right:.1f} {top:.1f} {bottom:.1f}")


def main():
    telchar = program()
    problems = []
    with tempfile.TemporaryDirectory() as folder:
        turned = os.path.join(folder, "turned.pdf")
        pages(turned)
        stamped = os.path.join(folder, "turned-stamped.pdf")
        stamp(telchar, turned, stamped)
        check(stamped, problems)
        for name in ["letter.pdf", "tagged.pdf", "pdfa3.pdf", "render.pdf", "vector-graphics-objstm.pdf"]:
            source = str(ROOT / "examples/output" / name)
            target = os.path.join(folder, name)
            stamp(telchar, source, target)
            check(target, problems)
            before = [p.get_text() for p in fitz.open(source)]
            after = [p.get_text() for p in fitz.open(target)]
            for number, (old, new) in enumerate(zip(before, after)):
                if any(line.strip() and line not in new for line in old.splitlines()):
                    problems.append(f"{name} page {number + 1}: text of the page is lost")
    for problem in problems:
        print(problem)
    print("stamp ok" if not problems else f"{len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
