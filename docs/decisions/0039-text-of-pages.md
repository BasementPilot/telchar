# ADR 0039: Text of existing pages with its positions

Date: 2026-12-17. Status: accepted.

**Glyphs are the truth, lines and words are a view of them.** `Document::page_text` returns each glyph with its
characters, its area, its start and end on the baseline, its size and font, whether it is painted, whether it is an
artifact, and its content item. `lines`, `text` and `find` are made from that. So a caller with other needs, such as
columns, has what is needed. `text_of_item` gives the text of a content item of the structure.

**The order is that of the content.** It is the order of reading in files that are made well (14.8.2.5). Guessing columns
is not done: a guess is wrong where it matters. Tagged files have the real order in their structure.

**Characters come from the file** (9.10.2): the `ToUnicode` CMap, then the encoding,
also the one that is built into an embedded Type 1 font, then the character collection. A
glyph without any has no text, and U+FFFD in words. Nothing is recognized from the shapes of glyphs.

**`ActualText` replaces the text of its glyphs** (14.9.4), the outermost one if there are several. The glyphs stay available.

**Words end at spaces, gaps and lines.** The gap is 0.15 of the font size. A line ends where the text goes on at another
height or further back; small letters above or below are still in the line. The columns of a table can therefore be in
one line. A word that is divided at the end of a line stays divided.

**Right to left.** Many files show Arabic and Hebrew from left to right. Then the characters of words, and neighbouring
words, are turned around, numbers are not. This is not the bidirectional algorithm of Unicode, which would need the
paragraphs. `ReversedChars` is followed.

**Damage costs only what is damaged.** `PageText::faults` says why something can be missing; limits for operations and
glyphs are errors.

**How it was tested:** `tools/verify_text.py` compares the characters of each page with MuPDF, and with pdfminer.six where
these differ, and the places of all words with MuPDF. In 273 files of other programs (local test), three things differ for a reason:
text in layers that are hidden by an expression (MuPDF and pdfminer show it), glyphs of a Type 3 font whose names say nothing
(they guess from the codes), and an `ActualText` with a dot for a space in tables of contents.
