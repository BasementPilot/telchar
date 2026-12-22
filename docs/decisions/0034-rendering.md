# ADR 0034: Rendering pages to images

Date: 2026-12-16. Status: accepted; M41 to M45 are implemented. Replaces the decision in the implementation plan to
leave rendering to viewers. Extends ADR 0001.

## Goal

Data in, image out: Telchar gets a page and returns its picture in any resolution, for thumbnails, previews at 100 % and
proofs. It has to be fast enough for an editor in a browser, which shows the page again after each key. The same page
becomes the PDF file, so that preview and print agree.

## Decisions

**A small interface.** In essence two functions, and an object for pages that change:

```
render_page(doc, page, options)        -> image     (a page of a file)
render_unwritten(doc, page, options)   -> image     (a PageBuilder)
Preview::draw_unwritten(doc, page)     -> the areas that were painted again; `picture()` is the whole image
separate_page(doc, page, options)      -> the plates (and `separate_unwritten`)
```

A page is one of a file, or a `PageBuilder` that was never written to a file: writing, compressing and reading a PDF for
every key would be wasted time. Options are the size (dpi, scale, or fit into a frame), the page box, the background, and what a
picture is for (below).

**The size is rounded up, or to the nearest pixel** (`RenderOptions::rounding`). Up is the default: nothing is cut off, and the
upper left corner of the page is that of the picture. Some other programs round to the nearest number. Pictures can only be
compared with theirs if the size and the edges are the same, so `Rounding::Nearest` puts the lower left corner of the
page on that of the picture: the scale stays, and content at whole units has sharp edges at 72 pixels per inch. Up to half a
pixel at the right and the upper edge is lost or added.

**Telchar finds what has changed.** A layout engine that had to report changed areas could forget one, and old pixels
would stay. `Preview` always gets the whole page. It divides the picture into tiles of at least 16 pixels and calculates
for each a hash of everything that is painted there, in its order: shapes, positions, colours, clipping paths, images.
Tiles with another hash are joined to a few rectangles and painted again. Two different contents could in theory have the
same hash of 64 bits; the program accepts that. The functions for single pictures use the same code.

**Parts are exactly like the whole.** Every pixel after a change is the one that painting the whole page would give, so
that errors cannot add up. Coverage is summed in whole numbers for this, which makes it independent of where a part
begins. Tests compare both after random changes.

**The editor is not part of Telchar.** The layout engine places the text, so it knows where each character is. Clicks,
carets, selection, undo, line breaks and the way back to the source belong to it and to the application.

**Unwritten pages are documents in memory.** `DocumentBuilder::unwritten_page` makes a document of the page and the
fonts, images, layers, annotations and form fields that it can use, without bytes, so that everything that reads files also works here and both
pictures are the same. It borrows the objects of the builder (`PdfFile::from_writers`) and adds those of the page. Fonts
are subset and read once, until another glyph is used (`Document::unwritten_font`).

**What is kept between two pictures** is what the last one used: outlines, decoded images, and images in the resolution
of the picture. `PdfFile::object_key` says whether an object is still the same one without comparing its data.

**A document keeps its fonts** (`Document::drawn_font`), because most pages of a file have the same ones, and
`render_page` begins with nothing else. These are the 128 fonts that were used last, up to 32 MiB. What is left of the
time for reading a font is mostly the decompression of its program, which has to be complete; the decoder uses tables
already, so not much can be gained there. Programs that draw many pages should use one `Preview`, which also keeps the
pictures of glyphs: with 60 pages of the PDF 2.0 standard at 96 dpi, a page takes 13 ms instead of 26 ms with
`render_page` (2026-12-19, x86-64, one thread; example `font_times` of the crate).

**Glyphs are kept as pictures.** Text shows the same glyphs very often, and measuring how much of each pixel they cover
was half of the work. This coverage is kept for each outline, size and direction, up to 8 MB. Glyphs begin at the
nearest eighth of a pixel, across and down; otherwise nearly every one would be different. They move by at most a
sixteenth of a pixel for this, which depends only on their place on the page, so that parts still are exactly like the
whole. Glyphs that are larger than 64 pixels, lines around glyphs and clipping paths stay exactly where they are.

**A list of items inside.** The content is interpreted once into a list of what is painted, with positions and colours.
Painting and comparing use it. It stays private until somebody needs it.

**A new crate,** `telchar-render`, so that programs that only write files do not carry it. No third-party crates, no
`unsafe`, no GPU.

**WebAssembly** is built all the time, and measured in Node.js, on one thread. Functions that JavaScript can call need `#[unsafe(no_mangle)]` or a
third-party crate such as `wasm-bindgen`. Both are excluded here (AGENTS.md, rules 1 and 2), so this thin layer belongs to
the application.

**The result states what is missing:** a list of warnings for everything that was not painted exactly. Fonts that are not
embedded are supplied by the caller; without them there are boxes of the right width and a warning.

**Limits** for pixels, items, nesting and time, because previews are also made of files that nobody has checked.

**Small pictures are averages.** 10.7.4 describes painting as choosing the pixels that a shape touches, for devices
without shades, and one sample of an image for each pixel. Like other viewers on screens, the edges of shapes are
smoothed here (10.7.1 leaves the method to the program) and the samples of reduced images are averaged; otherwise
previews would not be legible. Two rules of 10.7.4 remain, because they prevent gaps: upright images cover whole
pixels, and rectangular clipping paths let every pixel through that they touch.

**Colours become sRGB with the profiles of the file.** ICC profiles are evaluated natively (tables of versions 2 to 4,
matrices, gray curves) from device values to the connection space, and from there to sRGB. Rendering intents come from
`ri`, `RI` and `Intent`. The standard leaves some things to the program (8.6.5.9, 10.3.2, 14.11.5):

- `UseBlackPtComp` with the value `Default`, or without one, means black point compensation, as in most viewers.
- The first output intent with a profile for CMYK, RGB or gray states what these device colours mean, those of the page
  before those of the document. Default colour spaces come first. Without a gray profile, gray is black ink of the CMYK
  profile.
- Without any profile, DeviceCMYK is converted as 10.4.2.5 states, which is more vivid than in print. Programs can
  supply a profile (`RenderOptions::cmyk_profile`). None is built in: viewers have different ones, and no standard names
  one.
- CalRGB and CalGray are adapted to the white of the screen with the linear Bradford method; their black point is not
  used. Lab is relative to its white.

Profiles of versions that are not supported, and damaged ones, are replaced by the alternate space or the device space
with as many components, with a warning. Large images use tables that are prepared once for each profile; if
these are not close enough to the exact calculation, they are not used. The picture itself is always sRGB; what a press
would print on paper (a proof with the paper colour) is not simulated.

**Groups are layers.** A page without transparency is painted directly into bytes, as before, because that is what an
editor shows most of the time. As soon as one item needs the formulas of clause 11, the page, each group and each soft
mask is a layer of numbers with 32 bits, with a colour and an opacity for each pixel, and with a shape where a knockout
group is around (11.4.6). The result of a group leaves out its backdrop (11.4.8). Where the standard leaves something
open, or viewers do not follow it:

- Blending takes place in the space of the group (11.3.4). An isolated group with a space of its own has a layer in that
  space, so half of cyan over yellow is mixed as inks if it says DeviceCMYK. The space of the page is the one of its
  `Group`; without one, sRGB.
- Device colours in a group mean the CIE-based space of the nearest group around that has as many components (11.7.2),
  before the output intents count. MuPDF and the reference pictures of the Altona test page of 2011 treat DeviceGray in
  a group with a gray profile differently; PDF 2.0 is explicit.
- `B` and related operators paint one object (11.7.4.4): the stroke replaces the area under it. Glyphs of a text object
  do the same unless `TK` is false (9.3.8).
- Outside of the group of a luminosity mask, `BC` counts (11.6.5.1), also outside of its bounding box.

**Shadings are evaluated for each pixel,** meshes as triangles, patches divided until they are flat. Functions of one
variable become a table with 1024 colours. Edges of types 1 and 4 to 7 are not smoothed, because files put several of
them beside each other and the page would shine through between them.

**Tiling patterns** with few tiles paint each of them; with many, one cell is painted into an image and repeated. Edges of
the tiles join, also if their steps are no whole pixels.

**The glyph descriptions of Type 3 fonts** are interpreted like forms. In those with `d1`, operators for colour are
ignored (Table 111), and strokes have the current stroke colour, as in the example of 9.6.4. MuPDF and PDFium fill and
stroke them with the fill colour.

**Annotations are painted like viewers do it,** after the content, in the order of `Annots`, each with its normal
appearance as a group that is not isolated. The standard does not state the order; MuPDF and PDFium paint form fields
last. `RenderOptions::purpose` chooses between the screen and printing: flags of annotations (12.5.3), and layers with
automatic states (8.11.4.4; those for printing are applied on top of the ones for viewing). An application can switch
layers itself. Details:

- `BM` of an annotation counts although it has an appearance, `CA` and `ca` do not (12.5.2 with its errata, ADR 0027).
- Without an appearance, only links are drawn, and only on the screen: with the border that they state, or a black one
  of one unit. Everything else without an appearance gives a warning. Pop-up windows belong to viewers.
- `NoZoom` uses `RenderOptions::zoom`, which is the magnification for the reader, not the number of pixels. Notes always
  have the same size and are upright (12.5.6.4). Watermarks with `FixedPrint` are placed as if the medium had the size of
  the page.

**Proofs mix inks.** Overprinting needs to know what is below in each ink, which a picture in sRGB does not. With
`RenderOptions::proof`, the page is a group in the space of the press (the CMYK output intent, `cmyk_profile`, or plain
DeviceCMYK), with a further channel for each spot colour that the page uses, up to 28. At the end, the process colours
become light as always, and each spot colour multiplies it with the light of its alternate colour on white, as XYZ
(10.8.3). It is an option, as in viewers, because it costs time, and without it nothing overprints; a warning says so if
it would make a difference. Pages whose group has another space are blended in that space first.

- Table 146 decides which inks an object keeps. With mode 1, it depends on whether a tint in the file is 0, and only for
  DeviceCMYK that is stated directly. Images and shadings have all components; a group has all inks.
- With a blend mode, an overprinting object is in an implicit group that is not isolated (11.7.4.3). The inks that it
  keeps are then blended with themselves; that is what the formulas give.
- `B` and related operators: if lines and areas overprint, the line also overprints the area; otherwise the line
  replaces it (11.7.4.4).
- Soft masks are calculated without spot colours (11.7.3), with their alternate colours.
- The tiles of a pattern are painted one by one on the page if their parts overprint or blend in different ways. Only
  if a tile is smaller than 4 pixels, or if there are more than 2 million parts, one cell is painted without the page
  behind it and repeated; then nothing in it overprints.

**Plates** are the channels of a proof before they become light, as 8-bit tints. Names are those of the file; cyan,
magenta, yellow and black always exist. `telchar render --plates` writes them as PNG files with black ink.

**Guidelines** (`RenderOptions::guidelines`) are lines around the crop, bleed, trim and art boxes that the page itself
states, in the style of `BoxColorInfo` (14.11.2.2). With `page_box: None` the picture has the whole medium.

**Damaged pages are drawn as far as possible:** operators that do not exist are skipped, objects that cannot be read are
left out, each with a warning. Only a size that makes no sense is an error.

## Times

Example `speed` of the crate: an A4 page with 55 lines of text (5225 glyphs) at 96 dpi; after each change five lines in the
middle are different. Measured on the development computer on one thread, 2026-12-17. The time of making the page (about
1 ms) is not included.

| | First picture | After a change |
|---|---|---|
| Windows, x86-64 | 8 to 11 ms | 2 to 4 ms |
| WebAssembly in Node.js 26 (engine of Chromium) | 35 to 38 ms | 2 ms (median), 3 ms (longest) |

Before glyphs were kept, the first picture took 52 and 84 ms, and a change 8 ms. The targets were 100 ms and 16 ms. Copying the picture to a canvas of the browser is not included, and slower
computers and telephones were not measured. A letter in a line of its own
takes about 2 ms (x86-64), also if the page did not use it before; then the font is subset again, which takes longer for
large CFF fonts: 3 to 13 ms with Source Han Sans.

## Exactness of colours

`tools/verify_profiles.py` draws images with random colours and compares each sample with LittleCMS 2.16 (without its
own optimization), for images with 14 400 and 90 000 samples. Differences are in steps of 1/255.

| Profiles | Mean difference | Largest |
|---|---|---|
| CMYK profile of the tests; FOGRA39, FOGRA51, FOGRA52, GRACoL 2013, SWOP 2006 with all intents, with and without black point compensation | 0.001 to 0.011; 0.071 for the test profile, relative with compensation | 1 |
| RGB profiles of a display and a printer, sRGB (local) | below 0.01 | 1 |

Not compared: perceptual and saturation intent without compensation, because LittleCMS always compensates there if one
profile has version 4, as its own for sRGB has.

An image of 12 million samples takes about 0.5 s (RGB) and 1.2 s (CMYK) when it is drawn first (x86-64), and nothing
when it stays on the page. The times for text have not changed.

## Comparisons

`tools/verify_render.py --all` compares all examples with MuPDF and PDFium at 24, 96 and 200 dpi, with annotations and
form fields. Its first lines list the places where the others do not follow the standard. `tools/verify_plates.py`
compares the plates of `print-control.pdf`, `production.pdf` and `pdfx4.pdf` with those of MuPDF: 23 plates, mean
difference at most 1 of 255. MuPDF converts DeviceN spaces with process and spot colours to their alternate space, so
these areas are compared with the tints of the example's source.

Local tests, whose files may not be distributed: as proofs, all patches of the six test pages of the Ghent output suite
5.0 look as their descriptions demand. Where a cross is covered exactly by the same colour, a fine line remains at
its smoothed edges. On the Altona test page (PDF/X-4), the patches with overprinting (K, L, N) also agree with their
references. That page has 190 million image samples and takes 15 s, MuPDF 21 s.

## Alternatives

- *PDFium or MuPDF in Telchar:* excluded by rule 1 of AGENTS.md. Applications can use them today for previews.
- *A public scene with the origin of each item, hit testing, carets and commands that edit content streams:* planned
  first, and dropped. It would repeat what the layout engine knows. Only editing PDF files from other programs, which have
  no source, would need it.
