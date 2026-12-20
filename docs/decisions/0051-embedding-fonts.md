# ADR 0051: Embedding missing fonts for PDF/A

Date: 2026-12-20. Status: accepted. Extends ADR 0047.

**The caller gives the font files.** Telchar does not look for fonts in the system: which file stands for a name, and
whether its licence permits embedding, has to be known, and the result shall be the same on every computer.
`PdfaOptions::font` is for fonts with the name of the file. `font_for` (`--font <name>=<file>`) is for other names, mostly
those of the standard fonts such as Helvetica: letters may look different then, so that this is a decision of the caller.
Different spellings of one name, such as `Arial,Bold` and `Arial-BoldMT`, are the same.

**The content stays as it is.** Codes, positions and stated widths do not change, only the dictionary of the font. So
a file only fits if it has all characters that are shown, with the widths that the document states (within a thousandth
of the size, as PDF/A requires). Otherwise the font stays missing, and `problems` says why. Widths are never adjusted: text
would overlap or have gaps.

**How glyphs are found:**

- Simple fonts: by the names of the encoding. TrueType files get `WinAnsiEncoding` with `Differences`, or become symbolic if
  a name is not in the Adobe Glyph List. CFF and Type 1 files become Type 1 fonts with these names.
- Symbol and ZapfDingbats: by name or character, or by code if the file only has codes of its own, as Windows' Symbol.
- Type 0 fonts: by `ToUnicode` or the characters of a predefined CMap. Without them the codes are glyph numbers of an unknown file,
  which is a reason and not a guess. Vertical writing is not supported, because forms for it have the same characters.

Subsets are embedded; fonts of a form get all characters of their encoding, so that fields can be filled in. Fonts that only
show invisible text, as after text recognition, do not need a program.

**Checked:** `tools/verify_to_pdfa.py --font …` with 243 files of other programs. 233 could be converted without font files, and
240 with those of Windows; veraPDF finds no faults in them, and their text is the same. In one file, the copyright
sign of the font Symbol is now read as such, instead of as a character for private use. The other three have damaged content,
a missing resource, and a macron with another width in Arial than in Helvetica.

**Not done:** vertical writing, and embedding fonts without converting to PDF/A.
