"""Compares the bidirectional algorithm with other ones (development tool).

Run from the repository root after
`cargo build --release -p telchar-fonts --example dump_bidi`:

    ICU=<library> FRIBIDI=<library> python -I tools/verify_bidi.py

`ICU` is the path of the shared library "common" of ICU (icuuc75.dll,
libicuuc.so.75), `FRIBIDI` that of FriBidi (fribidi-0.dll, libfribidi.so.0).
The program makes `COUNT` random paragraphs of characters of
all classes, with many brackets and controls, and compares the level of each
character and the order from left to right. `SEED` changes them. The
libraries do not always agree: ICU 75 forgets marks after a bracket at the end
of a run, for example, and both forget that overrides change a PDI without an
isolate (X6a). Up to one of 10000 paragraphs may have a level that neither of
them gives, because the mistakes meet there.
"""
import ctypes
import os
import random
import re
import subprocess
import sys
import tempfile

TARGET = os.environ.get("CARGO_TARGET_DIR", "target")
COUNT = int(os.environ.get("COUNT", "200000"))
if not {"ICU", "FRIBIDI"} <= set(os.environ):
    sys.exit(__doc__)
path = os.environ["ICU"]
if hasattr(os, "add_dll_directory"):
    os.add_dll_directory(os.path.dirname(path))
icu = ctypes.CDLL(path)
suffix = re.search(r"(\d+)", os.path.basename(path))
suffix = "_" + suffix.group(1) if suffix else ""


def function(name, result, *arguments):
    f = getattr(icu, name + suffix)
    f.restype, f.argtypes = result, arguments
    return f


pointer, status = ctypes.c_void_p, ctypes.POINTER(ctypes.c_int)
open_, set_para = function("ubidi_open", pointer), function(
    "ubidi_setPara", None, pointer, ctypes.c_void_p, ctypes.c_int32, ctypes.c_uint8, pointer, status)
get_levels = function("ubidi_getLevels", ctypes.POINTER(ctypes.c_uint8), pointer, status)
reorder = function("ubidi_reorderVisual", None, ctypes.c_char_p, ctypes.c_int32, ctypes.POINTER(ctypes.c_int32))
direction_of = function("ubidi_getDirection", ctypes.c_int, pointer)
bidi = open_()
fribidi = ctypes.CDLL(os.environ["FRIBIDI"])
fribidi.fribidi_get_par_embedding_levels_ex.restype = ctypes.c_int8
PARAGRAPH = {"L": 0x110, "R": 0x111, "A": 0x40}
MIXED = 2


def fribidi_levels(direction, text):
    count = len(text)
    codes = (ctypes.c_uint32 * count)(*text)
    types, brackets, levels = (ctypes.c_uint32 * count)(), (ctypes.c_uint32 * count)(), (ctypes.c_int8 * count)()
    fribidi.fribidi_get_bidi_types(codes, count, types)
    fribidi.fribidi_get_bracket_types(codes, count, types, brackets)
    base = ctypes.c_uint32(PARAGRAPH[direction])
    if not fribidi.fribidi_get_par_embedding_levels_ex(types, brackets, count, ctypes.byref(base), levels):
        raise SystemExit("FriBidi failed")
    # The rule L1 for the end of the line.
    base, levels = base.value & 1, list(levels)
    at_end = True
    for i in range(count - 1, -1, -1):
        if text[i] == 9:
            at_end = True
        elif text[i] not in SPACES:
            at_end = False
        if at_end:
            levels[i] = base
    return levels



# Characters of all classes, the frequent ones several times.
LETTERS = [0x61, 0x62, 0x5D0, 0x5D1, 0x628, 0x62D, 0x31, 0x32, 0x661, 0x662]
OTHERS = [0x20, 0x20, 0x2B, 0x2D, 0x23, 0x25, 0x2C, 0x2E, 0x3A, 0x300, 0x64B, 0x5B0, 0xAD, 0x21, 0x2022, 0x9, 0x6DD]
BRACKETS = [0x28, 0x29, 0x5B, 0x5D, 0xF3A, 0xF3B, 0x3008, 0x3009]
CONTROLS = [0x202A, 0x202B, 0x202C, 0x202D, 0x202E, 0x2066, 0x2067, 0x2068, 0x2069, 0x200E, 0x200F, 0x61C]
SPACES = {0x20, 0xAD, *range(0x202A, 0x202F), *range(0x2066, 0x206A)}
REMOVED = {0x202A, 0x202B, 0x202C, 0x202D, 0x202E, 0xAD}
rng = random.Random(int(os.environ.get("SEED", "1")))
paragraphs = []
for i in range(COUNT):
    pool = LETTERS * 2 + OTHERS + BRACKETS * rng.choice([0, 1, 3]) + CONTROLS * rng.choice([0, 0, 1, 2])
    length = rng.choice([4, 8, 16, 40]) if i % 500 else 300
    text = [rng.choice(pool) for _ in range(length)]
    if i % 500 == 1:
        text = [rng.choice(CONTROLS) for _ in range(300)] + text
    paragraphs.append((rng.choice("LRA"), text))
with tempfile.TemporaryDirectory() as folder:
    name = os.path.join(folder, "text.txt")
    with open(name, "w", encoding="ascii", newline="\n") as f:
        f.writelines(" ".join([d, *(f"{c:X}" for c in text)]) + "\n" for d, text in paragraphs)
    exe = os.path.join(TARGET, "release", "examples", "dump_bidi" + (".exe" if os.name == "nt" else ""))
    lines = subprocess.run([exe, name], capture_output=True, text=True, check=True).stdout.splitlines()


def seen(levels, text):
    """The levels without those of characters that the rules remove."""
    return [level for level, c in zip(levels, text, strict=True) if c not in REMOVED]


bad = only = 0
for (direction, text), line in zip(paragraphs, lines, strict=True):
    own, order = ([int(v) for v in part.split()] for part in line.split("|"))
    buffer = "".join(map(chr, text)).encode("utf-16-le")
    error = ctypes.c_int(0)
    set_para(bidi, buffer, len(text), {"L": 0, "R": 1, "A": 0xFE}[direction], None, ctypes.byref(error))
    icu_levels = get_levels(bidi, ctypes.byref(error))[:len(text)]
    if error.value > 0:
        sys.exit(f"ICU failed: {error.value}")
    index = (ctypes.c_int32 * len(text))()
    reorder(bytes(own), len(text), index)
    same = seen(own, text) == seen(icu_levels, text)
    if not same and direction_of(bidi) != MIXED:
        # ICU gives text of one direction the level of the paragraph.
        reorder(bytes(icu_levels), len(text), index)
        same = [i for i in index if text[i] not in REMOVED] == [i for i in order if text[i] not in REMOVED]
    elif list(index) != order:
        sys.exit(f"another order for the levels {own}")
    if not same:
        other = fribidi_levels(direction, text)
        triples = zip(seen(own, text), seen(icu_levels, text), seen(other, text), strict=True)
        if all(level in both for level, *both in triples):
            only += 1
            continue
        bad += 1
        if bad <= 5:
            print(direction, " ".join(f"{c:X}" for c in text), "\n own", own, "\n icu", icu_levels, "\n fri", other)
print(f"{len(paragraphs) - bad} of {len(paragraphs)} paragraphs are the same, {only} of them not in ICU")
sys.exit(bad * 10_000 > len(paragraphs))
