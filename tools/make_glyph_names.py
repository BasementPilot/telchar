"""Generates crates/telchar-fonts/src/glyph_names.txt and
cff_strings.txt (development only).

The Adobe Glyph List with the names for new fonts, and the standard strings of CFF fonts, all as fontTools has
them. Every line of the list is a name and its code points; an asterisk marks
the name for this character in new fonts (Adobe Glyph List For New Fonts).
"""
from fontTools import agl
from fontTools.cffLib import cffStandardStrings

licence = []
for line in agl._aglText.splitlines():
    if not line.startswith("#"):
        break
    licence.append(line)
assert any("Redistribution and use" in line for line in licence)

new = {}
for line in agl._aglfnText.splitlines():
    if line and not line.startswith("#"):
        code, name, _ = line.split(";")
        new[name] = code
# The ligatures of the standard encodings are not in this list.
new |= {"fi": "FB01", "fl": "FB02"}
lines = licence + ["#"]
for line in agl._aglText.splitlines():
    if line and not line.startswith("#"):
        name, codes = line.split(";")
        preferred = new.pop(name, None)
        assert preferred in (None, codes), line
        lines.append(line + ("*" if preferred else ""))
lines += [f"{name};{code}*" for name, code in sorted(new.items())]
print(len(lines), "lines; only in the list for new fonts:", sorted(new))
with open("crates/telchar-fonts/src/glyph_names.txt", "w", encoding="ascii", newline="\n") as f:
    f.write("\n".join(lines) + "\n")
assert len(cffStandardStrings) == 391
with open("crates/telchar-fonts/src/cff_strings.txt", "w", encoding="ascii", newline="\n") as f:
    f.write("\n".join(cffStandardStrings) + "\n")
