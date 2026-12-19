"""Independent check of comparing files (development tool only).

MuPDF changes files in known ways: it adds words, paints rectangles, and
deletes, adds and copies pages. `telchar compare` shall find exactly that. No
differences shall be found between a file and itself, and between a file and
what `telchar optimize` makes of it.

usage: cargo build -p telchar-cli
       python -I tools/verify_compare.py [--show <folder>] [<file.pdf>...]

With --show, the pictures of the changed pages are written to the folder.
"""
import concurrent.futures
import glob
import pathlib
import random
import re
import subprocess
import sys
import tempfile

import fitz

TOOL = str(pathlib.Path("target/debug/telchar.exe" if sys.platform == "win32" else "target/debug/telchar").absolute())
fitz.TOOLS.mupdf_display_errors(False)
fitz.TOOLS.mupdf_display_warnings(False)
MOST_PAGES = 30


def run(*arguments):
    return subprocess.run([TOOL, *map(str, arguments)], capture_output=True, encoding="utf-8")


def check(path, folder, show):
    name = pathlib.Path(path).name
    source = folder / f"{name}.source.pdf"
    faults = []
    try:
        doc = fitz.open(path)
    except fitz.FileDataError:
        return f"{name}: MuPDF cannot open it", []
    if doc.needs_pass or doc.is_encrypted:
        return f"{name}: encrypted", []
    result = run("compare", path, path)
    if result.returncode != 0 or "no differences found" not in result.stdout:
        faults.append(f"differs from itself: {result.stdout[:200]}{result.stderr[-200:]}")
    small = folder / f"{name}.small.pdf"
    if b"/ByteRange" not in pathlib.Path(path).read_bytes():
        run("optimize", path, "--output", small)
        result = run("compare", path, small)
        if result.returncode != 0:
            faults.append(f"differs after optimizing: {result.stdout[:300]}{result.stderr[-200:]}")

    # A plain copy of some pages, which MuPDF can change.
    plain = fitz.open()
    plain.insert_pdf(doc, to_page=min(doc.page_count, MOST_PAGES) - 1, annots=False, links=False)
    doc.close()
    plain.save(source)
    count = plain.page_count
    chance = random.Random(name)
    changed = fitz.open(source)

    # A word and a rectangle on one page.
    page = chance.randrange(count)
    target = changed[page]
    target.wrap_contents()
    area = target.rect
    word_at = fitz.Point(area.x0 + area.width * 0.3, area.y0 + area.height * 0.5)
    box = fitz.Rect(area.x0 + area.width * 0.7, area.y0 + area.height * 0.7, 0, 0)
    box.x1, box.y1 = box.x0 + area.width * 0.1, box.y0 + area.height * 0.1
    derotate = target.derotation_matrix
    target.insert_text(word_at * derotate, "Zyxwvut", fontsize=14, rotate=target.rotation)
    target.draw_rect(box * derotate, fill=(0.9, 0.1, 0.7), color=None)
    # A page with its own text before or after it.
    added = chance.randint(0, count)
    fresh = changed.new_page(added, width=200, height=200)
    fresh.insert_text((20, 60), "Quokka jumps")
    edited = folder / f"{name}.edited.pdf"
    changed.save(edited)
    changed.close()
    options = ["--output", pathlib.Path(show) / name] if show else []
    result = run("compare", source, edited, *options)
    if result.returncode != 1:
        faults.append(f"exit code {result.returncode}: {result.stderr[-300:]}")
    lines = [line for line in result.stdout.splitlines() if not line.startswith("wrote ")]
    looks = [line for line in lines if "looks different" in line or "of the new file was" in line or "of the old" in line]
    new = page + (added <= page)
    wanted = {f"page {added + 1} of the new file was added", f"page {page + 1}, now {new + 1}: looks different"}
    found = {re.sub(r"(looks different).*", r"\1", line) for line in looks}
    if found != wanted:
        faults.append(f"pages: {sorted(found)} instead of {sorted(wanted)}")
    texts = " ".join(re.findall(r'(?:added|is now) "([^"]*)"', "\n".join(lines)))
    if "Zyxwvut" not in texts or "Quokka jumps" not in texts:
        faults.append(f"text: {texts[:200]}")
    removed = [line for line in lines if "removed \"" in line]
    # Overlapping words can be put together with the new one.
    if len(removed) > 1:
        faults.append(f"words that are still there: {removed}")

    # The other way round, the page was removed.
    result = run("compare", edited, source)
    if f"page {added + 1} of the old file was removed" not in result.stdout:
        faults.append("the removed page was not found")
    plain.close()
    return f"{name}: {count} pages", faults


def main():
    arguments = sys.argv[1:]
    show = None
    if arguments[:1] == ["--show"]:
        show, arguments = arguments[1], arguments[2:]
    files = arguments or sorted(glob.glob("examples/output/*.pdf"))
    failed = 0
    with tempfile.TemporaryDirectory() as folder, concurrent.futures.ProcessPoolExecutor(6) as pool:
        tasks = [pool.submit(check, file, pathlib.Path(folder), show) for file in files]
        for task in tasks:
            line, faults = task.result()
            print(ascii(line))
            for fault in faults:
                print("    FAIL", ascii(fault))
            failed += bool(faults)
    print(f"{len(files)} files, {failed} with failures")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
