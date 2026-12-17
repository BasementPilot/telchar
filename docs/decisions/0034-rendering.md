# ADR 0034: Rendering pages to images

Date: 2026-12-16. Status: accepted; M41 to M44 are implemented, M45 is not. Replaces the decision in the implementation plan to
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
```

A page is one of a file, or a `PageBuilder` that was never written to a file: writing, compressing and reading a PDF for
every key would be wasted time. Options are the size (dpi, scale, or fit into a frame), the page box and the background.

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
fonts, images and layers that it can use, without bytes, so that everything that reads files also works here and both
pictures are the same. It borrows the objects of the builder (`PdfFile::from_writers`) and adds those of the page. Fonts
are subset and read once, until another glyph is used (`Document::unwritten_font`).

**What is kept between two pictures** is what the last one used: outlines, decoded images, and images in the resolution
of the picture. `PdfFile::object_key` says whether an object is still the same one without comparing its data.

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

**Damaged pages are drawn as far as possible:** operators that do not exist are skipped, objects that cannot be read are
left out, each with a warning. Only a size that makes no sense is an error.

## Times

Example `speed` of the crate: an A4 page with 55 lines of text (5225 glyphs) at 96 dpi; after each change five lines in the
middle are different. Measured on the development computer on one thread, 2026-12-17. The time of making the page (about
2 ms) is not included.

| | First picture | After a change |
|---|---|---|
| Windows, x86-64 | 52 ms | 7 to 9 ms |
| WebAssembly in Node.js 26 (engine of Chromium) | 84 ms | 8 ms (median), 10 ms (longest) |

The targets were 100 ms and 16 ms. Copying the picture to a canvas of the browser is not included, and slower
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

`tools/verify_render.py --all` compares all examples with MuPDF and PDFium at 24, 96 and 200 dpi. Local tests, whose
files may not be distributed: the patches for transparency, shadings, soft masks and layers of the Ghent output suite
5.0 look as their descriptions demand; two (13.0, 17.2) need the colours of the press, because the screen cannot show
them (M45). On the Altona test page (PDF/X-4), only patches with overprinting differ from their references. That page has
190 million image samples and takes 15 s, MuPDF 21 s.

## Alternatives

- *PDFium or MuPDF in Telchar:* excluded by rule 1 of AGENTS.md. Applications can use them today for previews.
- *A public scene with the origin of each item, hit testing, carets and commands that edit content streams:* planned
  first, and dropped. It would repeat what the layout engine knows. Only editing PDF files from other programs, which have
  no source, would need it.
