# ADR 0055: SVG images

Date: 2026-12-20. Status: accepted.

Logos and diagrams are often SVG files. As pictures they would be large and not sharp.

**They become a form XObject** (8.10) with paths, shadings, patterns and text. `DocumentBuilder::add_svg` makes it once, and
it is drawn like a picture. Text stays text if the caller gives fonts: Telchar does not look for fonts on the computer, and
`SvgImage::font_families` says which ones a file names. Text without a font is an error.

**It is the part of SVG 2 that still images need**: shapes, groups, symbols, gradients and patterns, clipping paths, masks,
opacity and blend modes, markers, embedded pictures, text (also along a path), style sheets with selectors, and filters. What
is left out of a picture would be noticed late, so that everything else raises `Unsupported`: animations, vertical text,
`foreignObject` without an alternative, files that are referred to, gradients in linear light, `text-transform`,
`font-variant`, `transform-box`, and the filters for lighting, noise, displacement, convolution, tiles and pictures. Scripts do not run.

**What PDF cannot express** is expressed with what it has. Gradients that repeat are drawn as many times as are visible.
Opacity within gradients, and masks, are soft masks (11.6.5). Filters have pixels as a result (ADR 0056).
Masks use the weights of PDF for the brightness of sRGB colours (11.3.5.3); browsers calculate it with other weights, so that
masks in colours, not in gray, can differ slightly.

**Files from strangers** are limited in depth, number of nodes, matches of style rules, drawn things (`use` can multiply
itself), and pixels and steps of filters. Nothing outside the file is opened.

**Glyphs that are SVG documents** (table `SVG ` of OpenType) are drawn by the same code (ADR 0053).

**Checked** with `tools/verify_svg.py`: the files in `tests/fixtures/svg` are drawn by Edge from the SVG, and by MuPDF, PDFium
and Telchar from the PDF file. Subscripts are placed by the size of the letters, not by the metrics of the font, so that they are
slightly higher than in browsers.
