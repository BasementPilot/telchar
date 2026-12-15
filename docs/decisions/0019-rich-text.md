# ADR 0019: Rich text

Date: 2026-12-15. Status: accepted.

**The format comes from the XFA specification, not from ISO 32000-2.** The standard only names the
keys (`DS`, `RV`, `RC`) and refers to XFA for the strings. Telchar follows the chapter about rich text of that
specification, which was read on the web, since no copy is in `spec/`. XFA forms themselves stay
unsupported (Annex K, deprecated).

**Own XML reader.** It reads elements, attributes, the predefined entities, `&nbsp;` and character references.
Document type declarations are errors, because entities can make a short text arbitrarily long,
and so is deep nesting.

**What is not known is named.** XFA demands that unknown elements are ignored with their contents.
`RichText::ignored` lists them and unknown style declarations. `DS` is read leniently: programs write the size after
the name of the font.

**`V` and `RV` always agree.** The plain text of a rich text becomes `V` or `Contents`. Setting
plain text in a rich text field also replaces `RV`. From an FDF file, `RV` counts only if it has the text of `V`
and the field permits rich text; otherwise `V` counts and the result names `RV`.

**Fonts by name.** Formats name families, but a PDF file only has the fonts that it
embeds. Telchar chooses among the fonts of the form by `BaseFont`, with common equivalents (Arial and Helvetica),
then the font of `DA`, then the fallback font. It never loads fonts of the system. If there is no
bold or italic font, it strokes the outlines as well (3 % of the size) or slants them (12 degrees).

**Appearances are laid out completely.** Word wrap at spaces, alignment, margins, indentation, line height, tab
intervals, subscripts and superscripts, and lines below and through text. The automatic size
of `DA` only concerns text without a size of its own. This is only as much
layout as fields need; other layout belongs to a layout library (ADR 0001).

**Not supported:** tab stops at given positions, `font-stretch`, `text-valign`, lists and links. They are
listed in `ignored`.

**Checked without Telchar.** `tools/verify_rich_text.py` reads the strings with Python's XML parser, compares them with
the plain values, and checks the appearances with MuPDF and PDFium. It also fills in a form with a
style string and standard fonts in the manner of other programs. No viewer that edits rich text was available.
