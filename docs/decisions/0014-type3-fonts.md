# ADR 0014: Type 3 fonts

Date: 2026-12-15. Status: accepted.

**Type 3 fonts are used like other fonts.** `add_type3_font` returns a `FontId`, so
`draw_text`, `shape` and `measure` work. What needs a font program (vertical writing,
form fields, `DocumentBuilder::font`) is an error.

**One glyph per character, codes are chosen by Telchar.** Latin 1 characters keep their
number, so that word spacing applies to the space. Glyph names follow the pattern
`uni0041`, which programs understand even without the `ToUnicode` CMap. All glyphs are
written, because the caller drew each of them; 256 is the limit of a simple font.

**Glyphs do not depend on the page.** 9.6.4 wants a description to set the parameters it
depends on. Telchar writes the initial values in front of descriptions with lines, text or
forms. The text parameters are in a text object of their own: the Windows PDF engine does
not show glyphs that have them elsewhere.

**Colours in uncoloured content are errors,** for glyphs and tiling patterns alike, also in
the forms that they paint. Programs ignore them (8.6.8), so the result would not be what
the caller asked for. When reading, colours are not reported, because 9.6.4 only
recommends to avoid them; images are.

**Lines in uncoloured glyphs are allowed but discouraged in the documentation.** MuPDF paints them
in the fill colour and the Windows PDF engine in black, instead of the stroke colour.

**The caller gives the bounding boxes.** They are not compared with the marks of a glyph.
