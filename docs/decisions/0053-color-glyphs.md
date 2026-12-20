# ADR 0053: Glyphs with colours

Date: 2026-12-20. Status: accepted.

Fonts for emoji have colours in tables that PDF does not know: a font program in a PDF file has only outlines (9.9). Until
now, emoji were shown in the colour of the text.

**Each glyph with colours is a glyph of a Type 3 font** (9.6.4), whose content is made from `COLR` (both versions, also
of variable fonts) with the first palette of `CPAL`, or is the largest picture of `sbix` or `CBDT`. Texts switch between
this font and the usual one. The alternative, graphics on the page with `ActualText`, would draw each emoji again, and not
all programs find such text. The names of the glyphs (`u1F469_u200D_u1F680`) and `ToUnicode` both tell the characters.
Codes are 33 to 255; the same glyph with another text has another code, and further glyphs go to another font.

**Nothing is approximated silently.** Gradients become shadings. PDF has none around a point, so that a function
(Type 4) gives the colours. Opacity that changes is a soft mask. Porter-Duff operators become soft masks of alpha,
the others blend modes in an isolated group. Two things cannot be expressed and raise `Unsupported` when the text is
shaped, not when the file is written: a gradient of the colour of the text, and the sum of two colours (`PLUS`).
`DocumentBuilder::set_color_glyphs` turns colours off.

**Colours are mixed as browsers do it.** The OpenType specification wants gradients in linear light, with the opacity
multiplied into the colours. The browsers that were tried mix the sRGB values and the opacity separately, and so does PDF. Fonts are made
for what programs show: with the rule of the specification, the orange of Segoe UI Emoji had a brown half. This is a
deliberate deviation.

**In vertical text,** a Type 3 font can only write horizontally (9.7.1). The glyph is moved back by half of its width and
raised with `Ts`, and the advance is made with the vertical font. An empty string stands in that `TJ`, because PDFium
moves sideways for a number alone.

**Form fields** use the same Type 3 fonts, next to the usual one, in the default resources (`FF1C1` beside `FF1`). A field can be filled in later:
Telchar then finds the fonts by their names, and the glyphs by their texts. For this, all glyphs that the characters given to
`add_field_font_with` can form are in the file, so that many emoji make it large. Other programs that fill in
the form know only the outlines. Text that an application writes with `ContentBuilder::show` stays in one colour. If a font has only
pictures, this is an error, as is a letter that has none.

Pictures of `sbix` are placed from the lower left corner of the outline of the glyph, if it has one.

**Checked** with `tools/verify_color_glyphs.py`: a font with all kinds of paintings and all 27 ways to combine them, and
fonts with pictures, drawn by Telchar, MuPDF and PDFium from the file, and by Edge and FreeType from the font. All 1393
single emoji of Segoe UI Emoji were compared in this way, too: the mean difference of a picture from Edge is at most 2.4 of 255 for
Telchar. Files with such text follow PDF/A-3u and PDF/A-4 (veraPDF).

What other programs do: MuPDF shows layers in the colour of the text black. The PDF engine of Windows
(`Windows.Data.Pdf`) does not scale soft masks in glyphs, so that soft transitions are wrong there; a file with one hand-written glyph
shows the same.

**Glyphs that are SVG documents** (table `SVG `) are drawn as SVG images are (ADR 0055), if the glyph has no layers in `COLR`.

**Not done:** other palettes, and pictures in formats other than PNG and JPEG.
