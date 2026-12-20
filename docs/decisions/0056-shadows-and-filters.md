# ADR 0056: Soft shadows, glows and filters

Date: 2026-12-20. Status: accepted.

PDF has no blur. Programs therefore often turn a whole page into a picture as soon as something on it has a shadow.

**Only the shadow becomes a picture:** samples of one colour with a soft mask (11.6.5.2). What throws it stays text or a path.
`Silhouette` collects shapes, lines, text and pictures, `Shadow` says how it looks, and `add_shadow` gives a `SoftImage`
that is drawn before the thing itself. Inner shadows are drawn after it. A shadow without offset is a glow.

**The softness is twice the standard deviation,** as in CSS, so that designs can be taken over. Small blurs use the
Gaussian function, larger ones three box blurs, as browsers do it. The resolution follows from the softness: a soft shadow needs few pixels, at most 300 for each inch
are used.

**The rasterizer moved** from `telchar-render` to `telchar-document` (`coverage`), because writing now needs it, too. It is not part of the public API.

**Pictures with effects:** `ImageSource::with_soft_edges` and `blurred` return new pictures.

**Filters of SVG images** use the same code. Blur, offset, flood, merge, blend, composite, morphology, the functions for components,
the colour matrix, and drop shadows work on pixels. If the result is the drawing over something else, as with
shadows, the drawing stays sharp, and only the rest is a picture. In linear light, the default of SVG, the drawing would have to be mixed with its shadow in linear
light as well; PDF mixes sRGB values, which makes a difference only where the edge of the drawing is partly transparent.

**Not done:** shadows of whole groups and of vertical text, and effects that need what is below them.

**Checked** with `tools/verify_shadows.py`: the example is drawn by Edge with CSS, and by MuPDF, PDFium and Telchar from
the PDF file; its texts are found. The filters are checked with `tools/verify_svg.py`.
