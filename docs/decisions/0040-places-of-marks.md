# ADR 0040: Places of combining marks

Date: 2026-12-19. Status: accepted. Replaces the paragraph "Marks keep the place of their own metrics" of ADR 0031.

**Telchar applies the positions of the font (GPOS).** ADR 0031 left them to the layout engine. That engine would have to
read the font again to find out where a vowel sign or an accent belongs, and needs to know which substitutions were
made. So this is part of shaping: marks on letters, on the parts of ligatures and on other marks, cursive joins, single
and pair adjustments, and contexts, for horizontal text. The places vary with the instance of a variable font.

**The order of marks is that of fonts, not of the text.** Unicode permits several orders, and the canonical one is not
what Arabic and Hebrew fonts expect. Marks are sorted as HarfBuzz does it; hamza and similar marks come first (UTR #53).
Thai and Lao sara am is divided, so that its ring is below a tone mark. A character without a glyph is divided into a
letter and marks if the font has those. All this only happens within a letter, and the text that is written stays
equivalent.

**A font without GPOS is as before:** marks stay where their own metrics put them. HarfBuzz guesses places from the
outlines then. A guess can be wrong without a message, and such fonts are usually made for their own metrics.

**Kerning is part of the same pass** in `shape_with`, because lookups apply in their order and kerning goes across marks.
If a font has kerning in GPOS, but not for the script of the text, only an older table `kern` applies. `shape` has one
glyph for each character and places no marks.

**In the file, marks are moved with `TJ` and the text rise (`Ts`).** `Td` would change the start of the line, on which
`T*` and the next `Td` of the caller depend. The rise of the caller is restored. It needs the font size, so showing such
text before `Tf` is an error, and so is character spacing, which would separate letters and marks.

**Glyphs keep their own characters.** A mark has its own code with `ToUnicode`, also if marks changed places. `ActualText`
is only written where the glyphs say something else. From right to left, the letter comes before its marks, as 14.8.2.5.3
asks for. MuPDF reads most of these texts, PDFium changes the order of marks in scripts from right to left whatever the
order in the file is (tested with eight ways of writing). All three can show a space or a new line at a raised
mark, with or without `ActualText`. `Document::page_text` reads all, with marks in the order of the font
(`docs/glyph-map.md`).

**Checked** with `tools/verify_shaping.py`: glyphs and places of HarfBuzz (in MuPDF) for the test fonts and about 30 fonts
of Windows, with Arabic, Hebrew, Thai, Lao, Greek, Cyrillic and Latin words, before and after writing a file.

**Not done here:** the bidirectional algorithm (ADR 0049), scripts whose signs change places (ADR 0048), and places in
vertical text (ADR 0052).
