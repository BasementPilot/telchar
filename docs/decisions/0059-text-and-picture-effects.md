# ADR 0059: Effects of text and pictures

Date: 2026-12-20. Status: accepted.

Designers want text with outlines, text filled with a gradient or a photo, text along a curve, raised edges, noise and
pictures in other colours. Before, an application had to know the text rendering modes and patterns of PDF for the
first ones, and had no way to get the others.

**Text stays text.** `TextLook` uses the text rendering modes (9.3.6): only the outline, inside and outline, or nothing,
as for the invisible text on scans. Gradients and pictures fill the glyphs as patterns (8.7), not through a clipping
path, so that the outline can be drawn over them in the same text object. `add_picture_pattern` makes a pattern of a
picture that repeats it. The graphics state is restored afterwards. Glyphs with colours of their own are an error:
they would lose their colours.

**Text along a path** gives every glyph its own text matrix (9.4.2). The middle of a glyph decides where it stands, and
glyphs beyond the ends are left out, as in SVG. Ligatures keep their `ActualText`. Readers that put text together from
glyphs may give such text letter by letter; that is the same for turned glyphs of every program. Text from right to
left and vertical text raise `Unsupported`.

**Bevels** are two pictures with soft masks, as shadows (ADR 0056): light and shade inside the shapes. The height of the
surface is the blurred shape, its direction comes from the kernels of the lighting effects of SVG, and the steepest part
stands at 45 degrees. A light from straight above shows no edges.

**SVG filters** gained `feDiffuseLighting`, `feSpecularLighting` with all three lights, `feTurbulence` and
`feDisplacementMap` (Filter Effects Module Level 1). The slope of a surface is measured over one unit of SVG, as browsers
measure it, not over one pixel. The noise uses the code of the standard. That code masks the points of the lattice before
it wraps them, which makes `stitchTiles` useless; Telchar wraps first, as Firefox and Skia do. Skia, and so Chrome and
Edge, places the stitched tile at 0, 0 instead of at the corner of the region; Telchar follows the standard. Noise is
calculated at the middles of pixels. `kernelUnitLength`, and lights at points with `primitiveUnits="objectBoundingBox"`,
raise `Unsupported`.

**Pictures in other colours** (`grayscale`, `duotone`, `adjusted`) use the formulas of the filter functions of CSS on the
sRGB values, as browsers apply them. The result has samples instead of the data of a file. CMYK pictures raise
`Unsupported`.

**Checked** with `tools/verify_effects.py`: Edge draws the same page with SVG and CSS, and MuPDF, PDFium and Telchar
draw the PDF file; the texts are found by MuPDF and pypdf; the light of bevels is at the upper left and their shade at the
lower right. The filters are checked with `tools/verify_svg.py` against Edge (`lighting.svg`, `noise.svg`).

**Not done:** bevels outside of shapes (emboss), text along paths in vertical writing.
