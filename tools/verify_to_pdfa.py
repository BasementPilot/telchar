"""Checks the conversion of existing files to PDF/A (development tool only).

    python -I tools/verify_to_pdfa.py [--font [<name>=]<file>]... [<file.pdf>...]

Each example, or each given file, is converted to PDF/A-3b, 3u and 4 (4f with
attached files, and with a CMYK profile where Telchar asks for it). Of the
files that Telchar writes, veraPDF has to find that they follow the level, and
MuPDF that the pages look as before and have the same text. Files that Telchar
refuses are counted, with the reasons; they need changes at their source.

With a CMYK profile the colours look as the profile says, so that only their
text is compared; the same is true with fonts for text whose font is not
embedded (--font is as for telchar to-pdfa). EXPLAINED lists other differences. Build telchar-cli before. VERAPDF is as for verify_pdfa.py; needs
PyMuPDF.
"""
import collections
import glob
import os
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.dont_write_bytecode = True
import verify_pdfa  # noqa: E402

PROFILE = "tests/fixtures/icc/TelcharTestCMYK.icc"
LEVELS = ["3b", "3u", "4"]
# At most so many pages of a file are compared.
MAX_PAGES = 12
# Files whose pages may look different, and why.
SIGNATURE = "the picture of a signature is removed with it"
SMOOTHING = "PDF/A forbids that an image asks viewers to smooth it"
PRIVATE = "MuPDF gives a character for private use for a copyright sign without font program"
EXPLAINED = {"signed.pdf": SIGNATURE, "signed-rules.pdf": SIGNATURE, "image-options.pdf": SMOOTHING,
             "T-REC-T.6-198811-I.pdf": PRIVATE}


def convert(job):
    path, level, output, fonts = job
    options = ["--level", level, *(word for font in fonts for word in ("--font", font))]

    def run():
        command = [verify_pdfa.TOOL, "to-pdfa", path, "--output", output, "--remove-signatures", "--decrypt",
                   "--password", "owner", *options]
        done = subprocess.run(command, capture_output=True, timeout=600)
        return done.returncode, (done.stdout + done.stderr).decode("utf-8", "replace").splitlines()

    code, lines = run()
    if any("only PDF/A-4f permits" in line or "FileAttachment" in line for line in lines):
        options[1] = "4f"
        code, lines = run()
    if any("with --cmyk" in line for line in lines):
        options += ["--cmyk", PROFILE]
        code, lines = run()
    return code, lines, options[1], PROFILE not in options and not fonts


def look(job):
    """What is different between two files, for MuPDF. `job[2]`: also colours."""
    import pymupdf
    pymupdf.TOOLS.mupdf_display_errors(False)
    new = pymupdf.open(job[1])
    try:
        old = pymupdf.open(job[0])
    except pymupdf.FileDataError:
        return None  # an encryption that MuPDF does not know
    if old.needs_pass:
        old.authenticate("owner")
    if len(old) != len(new):
        return f"{len(new)} pages instead of {len(old)}"
    step = max(1, len(old) // MAX_PAGES)
    for number in range(0, len(old), step):
        pages = old[number], new[number]
        if pages[0].get_text() != pages[1].get_text():
            return f"page {number + 1}: the text is different"
        if not job[2]:
            continue
        size = max(pages[0].rect.width, pages[0].rect.height, 1)
        matrix = pymupdf.Matrix(min(1.0, 900 / size), min(1.0, 900 / size))
        a, b = (page.get_pixmap(matrix=matrix, colorspace=pymupdf.csRGB, alpha=False) for page in pages)
        if (a.width, a.height) != (b.width, b.height):
            return f"page {number + 1}: the size is different"
        if a.samples != b.samples:
            worst = max(abs(x - y) for x, y in zip(a.samples, b.samples))
            count = sum(abs(x - y) > 8 for x, y in zip(a.samples, b.samples))
            if worst > 8:
                return f"page {number + 1}: {count} values are different, by up to {worst}"
    return None


def main(files):
    failures = 0
    fonts = []
    while files[:1] == ["--font"]:
        fonts.append(files[1])
        files = files[2:]
    files = files or sorted(glob.glob("examples/output/*.pdf"))
    with tempfile.TemporaryDirectory() as folder, ProcessPoolExecutor(verify_pdfa.PARALLEL) as processes:
        jobs = [(path, level, os.path.join(folder, f"{number}-{level}.pdf"), tuple(fonts))
                for level in LEVELS for number, path in enumerate(files)]
        with ThreadPoolExecutor(verify_pdfa.PARALLEL) as pool:
            results = list(pool.map(convert, jobs))
        written = [job for job, (code, _, _, _) in zip(jobs, results) if code == 0]
        tasks = [(job[0], job[2], same) for job, (code, _, _, same) in zip(jobs, results) if code == 0]
        differences = dict(zip(written, processes.map(look, tasks, chunksize=4)))
        for level in LEVELS:
            reasons = collections.Counter()
            own = [(job, result) for job, result in zip(jobs, results) if job[1] == level]
            good = [job for job, (code, _, _, _) in own if code == 0]
            theirs = {}
            for used in sorted({used for _, (code, _, used, _) in own if code == 0}):
                names = [job[2] for job, (code, _, other, _) in own if code == 0 and other == used]
                theirs.update(verify_pdfa.vera(used, names))
            for job, (code, lines, _, _) in own:
                name = os.path.basename(job[0])
                if code == 1:
                    kinds = {re.sub(r"^problem: ([^:]*):.*", r"\1", s) for s in lines if s.startswith("problem:")}
                    reasons.update(kinds)
                elif code != 0:
                    reasons[lines[-1] if lines else "no message"] += 1
                else:
                    rules = theirs.get(os.path.abspath(job[2]))
                    if rules is None or rules:
                        failures += 1
                        print(f"FAIL {name} as {level}: {rules}")
                    if differences[job] and name not in EXPLAINED:
                        failures += 1
                        print(f"FAIL {name} as {level}: {differences[job]}")
            print(f"{level}: {len(good)} of {len(files)} files converted; others: {dict(reasons)}")
    print("conversion ok" if not failures else f"{failures} failures")
    return failures


if __name__ == "__main__":
    sys.exit(1 if main(sys.argv[1:]) else 0)
