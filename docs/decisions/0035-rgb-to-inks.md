# ADR 0035: RGB colours become inks

Date: 2026-12-17. Status: accepted. Extends ADR 0005 and 0034.

**The calculation with ICC profiles belongs to `telchar-document`.** It was written for pictures of pages in
`telchar-render`. Writing documents needs the same tables in the other direction, and `telchar-document` must not depend
on the renderer. So the module moved (`icc_transform`); the renderer uses it from there. It is public only for that reason
and hidden in the documentation. A crate of its own would have to know profiles and intents, which belong to documents.

**Only the application converts.** `InkConverter` gives DeviceCMYK values for a colour, and an image with CMYK samples
for an image. No method of the builder does it silently: `pdf_x4` continues to refuse DeviceRGB with a CMYK intent.
Keeping RGB with its profile is as good a choice, which leaves the conversion to the printer.

**Transparency and size of images stay.** Colour keys become an opacity, because the key colour could be equal to the inks
of another one. Palettes become samples for each pixel. The colours of JPEG 2000 images that are mixed with black
(`SMaskInData` 2) are separated first, since inks would be mixed with the wrong colour. Gray, CMYK and one-bit images
are returned as they are: gray is black ink on a press.

**The black point of the press** is estimated as ISO 18619 describes it, and as programs did before that: a ramp of grays
goes through the profile and back, and if it is not straight, a parabola finds where it would end. The renderer uses
the same one now where it converts to the space of a group or a proof, so a proof shows what a conversion gives.

**Tables behind L\*a\*b\* are interpolated along all three axes,** not in tetrahedra. Tetrahedra keep the diagonal of a
table smooth, which is the gray axis of RGB, but not of L\*a\*b\*, where it is a side.

**Pure grays are an option.** A profile prints black text with four inks, whose edges become coloured if the plates
are not aligned. `with_pure_grays` uses black ink with the lightness that the profile states, with white and black at the
ends. It does not apply to images that also have coloured pixels: single gray pixels would look like holes, because
black ink alone is lighter than all four.

**Comparison with LittleCMS 2.16** (`tools/verify_inks.py`, 90000 samples for each combination): six profiles of presses,
all intents, with and without compensation. With sRGB, the mean difference is at most 0.01 of 255 and the largest is 1.
With other RGB profiles whose curves are tables, it is at most 0.05 and 4, in dark colours. The reason is that
LittleCMS rounds values of such curves to 16 bits; with the same rounding the differences were 1 at most.
