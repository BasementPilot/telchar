# ADR 0023: Parameters for devices, functions and references to pages

Date: 2026-12-15. Status: accepted.

**Parameters for devices are data.** Telchar does not render, so it does not apply halftones, transfer functions, black
generation or undercolour removal. It writes and reads them for production systems, with the rules of the standard
checked in both directions by the same code. Values of functions are checked at some points, not proven.

**`BG`, `UCR` and `TR` for functions, `BG2`, `UCR2` and `TR2` for `Default`.** Both forms of the key accept functions, but old
readers only know the first one. `TR` is deprecated since PDF 2.0, but not forbidden, and production files use it.

**Cubic interpolation is Catmull-Rom.** 7.10.2 says that `Order 3` means cubic spline interpolation, without naming the
splines or their ends. The ones used here go through the samples, reproduce straight lines exactly and squares
between inner samples, and need only four samples. At the ends, the samples are continued in a straight line. Other
programs can differ, and many interpolate linearly; a table with more samples is the portable choice.

**The first interval of a stitching function can be a single point.** If `Bounds0` equals `Domain0`, the first function
applies there and only there (7.10.4).

**A `Size` without array is read,** as in the example of 8.4.5. It is written as an array.

**`'` and `"` refuse kerned text.** They show one string, so that the kerning would be lost without notice.
`ShapedText::without_kerning` says explicitly that it is not wanted.

**The proxy stays the content.** A reference XObject is written with its own content, which nearly all programs show.
Importing the page is work of a renderer; `PageReferenceInfo` finds the page and tells by the file identifiers
whether a file is the right one. When a mark of redaction touches the area of the
proxy, `Ref` is removed, even if the proxy itself has nothing there.

**Uncoloured cells with colours are reported.** Readers ignore such operators (8.6.8), but 8.7.3.3 does not permit them. For
glyph descriptions with `d1` there is no such prohibition, so that they are not reported there.

**Redaction stops at `Q` that changes the text matrix.** By an erratum to 9.4.1, `q` and `Q` may be in text objects and then also
save the text matrices. MuPDF does not do this, so that the place of the glyphs after it depends on the program. When
nothing depends on it, as the matrices are the same or set again before, the file is accepted.

**Tests.** MuPDF renders separations, which show overprinting exactly as 8.6.7 describes it. Rendering intents were compared
with LittleCMS for a CMYK profile that comes with Windows; neither the profile nor the file are in the repository.
Ghostscript, which applies halftones, was not available.
