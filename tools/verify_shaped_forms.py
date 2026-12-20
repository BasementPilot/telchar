"""Compares the text of form fields with shaped text on pages (development
tool), for scripts whose letters join or change places, for text of both
directions, and for emoji.

Run from the repository root after
`cargo build --release -p telchar-document --example form_lines --example shaped_lines`:

    python -I tools/verify_shaped_forms.py [--show <folder>]

Each text is the value of a field, once in a new form and once filled in
later with the font that is in the file, or with another font if the fonts of
the form lack the rules (fonts with CFF outlines). MuPDF says which glyphs are
where. Words have to look like those on a page, which
`tools/verify_shaping.py` compares with HarfBuzz. Lines of several runs have to
consist of the words in the order that is given here. Both files have to pass
the checks of Telchar.
"""
import importlib.util
import os
import subprocess
import sys
import tempfile

import fitz

spec = importlib.util.spec_from_file_location("shaping", os.path.join(os.path.dirname(os.path.abspath(__file__)), "verify_shaping.py"))
shaping = importlib.util.module_from_spec(spec)
spec.loader.exec_module(shaping)

TARGET = os.environ.get("CARGO_TARGET_DIR", "target")
EXE = ".exe" if os.name == "nt" else ""
# Lines with the words that are shown from left to right.
MIXED = [
    ("Name: محمد علي 12", ["Name:", "12", "علي", "محمد"]),
    ("شارع الملك 25، الرياض", ["الرياض", "،", "25", "الملك", "شارع"]),
    ("שלום (PDF 2.0) עולם", ["עולם", "(PDF", "2.0)", "שלום"]),
]
# Fields do not kern text that needs no rules.
KERNED = [text for text in shaping.LATIN if "Việt" not in text]
# With colours of their own: alone, with a selector, and sequences.
EMOJI = ["A😀 🎉B", "❤️ ❤ ☺ ☺️ 1️⃣", "👍🏽 👩‍👩‍👧 👨‍👩‍👧‍👦 🧑🏿‍🚀 👩🏽‍❤️‍👨🏻 🏳️‍🌈"]
JOBS = [("arial.ttf", shaping.ARABIC, MIXED), ("segoeui.ttf", shaping.ARABIC + shaping.HEBREW, MIXED), ("tahoma.ttf", shaping.THAI, MIXED),
        ("times.ttf", shaping.HEBREW + KERNED, []), ("LeelawUI.ttf", shaping.SYLLABLES["KHMER"] + shaping.LAO, []),
        ("mmrtext.ttf", shaping.SYLLABLES["MYANMAR"], []), ("javatext.ttf", shaping.SYLLABLES["JAVANESE"], []),
        ("himalaya.ttf", shaping.SYLLABLES["TIBETAN"], []), ("seguiemj.ttf", EMOJI, [])]


def pictures(path, bake):
    """For each page, the places of the glyphs in thousandths of the font size,
    and a picture that has the leftmost glyph always at the same place."""
    out = []
    with fitz.open(path) as doc:
        if bake:
            doc.bake()
        for page in doc:
            # MuPDF reports further characters of a glyph without a number.
            glyphs = sorted((c[2] for span in page.get_texttrace() for c in span["chars"] if c[1] >= 0), key=lambda p: p[0])
            if not glyphs:
                out.append(([], None))
                continue
            x, y = glyphs[0]
            box = fitz.IRect(0, 0, int(glyphs[-1][0] - x) + 400, 400)
            matrix = fitz.Matrix(1, 0, 0, 1, 150 - x, 250 - y)
            page_list = page.get_displaylist()
            pixmap = fitz.Pixmap(fitz.csGRAY, box, 0)
            pixmap.clear_with(255)
            fitz.mupdf.fz_run_display_list(
                page_list.this, fitz.mupdf.fz_new_draw_device(fitz.mupdf.FzMatrix(), pixmap.this), fitz.mupdf.FzMatrix(*matrix),
                fitz.mupdf.FzRect(fitz.mupdf.FzRect.Fixed_INFINITE), fitz.mupdf.FzCookie())
            out.append(([((p[0] - x) * 10, (y - p[1]) * 10) for p in glyphs], pixmap))
    return out


def differs(found, expected):
    """What is different on two pages."""
    if expected[1] is None:
        return ""
    if found[1] is None:
        return "nothing"
    # Glyphs at the same x are in any order.
    key = lambda p: (round(p[0] / 4), p[1])
    # Some glyphs look like several others, such as the Thai vowel am.
    is_same = len(found[0]) == len(expected[0])
    for a, b in zip(sorted(found[0], key=key), sorted(expected[0], key=key)):
        if is_same and max(abs(a[0] - b[0]), abs(a[1] - b[1])) > 2 * shaping.TOLERANCE + 0.1 * len(expected[0]):
            return f"places {a} {b}"
    width = min(found[1].width, expected[1].width)
    rows = [(p.samples[r * p.stride:r * p.stride + width] for r in range(p.height)) for p in (found[1], expected[1])]
    wrong = sum(abs(a - b) > 128 for ours, theirs in zip(*rows) if ours != theirs for a, b in zip(ours, theirs))
    ink = sum(b < 128 for b in expected[1].samples)
    return f"{wrong} pixels of {ink}" if wrong > ink / 200 else ""


def run(example, *arguments):
    command = [os.path.join(TARGET, "release", "examples", example + EXE), *arguments]
    result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
    if result.returncode:
        raise SystemExit(f"{arguments}: {result.stderr}")
    return result.stdout.splitlines()


def compare(name, path, texts, mixed, folder, fallback):
    words = sorted({word for text in texts for word in text.split()} | {w for _, parts in mixed for w in parts})
    lines = words + [line for line, _ in mixed]
    file = {key: os.path.join(folder, f"{name}-{key}") for key in ("text.txt", "page.pdf", "new.pdf", "filled.pdf")}
    with open(file["text.txt"], "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))
    run("shaped_lines", path, file["text.txt"], file["page.pdf"])
    problems = run("form_lines", path, file["text.txt"], file["new.pdf"], file["filled.pdf"], *["fallback"] * fallback)
    expected = pictures(file["page.pdf"], False)
    count = 0
    for key in ("new.pdf", "filled.pdf"):
        found = pictures(file[key], True)
        for i, word in enumerate(words):
            problem = differs(found[i], expected[i])
            if problem:
                problems.append(f"{key} {word!a}: {problem}")
            count += not problem
        for i, (line, parts) in enumerate(mixed, len(words)):
            # Each word is at the place of its first glyph; spaces are between.
            rest = [x for x, _ in found[i][0]]
            at = 0.0
            for part in parts:
                own = [x for x, _ in expected[words.index(part)][0]]
                start = next((x for x in rest if x >= at - 5 and all(any(abs(x + o - r) < 6 for r in rest) for o in own)), None)
                if start is None:
                    problems.append(f"{key} {line!a}: {part!a} is not at its place")
                    break
                at = start + own[-1] + 1
            else:
                count += 1
    return count, problems


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    good = True
    with tempfile.TemporaryDirectory() as temporary:
        folder = sys.argv[2] if sys.argv[1:2] == ["--show"] else temporary
        jobs = [(name, os.path.join(shaping.WINDOWS, name), texts, mixed, False) for name, texts, mixed in JOBS]
        jobs = [job for job in jobs if os.path.exists(job[1])]
        for script, texts in shaping.SYLLABLES.items():
            path = os.path.join(temporary, script + ".otf")
            with open(path, "wb") as f:
                f.write(fitz.Font(ordering=-1, script=getattr(fitz.mupdf, f"UCDN_SCRIPT_{script}")).buffer)
            with open(path, "rb") as f:
                jobs.append((script, path, texts, [], f.read(4) == b"OTTO"))
        for name, path, texts, mixed, fallback in jobs:
            count, problems = compare(name, path, texts, mixed, folder, fallback)
            good &= not problems
            print("FAIL" if problems else "ok  ", name, count, "texts", "with a fallback font" * fallback)
            print("\n".join(problems[:4])[:1500] + "\n" if problems else "", end="")
    sys.exit(not good)


if __name__ == "__main__":
    main()
