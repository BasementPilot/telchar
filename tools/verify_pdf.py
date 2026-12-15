"""Independent verification of generated PDFs (development tool only).

Not part of the Rust build: Telchar has zero dependencies. This script uses
MuPDF (PyMuPDF) and pypdf, if installed, as third-party readers to confirm
that generated files open without repairs and render.

usage: python -I tools/verify_pdf.py <out-dir-for-png> <file.pdf>...
exit code 0 when every file passes.
"""
import os
import sys

def main() -> int:
    import fitz  # PyMuPDF
    from pypdf import PdfReader
    out_dir, files = sys.argv[1], sys.argv[2:]
    os.makedirs(out_dir, exist_ok=True)
    failed = False
    for path in files:
        fitz.TOOLS.reset_mupdf_warnings()
        doc = fitz.open(path)
        problems = []
        if doc.is_repaired:
            problems.append("MuPDF had to repair the file")
        for i, page in enumerate(doc):
            page.get_text()
            pix = page.get_pixmap(dpi=60)
            pix.save(os.path.join(out_dir, f"{os.path.basename(path)}-p{i + 1}.png"))
        warnings = fitz.TOOLS.mupdf_warnings()
        if warnings:
            problems.append("MuPDF warnings: " + warnings.replace("\n", "; "))
        try:
            reader = PdfReader(path, strict=True)
            n = len(reader.pages)
            for p in reader.pages:
                p.extract_text()
        except Exception as e:  # noqa: BLE001
            # pypdf 4 cannot read inline images whose colour space is an array,
            # which 8.9.7 permits for palettes.
            if isinstance(e, TypeError) and str(e) == "unhashable type: 'ArrayObject'":
                n = "cannot read the text: inline image with a palette"
            else:
                problems.append(f"pypdf strict: {e}")
                n = "?"
        status = "FAIL" if problems else "ok"
        failed |= bool(problems)
        print(f"{status:4} {path}: {doc.page_count} pages (pypdf {n})")
        for p in problems:
            print("     " + p)
    return 1 if failed else 0

if __name__ == "__main__":
    sys.exit(main())
