# ADR 0011: Masks, JPEG and colour profiles of images

Date: 2026-12-15. Status: accepted.

**A stencil mask says which sample value is painted.** PDF paints zeros unless
`Decode` is `[1 0]` (8.9.6.2), which is easy to get wrong. `StencilMask::painted`
names the value, and Telchar writes the `Decode` array that belongs to it.

**An image has one kind of mask.** `SMask` overrides `Mask` (Table 87), and a colour
key also uses `Mask`. `add_masked_image` therefore refuses images with alpha or a
colour key, instead of writing a mask that has no effect.

**Progressive JPEG is embedded unchanged,** like baseline JPEG (7.4.8). Extended,
lossless, hierarchical and arithmetic-coded files are refused.

**RGB JPEGs without an Adobe marker are labelled.** Readers assume YCbCr for three
components (Table 13). If the components are named `R`, `G`, `B` and neither a
JFIF nor an Adobe marker exists, `ColorTransform` 0 is written, which is how
common decoders read such files.

**Embedded ICC profiles are used by default.** The colours of an image with a
profile are only right in that colour space, so `add_image` writes an ICCBased
space. A profile that is damaged or belongs to another kind of samples is an
error, not a silent change of colours; `ImageSource::without_icc_profile` is the
explicit way out. A colour space given by the caller replaces the profile.

**`gAMA`, `cHRM`, `sRGB` and `cICP` of PNG are ignored.** Such images use the device
colour space. The caller can choose another one with `add_image_in`.
