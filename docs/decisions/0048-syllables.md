# ADR 0048: Scripts in which letters change places

Date: 2026-12-19. Status: accepted. Extends ADR 0031 and 0040.

**33 scripts of South and South East Asia are shaped:** Devanagari, Bengali, Gurmukhi, Gujarati, Oriya, Tamil, Telugu,
Kannada, Malayalam, Sinhala, Tibetan, Myanmar, Khmer, Tagalog, Limbu, Buginese, Tai Tham, Balinese, Sundanese, Batak,
Lepcha, Syloti Nagri, Saurashtra, Rejang, Javanese, Cham, Meetei Mayek, Kaithi, Chakma, Sharada, Grantha, Newa and Tirhuta.
New Tai Lue needs no such rules: its text is in the order in which it is seen.

**Four engines, as OpenType describes them:** one for the nine scripts of India, one each for Khmer and Myanmar, and the
Universal Shaping Engine for the others. The descriptions do not state everything, and fonts are made for the programs that
exist. Where a description is open, Telchar does what HarfBuzz does, found by comparing results. No code was taken over.
The categories of the characters come from the Unicode Character Database; characters that shaping engines treat differently
are listed in the code.

**Syllables are found by patterns**, the longest match at each place. A syllable has at most 120 characters that count, so
that the time grows with the length of the text only. What is longer is divided.

**Nothing silently wrong:**

- A script whose fonts have rules (those of India, Khmer, Myanmar, Javanese and others) with a font without rules for it is
  `Unsupported`. For scripts whose fonts often have none, such as Buginese, the signs change places nevertheless; HarfBuzz
  leaves them on the wrong side then.
- Signs without a letter, and vowels that only look like another letter, get a dotted circle, as the Unicode Standard
  recommends. It is seen, but it is not part of the text in the file.
- Text in two of these scripts is an error: these are two runs.
- Syriac, Hangul with single letters, Tai Le, Phags-pa, Kayah Li, Tai Viet, Kharoshthi, the other scripts of the
  Philippines and the remaining ones of 11000 to 11FFF stay `Unsupported`, because they were not compared.

**The text in the file stays in the order of writing.** The first glyph of a syllable has all its characters in `ToUnicode`,
and the others a WORD JOINER, as with other clusters. Glyphs with another meaning elsewhere get a code of their own. MuPDF,
PDFium and Telchar read such texts. `Document::page_text` took the space of glyphs without a text for a gap
between words; this was found here and is repaired.

**Checked** with two tools. `tools/verify_shaping.py` compares sentences with MuPDF, before and after writing a file.
`tools/verify_syllables.py` makes words from the letters, joined letters and signs of a font, and random sequences, and
compares them with a HarfBuzz library (11.3.3), with 43 pairs of a font and a script. Of 8000 words per pair, all have the
same glyphs and places. For the six scripts for which MuPDF has only fonts without rules, the engine was compared with
fonts whose tables were changed for the test. The differences in random sequences, in which letters and signs follow each
other without sense, are accepted:

- Marks directly after a ZERO WIDTH JOINER are placed at the letter; HarfBuzz leaves them beside it with some fonts.
- HarfBuzz does not compose some letters that are written as two characters if the text has no other marks. Telchar
  always uses the composed glyph. The tool compares normalized texts.
- A Grantha nukta (U+1133B) alone gets a circle.
- Forms that depend on the place in a word (`init`, `medi`, `fina`, `isol`): a space ends the word. For HarfBuzz it does not,
  so that the result depends on whether a program shapes words or lines.

**Not done:** spelling rules of languages beyond what the fonts contain, lines that are divided within words (the task of a
layout library), and form fields: their appearances show letter by letter, as with Arabic.
