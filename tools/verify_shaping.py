"""Compares the glyphs of shaped text with MuPDF, which uses HarfBuzz
(development tool).

Run from the repository root after
`cargo build --release -p telchar-fonts --example dump_shape`:

    python -I tools/verify_shaping.py [<font file> <text>...]

Without further arguments, the font TelcharTestLayout.ttf and some texts are
compared.
"""
import io
import os
import re
import subprocess
import sys
import tempfile

import fitz

TARGET = os.environ.get("CARGO_TARGET_DIR", "target")
TEXTS = ["fi ffi ffii", "abc ab cab c", "tx xt ttxx", "b a b", "(a) lx",
         "ببب بب ب", "لا بلا", "لَا",
         "بَب (ب) ب", "بـ ـب", "ابا"]


def harfbuzz(path, text):
    """The glyphs that MuPDF writes for a line of text."""
    with open(path, "rb") as f:
        archive = fitz.Archive()
        archive.add(f.read(), "font.bin")
    css = '@font-face {font-family: test; src: url(font.bin);} body {font-family: test; font-size: 8px;}'
    escaped = text.replace("&", "&amp;").replace("<", "&lt;")
    story = fitz.Story(html=f"<body><p>{escaped}</p></body>", user_css=css, archive=archive)
    out = io.BytesIO()
    writer = fitz.DocumentWriter(out)
    device = writer.begin_page(fitz.Rect(0, 0, 5000, 200))
    story.place(fitz.Rect(10, 10, 4990, 190))
    story.draw(device)
    writer.end_page()
    writer.close()
    with fitz.open("pdf", out.getvalue()) as doc:
        content = doc[0].read_contents().decode("latin-1")
        shown = re.findall(r"<([0-9A-Fa-f]+)>", content)
    codes = "".join(shown)
    return [int(codes[i:i + 4], 16) for i in range(0, len(codes), 4)]


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "tests/fixtures/fonts/TelcharTestLayout.ttf"
    texts = sys.argv[2:] or TEXTS
    handle, name = tempfile.mkstemp(suffix=".txt")
    with os.fdopen(handle, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(texts))
    command = [os.path.join(TARGET, "release", "examples", "dump_shape"), path, name]
    lines = subprocess.run(command, capture_output=True, text=True, check=True).stdout.splitlines()
    os.remove(name)
    ok = True
    for text, line in zip(texts, lines):
        theirs = harfbuzz(path, text)
        ours = [int(g) for g in line.split()] if not line.startswith("error") else line
        same = sorted(ours) == sorted(theirs) if isinstance(ours, list) else False
        # MuPDF shows text from right to left beginning with the first letter.
        exact = ours in (theirs, theirs[::-1])
        ok &= same
        print("ok  " if exact else "ok (other order)" if same else "FAIL", ascii(text), "" if exact else f"{ours} / {theirs}")
    sys.exit(not ok)


main()
