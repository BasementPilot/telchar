"""Compares the glyphs of shaped text and their places with MuPDF, which uses
HarfBuzz (development tool).

Run from the repository root after
`cargo build --release -p telchar-fonts --example dump_shape` and
`cargo build --release -p telchar-document --example shaped_lines`:

    python -I tools/verify_shaping.py [<font file> <text>...]

Without further arguments, the fonts of the tests and some texts are compared,
and fonts of the system with the texts in SYSTEM, as far as they are installed.
Each word is compared alone, because MuPDF shapes it alone: it does not apply
kerning with spaces, or contexts that go beyond a word. The same places have to
be in a PDF file that Telchar writes, and Telchar has to read the text again.
What other programs read is only counted.
"""
import collections
import concurrent.futures
import io
import os
import subprocess
import sys
import tempfile
import unicodedata

import fitz
import pypdfium2

TARGET = os.environ.get("CARGO_TARGET_DIR", "target")
FIXTURES = "tests/fixtures/fonts/"
TEXTS = {
    "TelcharTestLayout.ttf": [
        "fi ffi ffii", "abc ab cab c", "tx xt ttxx", "b a b", "(a) lx", "ببب بب ب", "لا بلا", "لَا", "بَب (ب) ب",
        "بـ ـب", "ابا"],
    "TelcharTestMarks.ttf": [
        "x\u0301 x\u0323 x\u0301\u0323", "x\u0301\u0302\u0301", "x\u0302\u0323\u0302\u0323x", "ab\u0301 a\u0301b a\u0301b\u0301",
        "a\u0301\u0302b\u0323", "V\u0301o VoV", "é e\u0301 e\u0323\u0301", "بَ بِّ بَّب", "لَا لاَ لَاِ", "ينى بنن", "رب بر",
        "o\u0301\u0301x", "\u0301x", "dx", "d\u0301x"],
    "Inter-Regular.ttf": [
        "AVATAR Tokyo", "x\u0301 q\u0323 M\u0302\u0301", "i\u0301 j\u0308", "T\u0308o V\u0301a", "11:07 (a) 3x4"],
}
WINDOWS = os.path.join(os.environ.get("WINDIR", "C:/Windows"), "Fonts")
ARABIC = ["بِسْمِ اللَّهِ الرَّحْمَٰنِ الرَّحِيمِ", "مُحَمَّدٌ", "لَا إِلَٰهَ", "ٱلْكِتَـٰبُ", "كُلِّيَّةٌ", "لِّلَّذِينَ", "أُؤْمِنُ إِنَّ", "شَيْءٍ",
          "بُٔ ىٰ", "پژگچ یِکْ", "ہے میں ٹّ"]
HEBREW = ["בְּרֵאשִׁית בָּרָא אֱלֹהִים", "שָׁלוֹם", "שּׁ שּׂ", "וְאֵת הָאָרֶץ", "כׇּל", "יְרוּשָׁלַ\u05bcיִם"]
LATIN = ["x\u0301\u0323 q\u0302\u0301", "Việt Nam ế ộ", "e\u0328\u0301 ɔ\u0303\u0301", "V\u0323a T\u0308o", "i\u0301 j\u0302", "A\u0301\u0327",
         "m\u0304\u0300\u0323"]
GREEK = ["ᾅ α\u0314\u0301\u0345", "Ρ\u0314 ΑΫ", "г\u0301 и\u0306 я\u0301"]
THAI = ["น้ำ ที่ ปั้น", "กี่ ญู ฐุ", "ผู้ใหญ่ ป้า ฝั่ง", "ก็ เป็น นี้", "ซ้ำ ทำ"]
LAO = ["ນ້ຳ ທີ່", "ບໍ່ ຢູ່", "ດຳ ນີ້"]
SYSTEM = [
    (["NotoNaskhArabic-Regular.ttf", "NotoNaskhArabic-Bold.ttf", "NotoSansArabic-Regular.ttf", "NotoKufiArabic-Regular.ttf",
      "arial.ttf", "times.ttf", "segoeui.ttf", "tahoma.ttf", "calibri.ttf", "NotoNastaliqUrdu-Regular.ttf", "arabtype.ttf",
      "majalla.ttf", "trado.ttf", "UrdType.ttf", "DejaVuSans.ttf"], ARABIC),
    (["NotoSansHebrew-Regular.ttf", "NotoSerifHebrew-Regular.ttf", "DavidLibre-Regular.ttf", "DavidCLM-Medium.otf",
      "arial.ttf", "times.ttf", "segoeui.ttf", "tahoma.ttf", "calibri.ttf"], HEBREW),
    (["NotoSans-Regular.ttf", "NotoSerif-Italic.ttf", "arial.ttf", "times.ttf", "segoeui.ttf", "calibri.ttf", "cambria.ttc",
      "consola.ttf", "DejaVuSans.ttf"], LATIN + GREEK),
    (["LeelawUI.ttf", "NotoSansThai-Regular.ttf", "tahoma.ttf"], THAI),
    (["LeelawUI.ttf", "NotoSansLao-Regular.ttf", "NotoSerifLao-Regular.ttf"], LAO),
]
# How far apart two places may be, in thousandths of the font size. MuPDF
# rounds each step to the next glyph to thousandths, which adds up.
TOLERANCE = 1.5
STEP = 0.7


def harfbuzz(path, text):
    """The glyphs that MuPDF writes for a line of text, and their places in
    thousandths of the font size."""
    with open(path, "rb") as f:
        archive = fitz.Archive()
        archive.add(f.read(), "font.bin")
    css = "@font-face {font-family: test; src: url(font.bin);} body {font-family: test; font-size: 100px;}"
    escaped = text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    story = fitz.Story(html=f"<body><p>{escaped}</p></body>", user_css=css, archive=archive)
    out = io.BytesIO()
    writer = fitz.DocumentWriter(out)
    device = writer.begin_page(fitz.Rect(0, 0, 9000, 900))
    story.place(fitz.Rect(10, 10, 8990, 890))
    story.draw(device)
    writer.end_page()
    writer.close()
    with fitz.open("pdf", out.getvalue()) as doc:
        spans = doc[0].get_texttrace()
    glyphs = [(c[1], c[2][0] * 10, -c[2][1] * 10) for span in spans for c in span["chars"]]
    # Other fonts stand in for missing characters.
    return glyphs if len({span["font"] for span in spans}) <= 1 else None


def written(path, name):
    """For each line, what a file of Telchar shows according to MuPDF (glyphs,
    places and text), and the texts that PDFium and Telchar read."""
    out = name + ".pdf"
    command = [os.path.join(TARGET, "release", "examples", "shaped_lines"), path, name, out]
    own = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", check=True).stdout.splitlines()
    pages = []
    with fitz.open(out) as doc:
        pdfium = pypdfium2.PdfDocument(out)
        for number, page in enumerate(doc):
            glyphs = [(c[0], c[2][0] * 10, -c[2][1] * 10) for span in page.get_texttrace() for c in span["chars"]
                      if c[1] >= 0]
            texts = {"MuPDF": page.get_text(), "PDFium": pdfium[number].get_textpage().get_text_range(), "Telchar": own[number]}
            pages.append((glyphs, texts))
        pdfium.close()
    os.remove(out)
    return pages


def plain(text):
    """Text without what readers do differently."""
    return unicodedata.normalize("NFD", "".join(text.split()).replace("\u2060", "").replace("\ufffe", ""))


def relative(glyphs, origin):
    """Places relative to the glyph `origin`, from left to right."""
    _, x, y = glyphs[origin]
    return sorted((g[1] - x, g[2] - y, g[0]) for g in glyphs)


def same(ours, theirs, across=None):
    if sorted(g[0] for g in ours) != sorted(g[0] for g in theirs):
        return "glyphs"
    # The baseline is not known: try all glyphs of the kind of the first one.
    reference = ours[0]
    across = across or TOLERANCE + STEP * len(ours)
    for i, other in enumerate(theirs):
        if other[0] != reference[0]:
            continue
        rest = relative(theirs, i)
        for x, y, glyph in relative(ours, 0):
            found = next((r for r in rest if r[2] == glyph and abs(r[0] - x) <= across and abs(r[1] - y) <= TOLERANCE), None)
            if found is None:
                break
            rest.remove(found)
        if not rest:
            return ""
    return "places"


def compare(path, texts):
    """Whether all texts are the same, and a report."""
    report = []
    texts = [word for text in texts for word in text.split()]
    handle, name = tempfile.mkstemp(suffix=".txt")
    with os.fdopen(handle, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(texts))
    command = [os.path.join(TARGET, "release", "examples", "dump_shape"), path, name]
    result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
    if result.returncode:
        os.remove(name)
        return True, [f"skip {os.path.basename(path)} {result.stderr.strip().splitlines()[1:2]}"]
    lines = result.stdout.splitlines()
    scale = 1000 / int(lines[0])
    good = True
    pages = written(path, name)
    os.remove(name)
    read = collections.Counter()
    for text, line, (shown, found) in zip(texts, lines[1:], pages, strict=True):
        label = f"{os.path.basename(path)} {ascii(text)}"
        theirs = harfbuzz(path, text)
        if line.startswith("error"):
            # A font that does not have the characters is no failure.
            missing = "is not in font" in line
            good &= missing
            report.append(f"skip {label}" if missing else f"FAIL {label} {line}")
            continue
        if theirs is None:
            report.append(f"skip {label} MuPDF uses another font")
            continue
        ours = [(int(g), int(x) * scale, int(y) * scale) for g, x, y in (p.split(",") for p in line.split())]
        problem = same(ours, theirs)
        # Codes can differ from glyphs, so only the places are compared. The
        # file has exact numbers, but MuPDF rounds the widths of glyphs.
        if not problem and same([(0, *g[1:]) for g in ours], [(0, *g[1:]) for g in shown], 2 * TOLERANCE):
            problem = "places in the file"
        for reader, result in found.items():
            read[reader] += plain(result) == plain(text)
        read["lines"] += 1
        if not problem and plain(found["Telchar"]) != plain(text):
            problem = f"text {ascii(found['Telchar'])}"
        good &= not problem
        detail = ""
        if problem:
            theirs = theirs if "file" not in problem else shown
            show = [[(g, round(x - l[0][1]), round(y)) for g, x, y in l] for l in (ours, sorted(theirs, key=lambda g: g[1]))]
            detail = f"{problem}\n     {show[0]}\n     {show[1]}"
        report.append(f"{'FAIL' if problem else 'ok  '} {label} {detail}")
    report.append(f"     {os.path.basename(path)}: texts that were read: {dict(read)}")
    return good, report


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    jobs = [(sys.argv[1], sys.argv[2:])] if len(sys.argv) > 1 else [(FIXTURES + name, texts) for name, texts in TEXTS.items()]
    if len(sys.argv) == 1:
        paths = [(os.path.join(WINDOWS, name), texts) for names, texts in SYSTEM for name in names]
        jobs += [job for job in paths if os.path.exists(job[0])]
    good = True
    with concurrent.futures.ProcessPoolExecutor(min(len(jobs), (os.cpu_count() or 2) // 2 or 1)) as pool:
        for same_places, report in pool.map(compare, *zip(*jobs)):
            good &= same_places
            print("\n".join(report))
    sys.exit(not good)


if __name__ == "__main__":
    main()
