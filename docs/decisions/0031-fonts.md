# ADR 0031: Font formats, shaping, CMaps

Date: 2026-12-16. Status: accepted; ADR 0040 replaces what it says about marks. Extends ADR 0012, 0014, 0020, 0026 and 0028, and settles what these left out about
fonts.

## Font programs

**`Font` has one outline model.** Type 1 programs and the glyphs of CFF2 become CFF programs when a font is read, so that
metrics, subsets and embedding have one path. Hints and flex of Type 1 and CFF2 are lost with that; the outlines are the
same. An accented character (`seac`) becomes one outline.

**The file never contains a variable font.** `Font::instance` makes a static font at any position of the axes, with the
variations of outlines, metrics, kerning and features applied. Without it, the default instance is used. PDF 2.0 does not
define variable fonts, and readers differ in what they do with them.

**Not supported, and reported:** version 2 of `avar`, the expert encoding of CFF as the encoding of a font.

## Simple fonts

`add_simple_font` chooses the codes itself: `WinAnsiEncoding` where the characters have a code there, others get free codes.
A TrueType font with other characters is symbolic, with a (3, 0) `cmap` and no `Encoding`, as 9.6.5.4 recommends. A CFF font
has `Differences` with names of the Adobe Glyph List. More than 256 different codes are an error, not a second font.
`ToUnicode` is always written. Word spacing works in these fonts (9.3.3), which is the reason to choose them.

`StemV` is measured on the letter `l` or a similar one of the font, or comes from the hints.

## Shaping

**Telchar shapes a run, the layout engine makes the runs.** `shape_with` applies the substitutions of the font (GSUB) to
text with one font, script and direction: ligatures, contextual alternates, the forms of Arabic letters, and features that
the caller chooses. It composes a letter and an accent if the font has the composed glyph. These are the caller's
task, because they need paragraphs: the bidirectional algorithm, lines, fallback fonts. Text with two directions is an error.

**Marks keep the place of their own metrics.** GPOS positions of marks are not applied. Scripts whose syllables have to be
reordered (those of India, Tibetan, Myanmar, Khmer) and Syriac raise `Unsupported` instead of wrong glyphs.
(Changed by ADR 0040 for marks, and by ADR 0048 for these scripts except Syriac.)

**Glyphs that stand for other characters elsewhere** (a letter with two forms, one glyph for several letters) get a code of
their own with `ToUnicode`, which can have several characters per code. Where a cluster has several glyphs, `ActualText`
says what it means.

**Text from right to left is marked with `ReversedChars`** (14.8.2.5.3). Strings follow in the order of reading, the
characters within a string are reversed. `ActualText` for the words would also be right, but MuPDF and PDFium reverse it.
Both also exchange the letters of a ligature such as lam-alef, because they reverse the characters and not the glyphs;
Telchar keeps the order of reading in `ToUnicode`, which 9.10.3 asks for.

## CMaps

**All predefined CMaps can be read** (Table 116), with the characters of their CIDs (9.10.2). The tables are generated from
Adobe's CMap resources and compressed (500 kB). Every code of the original files was compared with them.
Embedded CMaps can be based on others (`UseCMap`), up to 8. This serves the redaction of text, form fields and the checks.
A CMap with a name that is not in Table 116 is an error, not a guess.

**Telchar still writes `Identity-H` and `Identity-V` only.** Every font is embedded, so other CMaps would add nothing.
Vertical writing in form fields stays `Unsupported`: the standard does not say how a field is filled in with it.

## Diagnostics

**Type 3 glyphs** are compared with their bounding box, or with `FontBBox` after `d0`. Only marks that are certain count:
filled paths, lines without their corners, images. Text, forms and what a clipping path or a graphics state can hide do
not, and neither does less than a hundredth of the font size. Fonts that are direct objects are found wherever they are.

**WTPDF 8.4.5:** widths are compared with the font program for every code that is shown visibly, codes have to select a
glyph by the rules of 9.6.5, and glyph names are looked up in the Adobe Glyph List. veraPDF found the same fonts in files
whose widths were changed for that purpose. A font program that cannot be read is no reason for a message.
