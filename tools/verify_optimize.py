"""Independent check of files made smaller (development tool only).

`telchar optimize` is applied to all examples, or to the files on the command
line. MuPDF draws each page of the old and of the new file: without
`--max-dpi`, all pixels, the text and the links shall be the same. With it,
pages may differ a little (fine stripes the most), and pypdf reads the sizes of the images.
Pillow, which uses libjpeg, reads the photos that Telchar encoded.

usage: cargo build -p telchar-cli
       python -I tools/verify_optimize.py [<file.pdf>...]
"""
import concurrent.futures
import glob
import io
import pathlib
import subprocess
import sys
import tempfile

import fitz
import pypdf
from PIL import Image, ImageChops, ImageStat

TOOL = str(pathlib.Path("target/debug/telchar.exe" if sys.platform == "win32" else "target/debug/telchar").absolute())
fitz.TOOLS.mupdf_display_errors(False)
fitz.TOOLS.mupdf_display_warnings(False)
DPI = 72
MOST_PAGES = 40


def run(*arguments):
    return subprocess.run([TOOL, *map(str, arguments)], capture_output=True, encoding="utf-8")


def picture(page):
    pixels = page.get_pixmap(dpi=60, alpha=False)
    return Image.frombytes("RGB", (pixels.width, pixels.height), pixels.samples)


def check(path, folder):
    """A line about the file, and what is wrong."""
    name = pathlib.Path(path).name
    size = pathlib.Path(path).stat().st_size
    small, reduced = folder / f"{name}.small.pdf", folder / f"{name}.reduced.pdf"
    faults = []
    try:
        old = fitz.open(path)
    except fitz.FileDataError:
        return f"{name}: MuPDF cannot open it, not compared", []
    if old.needs_pass or old.is_encrypted:
        return f"{name}: encrypted, not compared", []
    options = ["--remove-signatures"]
    result = run("optimize", path, "--output", small, *options)
    if result.returncode != 0:
        return f"{name}: refused: {ascii(result.stderr.strip())}", ["refused"]
    limited = run("optimize", path, "--output", reduced, "--max-dpi", DPI, *options)
    if limited.returncode != 0:
        return f"{name}: refused: {ascii(limited.stderr.strip())}", ["refused with --max-dpi"]
    had_faults = run("check", path).returncode
    # Visible signatures are gone, and so is their text.
    is_signed = b"/ByteRange" in pathlib.Path(path).read_bytes()
    for standard in ["pdfa", "pdfx", "pdfua"]:
        if run(standard, path).returncode == 0:
            faults += [f"{file.name} breaks rules of {standard}" for file in [small, reduced]
                       if run(standard, file).returncode != 0]
    greatest = 0.0
    for file in [small, reduced]:
        if run("check", file).returncode > had_faults:
            faults.append(f"telchar check finds problems in {file.name}")
        new = fitz.open(file)
        if new.page_count != old.page_count:
            faults.append(f"{new.page_count} pages instead of {old.page_count}")
            continue
        for number in range(min(old.page_count, MOST_PAGES)):
            before, after = old[number], new[number]
            if is_signed:
                continue
            if before.get_text() != after.get_text():
                faults.append(f"the text of page {number + 1} differs in {file.name}")
            if len(before.get_links()) != len(after.get_links()):
                faults.append(f"the links of page {number + 1} differ")
            difference = ImageChops.difference(picture(before), picture(after))
            if file == small and difference.getbbox():
                faults.append(f"page {number + 1} looks different")
            mean = max(ImageStat.Stat(difference).mean)
            greatest = max(greatest, mean)
            if mean > 6:
                faults.append(f"page {number + 1} looks very different with --max-dpi: {mean:.1f}")
        new.close()
    old.close()
    photos = 0
    try:
        with fitz.open(reduced) as new:
            for xref in range(1, new.xref_length()):
                if new.xref_get_key(xref, "Filter")[1] == "/DCTDecode":
                    Image.open(io.BytesIO(new.xref_stream_raw(xref))).load()
                    photos += 1
        pypdf.PdfReader(small, strict=True)
    except Exception as error:  # noqa: BLE001
        faults.append(f"cannot be read: {ascii(error)[:200]}")
    percent = [100 * file.stat().st_size / size for file in [small, reduced]]
    count = [line for line in limited.stdout.splitlines() if line.startswith("images reduced")]
    count += [line for line in limited.stdout.splitlines() if "font" in line and not line.endswith(" 0")]
    line = (f"{name}: {size} bytes, {percent[0]:.0f} %, with --max-dpi {percent[1]:.0f} % ({'; '.join(count)}; "
            f"mean difference {greatest:.2f}; photos read: {photos})")
    return line, faults


def main():
    files = sys.argv[1:] or sorted(glob.glob("examples/output/*.pdf"))
    failed = 0
    with tempfile.TemporaryDirectory() as folder, concurrent.futures.ProcessPoolExecutor(6) as pool:
        tasks = [pool.submit(check, file, pathlib.Path(folder)) for file in files]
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
