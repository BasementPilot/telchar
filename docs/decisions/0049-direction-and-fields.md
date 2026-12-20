# ADR 0049: Text of both directions, and shaped form fields

Date: 2026-12-20. Status: accepted. Extends ADR 0031, 0040 and 0048.

**The simple functions no longer show scripts letter by letter.** `draw_text`, `shape` and `measure` showed Arabic without
joined letters and Hindi with vowel signs in the wrong place, without an error: silently wrong. Now text that needs the
rules of the font gets them, as with `shape_with`. Text that does not need them, such as Latin, gives the same bytes as
before: no ligatures appear that nobody asked for. If letters have to be joined and the font has no rules for that, or a
Type 3 font shall show them, this is `Unsupported`.

**Text of both directions is an error in one run.** Where the pieces go depends on the paragraph and its lines, which the
application divides. `telchar_fonts::bidi` tells the order: the bidirectional algorithm of Unicode (UAX #9), and the runs of
one direction and script for `shape_with`. `Shaping::right_to_left` fixes the direction of a run that has no letters.

**Form fields do all of this themselves,** because here Telchar makes the lines: direction, scripts, joined letters,
syllables and marks, in text fields, choice fields, rich text, text boxes and captions. Text from right to left begins at the right,
is cut at its end, and the last line of a justified paragraph stays at the right. A comb field has a letter with its marks,
or a syllable, in each cell.

**Fields can be filled in again later.** A new field font therefore has the glyphs that its characters can become with the
rules of the font, and the rules themselves (`GDEF`, `GSUB`, `GPOS`, `cmap`). Two kinds of programs cannot keep them: CFF
programs in PDF files, and instances of variable fonts at coordinates other than the default ones. Filling in joined scripts with
them needs a font file again (`set_fallback_font`), or is an error.

**The text can be read.** Runs whose glyphs are in another order than the letters stand in a `Span` with `ActualText`.

**Checked** with `tools/verify_bidi.py`: of 200000 random paragraphs of all classes, all but four have the levels and
the order of ICU or of FriBidi. The two do not always agree with each other; in the four, their mistakes meet. `tools/verify_shaped_forms.py` compares 24 fonts:
words in new fields, and in fields filled in later, have the same glyphs in the same places as shaped text on pages.

**Not done:** breaking lines and placing runs in page content (the task of a layout library), vertical text from right to
left, and kerning of Latin text in fields.
