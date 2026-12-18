"""Damages files in several ways, repairs them with `telchar repair`, and
compares the pages with those of the original in MuPDF, which also says
whether it had to repair the new file itself.

Development only. First: cargo build -p telchar-cli
Usage: python -I tools/verify_repair.py [<file.pdf>...]
Without files: all examples. TELCHAR names another program than the debug build.
"""

import os
import pathlib
import random
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

import pymupdf

pymupdf.TOOLS.mupdf_display_errors(False)
pymupdf.TOOLS.mupdf_display_warnings(False)
ROOT = pathlib.Path(__file__).resolve().parent.parent
EXE = os.path.abspath(
    os.environ.get("TELCHAR") or str(ROOT / "target" / "debug" / ("telchar" + (".exe" if os.name == "nt" else "")))
)


def damages(data, rng):
    """Pairs of a name and the damaged bytes."""
    start = data.rfind(b"startxref")
    yield "offset", data[:start] + b"startxref\n7\n%%EOF\n"
    yield "no end", data[:start]
    # Every offset behind this place is wrong.
    at = data.find(b"endobj") + 6
    yield "moved", data[:at] + b"\n% inserted\n" + data[at:]
    yield "in front", b"\n" * 5 + re.sub(rb"^%PDF", b"%pdf", data[:4]) + data[4:]
    lengths = [m for m in re.finditer(rb"/Length (\d+)(?=[ />\r\n])(?! \d+ R)", data)]
    if lengths:
        m = rng.choice(lengths)
        wrong = str(int(m[1]) ^ 1).encode().rjust(len(m[1]), b"0")[: len(m[1])]
        yield "length", data[: m.start(1)] + wrong + data[m.end(1):]


def view(data):
    """The text and the pictures of the first pages."""
    doc = pymupdf.open(stream=data, filetype="pdf")
    if doc.needs_pass:
        return None
    if doc.page_count == 0:
        return []
    pages = []
    for number in range(min(doc.page_count, 3)):
        page = doc[number]
        pages.append((page.get_text(), page.get_pixmap(dpi=20).samples))
    return doc.page_count, pages, doc.is_repaired


def check(path):
    data = pathlib.Path(path).read_bytes()
    problems, count = [], 0
    with tempfile.TemporaryDirectory() as folder:
        try:
            original = view(data)
        except pymupdf.FileDataError:
            original = None  # for example encryption that MuPDF does not know
        if not original or original[2]:
            return 0, []
        for name, damaged in damages(data, random.Random(len(data))):
            source, target = pathlib.Path(folder, "damaged.pdf"), pathlib.Path(folder, "repaired.pdf")
            target.unlink(missing_ok=True)
            source.write_bytes(damaged)
            run = subprocess.run([EXE, "repair", source, "--output", target], capture_output=True)
            count += 1
            if run.returncode != 0:
                problems.append(f"{path}, {name}: {run.stderr.decode('utf-8', 'replace').strip()}")
                continue
            try:
                repaired = view(target.read_bytes())
            except pymupdf.FileDataError as error:
                problems.append(f"{path}, {name}: {error}")
                continue
            if repaired[2]:
                problems.append(f"{path}, {name}: MuPDF repairs it again")
            elif repaired[:2] != original[:2]:
                problems.append(f"{path}, {name}: the pages are not the same")
    return count, problems


def main():
    files = sys.argv[1:] or sorted(map(str, (ROOT / "examples" / "output").glob("*.pdf")))
    # MuPDF is not made for threads, so each file has its own process.
    if len(files) > 1:
        def one(path):
            run = subprocess.run([sys.executable, "-I", __file__, path], capture_output=True)
            return run.returncode, run.stdout.decode("utf-8", "replace") + run.stderr.decode("utf-8", "replace")[-300:]

        with ThreadPoolExecutor(os.cpu_count()) as pool:
            results = list(pool.map(one, files))
        total = sum(int(m[1]) for _, out in results for m in re.finditer(r"(\d+) damaged files", out))
        lines = [line for code, out in results if code for line in out.splitlines() if "damaged files" not in line]
        print("\n".join(lines))
        print(f"{total} damaged files of {len(files)}: {len(lines)} problems")
        return bool(lines)
    count, problems = check(files[0])
    print("\n".join(problems))
    print(f"{count} damaged files")
    return bool(problems)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.exit(main())
