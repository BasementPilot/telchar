# ADR 0052: Chosen forms, Korean letters, Syriac, more scripts, and marks in vertical text

Date: 2026-12-20. Status: accepted. Extends ADR 0040, 0048 and 0049, which left these out.

**Variation selectors** choose a form of the character before them: emoji or text (U+FE0E, U+FE0F), old forms of Chinese
characters (U+E0100 and later), Mongolian forms. They are read from the subtable 14 of `cmap`. If the font does not know the
pair, the usual form is shown and the selector is invisible, as Unicode asks for. Programs with rules (form fields) keep
these subtables, so that fields can be filled in again.

**Korean written as single letters** (jamo) becomes a syllable character if the font has one, otherwise letters with the
features `ljmo`, `vjmo` and `tjmo`. Tone marks stand before the syllable.

**Syriac** has three final forms of Alaph, which depend on the letter before (`fin2`, `fin3`, `med2`). The abbreviation
mark (U+070F) is drawn over a word with stretched pieces (`stch`); it raises `Unsupported`.

**Other scripts** of the Universal Shaping Engine follow the same rules as those of ADR 0048. Letters that are joined and
stand in syllables (such as Mongolian, N'Ko, Adlam, Mandaic) get both. If a font has no rules for a script of its own, only
general ones, no dotted circles are added.

**Marks in vertical text** are placed by the rules of the font, like those in horizontal text. In the file they do not use
`TJ` and `Ts`, which move single glyphs sideways only in horizontal writing: a moved mark has a code of its own with the
position vector in `W2` (9.7.4.3). The font checks therefore compare only the vertical advance with the program.

**Checked** with `tools/verify_syllables.py` against a HarfBuzz library: all scripts for which Windows or MuPDF have a font
with letters have the same glyphs and places. For Kawi, no font was there.

**Not done:** `stch`, and vertical text from right to left.
