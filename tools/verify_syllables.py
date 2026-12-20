"""Compares made-up words of scripts whose letters change places with a
HarfBuzz library (development tool).

Run from the repository root after
`cargo build --release -p telchar-fonts --example dump_shape`:

    HARFBUZZ=<libharfbuzz> python -I tools/verify_syllables.py [<script or font file>...]

`HARFBUZZ` is the path of a shared library (harfbuzz.dll, libharfbuzz.so.0);
the results in ADR 0048 are those of version 11.3.3. The fonts are those that
MuPDF contains and some of Windows, as far as they are installed. For each one,
the program makes `WORDS` words that could exist (letters, joined letters and
signs), and as many random sequences of characters, also with joiners, which
must not fail. `SEED` changes them.

Words must have the same glyphs and places. Random sequences must have the same
glyphs, up to the share in RANDOM. The known differences are explained in
ADR 0048. Scripts with fonts without rules are not compared.
"""
import collections
import concurrent.futures
import ctypes
import io
import os
import random
import subprocess
import sys
import tempfile
import unicodedata

import fitz
from fontTools.ttLib import TTFont

TARGET = os.environ.get("CARGO_TARGET_DIR", "target")
WINDOWS = os.path.join(os.environ.get("WINDIR", "C:/Windows"), "Fonts")
WORDS = int(os.environ.get("WORDS", "3000"))
RANDOM = 97
SCRIPTS = {
    "DEVANAGARI": ((0x900, 0x97F),), "BENGALI": ((0x980, 0x9FF),), "GURMUKHI": ((0xA00, 0xA7F),),
    "GUJARATI": ((0xA80, 0xAFF),), "ORIYA": ((0xB00, 0xB7F),), "TAMIL": ((0xB80, 0xBFF),), "TELUGU": ((0xC00, 0xC7F),),
    "KANNADA": ((0xC80, 0xCFF),), "MALAYALAM": ((0xD00, 0xD7F),), "SINHALA": ((0xD80, 0xDFF),),
    "TIBETAN": ((0xF00, 0xFFF),), "MYANMAR": ((0x1000, 0x109F), (0xA9E0, 0xA9FF), (0xAA60, 0xAA7F)),
    "KHMER": ((0x1780, 0x17FF),), "LIMBU": ((0x1900, 0x194F),), "BUGINESE": ((0x1A00, 0x1A1F),),
    "BALINESE": ((0x1B00, 0x1B7F),), "BATAK": ((0x1BC0, 0x1BFF),), "LEPCHA": ((0x1C00, 0x1C4F),),
    "JAVANESE": ((0xA980, 0xA9DF),), "CHAM": ((0xAA00, 0xAA5F),), "MEETEI_MAYEK": ((0xAAE0, 0xAAFF), (0xABC0, 0xABFF)),
    "KAITHI": ((0x11080, 0x110CF),), "CHAKMA": ((0x11100, 0x1114F),), "SHARADA": ((0x11180, 0x111DF),),
    "SYRIAC": ((0x700, 0x74F), (0x860, 0x86F)), "HANGUL": ((0x1100, 0x11FF), (0xA960, 0xA97C), (0xD7B0, 0xD7FB)),
    "MONGOLIAN": ((0x1820, 0x1878), (0x180B, 0x180E)), "PHAGS_PA": ((0xA840, 0xA873),), "HANUNOO": ((0x1720, 0x1734),),
    "BUHID": ((0x1740, 0x1753),), "TAGBANWA": ((0x1760, 0x1773),), "TAI_LE": ((0x1950, 0x1974),),
    "KAYAH_LI": ((0xA900, 0xA92D),), "TAI_VIET": ((0xAA80, 0xAADF),), "KHAROSHTHI": ((0x10A00, 0x10A5F),),
    "BRAHMI": ((0x11000, 0x1107F),), "MAHAJANI": ((0x11150, 0x11176),), "KHOJKI": ((0x11200, 0x11241),),
    "MULTANI": ((0x11280, 0x112A9),), "KHUDAWADI": ((0x112B0, 0x112F9),), "SIDDHAM": ((0x11580, 0x115DD),),
    "MODI": ((0x11600, 0x11659),), "TAKRI": ((0x11680, 0x116C9),), "AHOM": ((0x11700, 0x11746),),
    "DOGRA": ((0x11800, 0x1183B),), "DIVES_AKURU": ((0x11900, 0x11959),), "NANDINAGARI": ((0x119A0, 0x119E4),),
    "ZANABAZAR_SQUARE": ((0x11A00, 0x11A47),), "SOYOMBO": ((0x11A50, 0x11AA2),), "BHAIKSUKI": ((0x11C00, 0x11C6C),),
    "MARCHEN": ((0x11C70, 0x11CB6),), "MASARAM_GONDI": ((0x11D00, 0x11D59),), "GUNJALA_GONDI": ((0x11D60, 0x11DA9),),
    "MAKASAR": ((0x11EE0, 0x11EF8),), "KAWI": ((0x11F00, 0x11F59),), "MIAO": ((0x16F00, 0x16F9F),),
    "NKO": ((0x7C0, 0x7FD),), "MANDAIC": ((0x840, 0x85E),), "HANIFI_ROHINGYA": ((0x10D00, 0x10D27),),
    "ADLAM": ((0x1E900, 0x1E95F),), "MANICHAEAN": ((0x10AC0, 0x10AF6),), "SOGDIAN": ((0x10F30, 0x10F59),), "OLD_UYGHUR": ((0x10F70, 0x10F89),),
    "CHORASMIAN": ((0x10FB0, 0x10FCB),), "PSALTER_PAHLAVI": ((0x10B80, 0x10BAF),),
    "GRANTHA": ((0x11300, 0x1137F),), "NEWA": ((0x11400, 0x1147F),), "TIRHUTA": ((0x11480, 0x114DF),),
}
SYSTEM = {
    "Nirmala.ttc": "DEVANAGARI BENGALI GURMUKHI GUJARATI ORIYA TAMIL TELUGU KANNADA MALAYALAM SINHALA CHAKMA MEETEI_MAYEK",
    "LeelawUI.ttf": "KHMER BUGINESE", "mmrtext.ttf": "MYANMAR",
    "seguihis.ttf": "SYRIAC", "malgun.ttf": "HANGUL", "monbaiti.ttf": "MONGOLIAN", "phagspa.ttf": "PHAGS_PA", "taile.ttf": "TAI_LE", "himalaya.ttf": "TIBETAN", "javatext.ttf": "JAVANESE",
}
# The MuPDF font for this script has no rules for it.
WITHOUT_RULES = {"BUGINESE", "ZANABAZAR_SQUARE"}


class Info(ctypes.Structure):
    _fields_ = [(name, ctypes.c_uint) for name in ("glyph", "mask", "cluster", "a", "b")]


class Position(ctypes.Structure):
    _fields_ = [(name, ctypes.c_int) for name in ("x_advance", "y_advance", "x_offset", "y_offset", "other")]


class HarfBuzz:
    """The few functions that are needed."""

    def __init__(self, path):
        if hasattr(os, "add_dll_directory"):
            os.add_dll_directory(os.path.dirname(os.path.abspath(path)))
        self.library = ctypes.CDLL(path)
        pointer = ctypes.c_void_p
        for name in ["blob_create", "face_create", "font_create", "buffer_create", "buffer_get_glyph_infos",
                     "buffer_get_glyph_positions", "version_string"]:
            getattr(self.library, f"hb_{name}").restype = ctypes.c_char_p if name == "version_string" else pointer

    def call(self, name, *arguments):
        return getattr(self.library, f"hb_{name}")(*arguments)

    def shape(self, data, texts):
        """Glyphs and places of each text."""
        blob = ctypes.c_void_p(self.call("blob_create", data, len(data), 1, None, None))
        face = ctypes.c_void_p(self.call("face_create", blob, 0))
        font = ctypes.c_void_p(self.call("font_create", face))
        buffer = ctypes.c_void_p(self.call("buffer_create"))
        for text in texts:
            encoded = text.encode()
            self.call("buffer_reset", buffer)
            self.call("buffer_add_utf8", buffer, encoded, len(encoded), 0, len(encoded))
            # Joiners that remain are removed, not shown as spaces.
            self.call("buffer_set_flags", buffer, 8)
            self.call("buffer_guess_segment_properties", buffer)
            self.call("shape", font, buffer, None, 0)
            count = self.call("buffer_get_length", buffer)
            infos = ctypes.cast(self.call("buffer_get_glyph_infos", buffer, None), ctypes.POINTER(Info))
            places = ctypes.cast(self.call("buffer_get_glyph_positions", buffer, None), ctypes.POINTER(Position))
            glyphs, x = [], 0
            for i in range(count):
                glyphs.append((infos[i].glyph, x + places[i].x_offset, places[i].y_offset))
                x += places[i].x_advance
            yield glyphs
        for kind, handle in [("buffer", buffer), ("font", font), ("face", face), ("blob", blob)]:
            self.call(f"{kind}_destroy", handle)


def normal(text):
    """Letters with their marks composed, except those for which Unicode has
    only divided forms. HarfBuzz does not always do that."""
    return "".join(unicodedata.normalize("NFC", c) if len(unicodedata.normalize("NFD", c)) == 1
                   else unicodedata.normalize("NFD", c) if unicodedata.category(c) == "Lo" else c for c in text)


def made_up(characters, is_word, rng):
    """One or two syllables, or a random sequence."""
    letters = [c for c in characters if unicodedata.category(c) == "Lo"]
    letters = letters or [c for c in characters if unicodedata.category(c)[0] == "L"]
    marks = [c for c in characters if unicodedata.category(c)[0] == "M"]
    joining = [c for c in marks if unicodedata.combining(c) == 9]
    signs = [c for c in marks if c not in joining]
    ra = [c for c in letters if unicodedata.name(c, "").endswith(" LETTER RA")]
    chance = lambda share: rng.random() < share
    text = ""
    for _ in range(rng.randint(1, 2)):
        if not is_word:
            for _ in range(rng.randint(1, 5)):
                text += rng.choice(rng.choices([letters, joining or letters, signs or letters, "\u200c\u200d", characters],
                                               [35, 20, 30, 8, 7])[0])
            continue
        if ra and joining and chance(0.2):
            text += ra[0] + joining[0]
        text += rng.choice(letters)
        while joining and chance(0.45):
            text += joining[0] + rng.choice(ra if ra and chance(0.3) else letters)
        for share in (0.6, 0.25):
            if signs and chance(share):
                text += rng.choice(signs)
        if joining and chance(0.1):
            text += joining[0]
    return normal(text)


def compare(library, name, path, script):
    """Whether a font is right, and a report."""
    with open(path, "rb") as f:
        data = f.read()
    characters = TTFont(io.BytesIO(data), fontNumber=0, lazy=True).getBestCmap()
    characters = [chr(c) for first, last in SCRIPTS[script] for c in range(first, last + 1)
                  if c in characters and unicodedata.category(chr(c)) != "Cn"]
    good, report = True, []
    if not any(unicodedata.category(c)[0] == "L" for c in characters):
        return True, [f"---- {name} has no letters of {script}"]
    for kind in ("words", "random"):
        rng = random.Random(name + script + kind + os.environ.get("SEED", ""))
        texts = [made_up(characters, kind == "words", rng) for _ in range(WORDS)]
        with tempfile.TemporaryDirectory() as folder:
            lines = os.path.join(folder, "texts.txt")
            with open(lines, "w", encoding="utf-8", newline="\n") as f:
                f.write("\n".join(texts))
            command = [os.path.join(TARGET, "release", "examples", "dump_shape"), path, lines] + ["0"] * path.lower().endswith(".ttc")
            ours = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", check=True)
        counts, first = collections.Counter(), {}
        for text, line, theirs in zip(texts, ours.stdout.splitlines()[1:], library.shape(data, texts), strict=True):
            own = [] if line.startswith("error") else [tuple(map(int, g.split(","))) for g in line.split()]
            result = "places"
            if [g[0] for g in own] != [g[0] for g in theirs]:
                result = "glyphs"
            elif all(abs(a[1] - b[1]) < 2 and abs(a[2] - b[2]) < 2 for a, b in zip(own, theirs)):
                result = "same"
            counts[result] += 1
            if result != "same" and len(text) < len(first.get(result, (text + " ",))[0]):
                first[result] = (text, line, theirs)
        share = 100 * (WORDS - counts["glyphs"]) / WORDS
        is_right = counts["same"] == WORDS if kind == "words" else share >= RANDOM
        good &= is_right
        report.append(f"{'ok  ' if is_right else 'FAIL'} {name} {script} {kind}: {share:.1f} % the same glyphs, "
                      f"{100 * counts['same'] / WORDS:.1f} % also the same places")
        if not is_right:
            report += [f"     {result}: {ascii(text)}\n     {line}\n     {theirs}" for result, (text, line, theirs) in first.items()]
    return good, report


def main():
    path = os.environ.get("HARFBUZZ")
    if not path:
        sys.exit("HARFBUZZ has to be the path of a HarfBuzz library")
    library = HarfBuzz(path)
    print("HarfBuzz", library.call("version_string").decode())
    wanted = [a.upper() for a in sys.argv[1:] if not os.path.exists(a)]
    files = [a for a in sys.argv[1:] if os.path.exists(a)]
    with tempfile.TemporaryDirectory() as folder:
        jobs = []
        for script in SCRIPTS:
            number = getattr(fitz.mupdf, f"UCDN_SCRIPT_{script}", None)
            if script not in WITHOUT_RULES and not files and number is not None and (not wanted or script in wanted):
                font = fitz.Font(ordering=-1, script=number)
                path = os.path.join(folder, script + ".otf")
                with open(path, "wb") as f:
                    f.write(font.buffer)
                jobs.append((font.name, path, script))
        for name, scripts in SYSTEM.items() if not files else []:
            if os.path.exists(os.path.join(WINDOWS, name)):
                jobs += [(name, os.path.join(WINDOWS, name), script) for script in scripts.split()]
        for file in files:
            characters = TTFont(file, fontNumber=0, lazy=True).getBestCmap()
            jobs += [(os.path.basename(file), file, s) for s, ranges in SCRIPTS.items()
                     if sum(c in characters for a, b in ranges for c in range(a, b + 1)) > 20]
        jobs = [job for job in jobs if not wanted or job[2] in wanted]
        good = bool(jobs)
        with concurrent.futures.ThreadPoolExecutor(6) as pool:
            for is_right, report in pool.map(lambda job: compare(library, *job), jobs):
                good &= is_right
                print("\n".join(report))
    sys.exit(not good)


if __name__ == "__main__":
    main()
