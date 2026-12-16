# Implementation plan

Current state: M1–M39 done, M40 without the text of its standard, with the limitations that CONFORMANCE.md lists.

## (done) M4 Filters (7.4) — crate `telchar-filters`
- ASCIIHexDecode, ASCII85Decode (encode + decode), RunLengthDecode, LZWDecode
  (EarlyChange), FlateDecode (RFC 1950/1951 inflate; deflate with fixed and
  dynamic Huffman + LZ77), PNG and TIFF predictors (7.4.4.4).
- Filter chains with DecodeParms arrays; DCT/JPX/JBIG2/CCITT pass-through
  only (raise Unsupported when decoding is required).
- Writer: Flate-compress content streams by default.

## (done) M5 Object and cross-reference streams (7.5.7, 7.5.8)
## (done) M6 Fonts and text (`telchar-fonts`, ADR 0001)
## (done) M6b OpenType/CFF fonts (CIDFontType0), replaced by M18
## (done) M7 Images
## (done) M8 metadata and text strings
## (done) M9 navigation
## (done) M10 ExtGState, functions, shadings, patterns, form XObjects
## (done) M11 tagged PDF (ADR 0004). Follow-ups: PDF/UA-2 identification schema, content items inside form XObjects, ClassMap, remaining Layout attributes
## (done) M10b colour spaces, tiling patterns, all shadings, functions, groups, soft masks, output intents (ADR 0005). Follow-ups: PDF/A identification schema
## (done) M12 encryption with passwords (ADR 0006). Follow-ups: public-key security handlers (7.6.5)
## (done) M13 signatures and integrity (ADR 0007). Follow-ups: PKCS #12 keys, legal attestations (12.8.7), seed values
## (done) M14 linearization, attached files, layers (ADR 0008). Follow-ups: related files, hint tables for threads, thumbnails and renditions
## (done) M15 interactive forms (ADR 0009). Follow-ups: button icons, rich text
## (done) M16 annotations (ADR 0010). Follow-ups: curved paths, tagging annotations in existing files
## (done) M17 image gaps (ADR 0011). Follow-ups: `Interpolate`, colour chunks of PNG without a profile
## (done) M18 font gaps (ADR 0012)
## (done) M19 actions and presentations (ADR 0013). Follow-ups: events of annotations other than widgets, scripts in streams
## (done) M20 Type 3 fonts (ADR 0014)
## (done) M21 document parts and requirements (ADR 0015). Follow-ups: changing the parts of existing files, requirements with `Encrypt` and `DigSig`
## (done) M22 collections and wrapper documents (ADR 0016). Follow-ups: changing the collections of existing files
## (done) M23 measures and maps (ADR 0017). Follow-ups: changing the viewports of existing files
## (done) M24 forms data format (ADR 0018). Follow-ups: pages from templates, icons, East Asian encodings
## (done) M25 rich text (ADR 0019). Follow-ups: tab stops at given positions
## (done) M26 applying redactions (ADR 0020)
## (done) M27 images (ADR 0021)
## (done) M28 image filters (ADR 0022). Follow-ups: JPEG 2000 samples with 32 to 38 bits, and the colour spaces of ITU-T T.801 (not in `spec/`)
## (done) M29 content and graphics (ADR 0023). Follow-up: halftones in a program that applies them (Ghostscript)
## (done) M30 colour and print production (ADR 0024). Follow-up: spectral data with ISO 17972-4 and real CxF/X-4 files
## (done) M31 metadata and document data (ADR 0025).
## (done) M32 structure (ADR 0026)

## (done) M33 annotations (ADR 0027)
## (done) M34 forms and actions (ADR 0028)
## (done) M35 security (ADR 0029)
## (done) M36 changing existing files (ADR 0030)
## (done) M37 fonts (ADR 0031)
## (done) M38 multimedia and 3D (ADR 0032)
## (done) M39 tests in Acrobat Reader (viewers.md). Follow-ups: pictures of videos and decrypting for recipients on another computer

## Next: closing the gaps in PDF 2.0

Every limitation in CONFORMANCE.md belongs to a milestone here or to "Left out on purpose"
below. A milestone that closes a gap removes it from the matrix; one that finds a new gap adds it to both.
A milestone can be split into several commits.

All milestones up to M39 are done, and M40 as far as the sources allow. What Acrobat Reader confirmed, what it does differently and what could not be tested is in
[viewers.md](viewers.md).

### Next: M41 to M49, previews and editing in place (ADR 0034, proposed)

Goal: images of pages in any resolution, and on the same basis editing of text, images and drawings in the preview. Each
milestone is useful alone and ends with a commit, examples and independent checks. ADR 0034 explains the architecture.

What exists and is used again: content parser, colour spaces, functions, shadings, all image decoders, glyph outlines of
all font formats (`Font::outline`, `Cff::outline`), the selection of glyphs (`font_program`), positions and characters of glyphs
(`glyph_font`), visibility of layers (`Layers::visible_operations`), writing changed content (`redact_content`), incremental
updates, checks of signatures and permissions. New are the scene, scan conversion, compositing, conversion with ICC
profiles and a PNG encoder. All crates compile for `wasm32-unknown-unknown` (checked with `cargo check`), which allows an
editor in a browser; this has to stay so.

| | Content | Done when |
|---|---|---|
| M41 | **Scene.** Module `scene`: `Document::scene(page)` with items for text, paths, images, shadings and forms; geometry, clipping, graphics state, and the origin of each item down to the bytes of a glyph. Also directly from a `PageBuilder`, without writing and reading a file, with source identifiers that the caller gives to content. `Send` and `Sync`, limits, warnings. CLI `scene` | Positions and characters of all examples agree with MuPDF and PDFium; each origin leads back to the operation that painted the item; a scene from the builder equals that of the written file; damaged files give warnings, no panics |
| M42 | **First previews.** Crate `telchar-render`: scan conversion with anti-aliasing (10.7), fills, all strokes and dashes, clipping paths, glyph outlines, images with masks and smooth reduction, device colours. Size by dpi, by scale or to fit a frame; page box, rotation, background. PNG encoder in `telchar-images`. CLI `render <file> [--dpi N \| --fit WxH] [--page N] [--box trim]` | Simple examples (text, vector graphics, images) are as near to MuPDF and PDFium as these are to each other; same pixels on every run; thumbnails of 150 pixels are legible as a layout |
| M43 | **Changes, fast.** `Scene::changes(&other)`: what differs between the page before and after a change, and which areas have to be painted again; areas and tiles; caches for glyphs and images that survive the change; coarse picture first; cancelling. A benchmark that runs natively and as WebAssembly | Painting only the changed areas gives the same pixels as painting the whole page; random changes find no area that was missed. Measured and documented times, target in a browser on one thread for an A4 page of text at 96 dpi: 100 ms for the first picture, 16 ms from the new content of a page to the new pixels after one changed paragraph |
| M44 | **Selecting.** Hit testing, also through groups and forms and in rotated text; lines and words, carets, selection rectangles, extraction in reading order (with the structure tree if there is one, otherwise by geometry); edges for guides; the source identifier and the position in its text for a click, and back: the caret for a position in the source | Carets and selected text agree with PDFium; vertical and right-to-left text; a click on overlapping items gives all of them, the topmost first |
| M45 | **Correct colours.** Conversion with ICC profiles (matrix and curves, `mft1`, `mft2`, `mAB`, `mBA`), intents, black point compensation, output intent as the meaning of DeviceCMYK; CalRGB, Lab, Separation, DeviceN, Indexed; conversions of 10.4 without a profile | Compared with LittleCMS for the profiles in `spec/print/icc` and the generated one; mean difference below 1, with the largest one documented |
| M46 | **Everything that is painted.** All types of shadings, tiling patterns, Type 3 glyphs; groups, isolated and knockout, all blend modes, soft masks (11.3 to 11.6) | All examples; the patches of the Ghent suite and the Altona pages for transparency (local tests) |
| M47 | **Complete pages and proofs.** Annotations, form fields, layers with their intents; for screen or for printing; overprinting, separations as single plates, total ink coverage, view of bleed and trim | Plates agree with those of MuPDF for `print-control.pdf`, `production.pdf` and `pdfx4.pdf`; the overprinting patches of the Ghent suite show no fault |
| M48 | **Editing objects.** `EditSession`: move, scale, rotate, delete, duplicate, change the order, change colours, replace images, add text, images and paths; undo and redo; damaged area; saving as an incremental update or as a new file; rules for signatures, permissions, shared forms and tagged content | After each command, the scene of the session equals the scene of the saved and opened file; undo restores the operations exactly; everything outside of the damaged area keeps its pixels, also in MuPDF and PDFium |
| M49 | **Editing text in place.** Insert, delete and replace characters in a line; size, font, colour; what follows moves along; subset of the embedded font, or a font of the caller; replacing an area by lines of a layout engine | Edited text can be extracted by all readers; a missing character is an error with its name; an example that changes the text of an invoice from another program |

**The main use** is an editor in a browser for documents that a layout engine makes from a source. The division of work
for each key that is pressed:

| Step | Who |
|---|---|
| 1. Which place in the source belongs to the click or the caret? | Telchar: hit testing with source identifiers (M44) |
| 2. Change the source, break the lines again, build the pages that change | application and layout engine |
| 3. What differs from the page before? | Telchar: `Scene::changes` (M43) |
| 4. Paint these areas and show the caret at its new place | Telchar: pixels and geometry; the application shows them |
| 5. Write the file when the person saves or prints | Telchar: `DocumentBuilder::finish`, also PDF/X-4 |

No PDF file is written or read between the keys. The time that the layout engine needs is not part of the targets. It
should say which pages it built again, so that the others are not compared.

**Order.** After M42 there are previews for simple files, after M44 everything that the editor needs from Telchar for
documents with text, drawings, images and plain colours. M45 to M47 make the picture exact and can change places. M48 and
M49 change PDF files that have no source. The main use does not need them, so they come last.

**WebAssembly.** `cargo check --target wasm32-unknown-unknown` becomes part of the checks with M41, and the tests of the
scene and the renderer run there with M43. Functions that JavaScript can call need `#[unsafe(no_mangle)]` or a third-party
crate such as `wasm-bindgen`. Both are excluded in Telchar (rules 1 and 2), so this thin layer belongs to the application.

**How pixels are judged.** No two renderers agree exactly. For each page the difference between MuPDF and PDFium is the
measure: Telchar shall not be further from the nearer of them than they are from each other, plus a small fixed margin
for edges. The Windows PDF engine decides in cases of doubt. Exact values are tested with drawings whose result can be
calculated. The files in `spec/print` are used locally and never committed, nor are pictures of them.

**Risks.**

- *Subsets:* most PDF files contain only the glyphs that they use. Typing a new character often needs the complete font,
  which the application has to supply. This cannot be solved by a library.
- *Paragraphs:* a PDF has none. Editing beyond one line needs a layout engine, or the source of the document.
- *Text from other programs* can be in pieces of single letters, or as outlines. Pieces are joined to lines by
  geometry, which is a guess; outlines stay drawings.
- *Speed* of large transparent groups and of large scans. Measured from M42 on, improved in M43 and M46.

**Not planned:** a user interface, rendering with a GPU, text recognition in scans, hinting of glyphs, playing media and 3D
models, running scripts, fonts of the system without being asked.

### Waiting: compare PDF/X-4 with ISO 15930-7 (M40)

`DocumentBuilder::pdf_x4`, `Document::check_pdfx`, the command `pdfx` and the example are done, with the rules on which
public sources agree (ADR 0033). What is missing needs things that are not here:

- The text of ISO 15930-7:2010, to confirm the rules and to settle the messages in `PdfxReport::unsettled`: signature
  fields, halftones, alternate images, attached files, `AS`, blending colour spaces, annotations in the default bleed,
  boxes beyond the `CropBox`, invisible text without a font program. Also open: versions of ICC profiles, overprinting
  with ICC-based CMYK, and which versions a header may have.
- An independent verdict: veraPDF does not check PDF/X and Acrobat Reader has no preflight, so this needs Acrobat Pro or
  pdfToolbox.

After that: PDF/X-6, PDF/A-4 and PDF/UA-2, the last two checked with veraPDF.

### Left out on purpose

- Deprecated in PDF 2.0: sound and movies, trap networks, web capture, procedure sets, OPI, XFA, usage rights,
  `NeedAppearances`, revision numbers of attributes, old encryption in new files and revision 5, `F` as path operator,
  encrypted FDF files, `Win`, `Mac` and `Unix` of launch actions. Reading keeps or reports them.
- Content items in tiling patterns and glyphs (and so `StmOwn`): these are painted repeatedly, content items only once.
- Work of a viewer: halftoning; running scripts, media and presentations (rendering is planned, see above); evaluating requirements; converting colours between devices and coordinates between map projections.
- Scripts and actions from form data: an import never adds them to a document (ADR 0018).
- Work of a layout library: line breaking, bidirectional text, rotating Latin text in vertical lines.
- Shaping beyond what PDF itself defines: positions of combining marks
  (GPOS), and scripts whose syllables are reordered, which are an error (ADR 0031). So are `avar` version 2 and fonts
  with the expert encoding of CFF.
- Limits that protect against malicious files, and choices of the writer that the standard permits, such as encodings.
- Opening other files that a document or form data name, such as appearances in them; lists and links in rich text, whose
  format is not part of PDF.
- WTPDF rules that need human judgement, for example reading order and the quality of descriptions.
