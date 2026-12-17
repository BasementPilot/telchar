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

All milestones up to M39 are done, M40 as far as the sources allow, and M41 to M47. What Acrobat Reader confirmed, what it does differently and what could not be tested is in
[viewers.md](viewers.md).

### Done: M41 to M45, images of pages (ADR 0034)

Data in, image out: Telchar gets a page, from a file or from a `PageBuilder`, and returns its picture in any resolution.
The main use is an editor in a browser. A layout engine places the text and knows where each character is, so clicks,
carets, selection and line breaks are not the work of Telchar. When the document is saved, the same page becomes the PDF.

What exists and is used again: content parser, colour spaces, functions, shadings, image decoders, glyph outlines of all
font formats, the selection and positions of glyphs, visibility of layers. New since M41 are scan conversion and a PNG
encoder, since M43 conversion with ICC profiles, since M44 compositing of groups, and since M45 inks.

| | Content | Done when |
|---|---|---|
| M41 (done) | **First previews.** Crate `telchar-render`: fills, strokes, dashes, clipping, text, images with masks, device colours, anti-aliasing (10.7). Size by dpi, by scale or to fit a frame; page box, rotation, background. PNG encoder. CLI `render` | Text, vector graphics and image examples pass the comparison below; a page from a `PageBuilder` gives the same pixels as the written file; damaged files give warnings, no panics |
| M42 (done) | **Speed while typing.** `Preview`: finds what differs between the old and the new page and paints only that; caches for glyphs and images; benchmark, natively and as WebAssembly | Same pixels as painting the whole page, also after random changes. Times are measured and documented. Target in a browser on one thread for an A4 page of text at 96 dpi: 100 ms for the first picture, 16 ms after one changed paragraph (measured: 84 ms and 8 ms, ADR 0034) |
| M43 (done) | **Correct colours.** Conversion with ICC profiles, intents, black point compensation; the output intent as the meaning of DeviceCMYK; CalRGB, Lab, spot colours | Compared with LittleCMS for the profiles in `spec/print/icc` and the generated one: mean difference below 1, the largest one documented (reached: at most 0.07 and 1, ADR 0034) |
| M44 (done) | **Everything that is painted.** Shadings, patterns, Type 3 glyphs, transparency groups, blend modes, soft masks (11.3 to 11.6) | All examples against MuPDF and PDFium; the transparency patches of the Ghent and Altona files (local tests) |
| M45 (done) | **Proofs.** Annotations, form fields, layers; for screen or for printing; overprinting, single plates, view of bleed and trim | Plates agree with those of MuPDF for `print-control.pdf`, `production.pdf` and `pdfx4.pdf` |

There is now everything that the editor needs from Telchar. The targets do not include the time of the layout engine, which says which pages it
built again.

**How pixels are judged.** No two renderers agree exactly. For each page the difference between MuPDF and PDFium is the
measure: Telchar shall not be further from the nearer of them than they are from each other, plus a small fixed margin
for edges. Exact values are tested with drawings whose result can be calculated. The files in `spec/print` are used
locally and never committed, nor are pictures of them. `tools/verify_render.py` does this.

**WebAssembly.** All crates compile for `wasm32-unknown-unknown` (built in every check, see AGENTS.md), and drawing
pages was run there with `tools/measure_speed.mjs`. `cargo check` is not enough: it does not find numbers that are too
large for 32 bits.

**Not planned:** everything of the editor itself, changing the content of PDF files from other programs, rendering with a
GPU, hinting of glyphs, playing media and 3D models, fonts of the system without being asked.

### Waiting: compare PDF/X-4 with ISO 15930-7 (M40)

`DocumentBuilder::pdf_x4`, `Document::check_pdfx`, the command `pdfx` and the example are done, with the rules on which
public sources agree (ADR 0033). What is missing needs things that are not here:

- The text of ISO 15930-7:2010, to confirm the rules and to settle the messages in `PdfxReport::unsettled`: signature
  fields, halftones, alternate images, attached files, `AS`, blending colour spaces, annotations in the default bleed,
  boxes beyond the `CropBox`, invisible text without a font program. Also open: versions of ICC profiles, overprinting
  with ICC-based CMYK, and which versions a header may have.
- An independent verdict: veraPDF does not check PDF/X and Acrobat Reader has no preflight, so this needs Acrobat Pro or
  pdfToolbox.
- Checks that can be added without them: X2 in [print-and-invoices.md](print-and-invoices.md).

### Done: M46, the Arlington PDF Model

`tools/verify_arlington.py` checks the objects of all examples with the build of veraPDF for this model. The one file that
it cannot open is encrypted for recipients. In December 2026 three messages were right and led to changes:

- `N` was missing in perspective projections without explicit planes (Table 316), and `check` did not report it.
- `DW` was a real number in PDF/X-4 files, which are PDF 1.6; it may be one only since PDF 2.0 (Table 115).
- A field that gets more widgets from a template had `DA` only in the widgets (Table 228).

All others are explained in the tool, each with the clause that decides. The model is stricter than the standard, or says
something else, in about twenty places, so it is a source of questions and not of rules; `Document::check` takes nothing
from it.

### Done: M47, RGB colours as inks (ADR 0035)

`InkConverter` converts colours and images with the profiles of both sides, for all intents, with black point
compensation and, if wanted, with black ink only for grays. The results agree with LittleCMS for six profiles of presses
(`tools/verify_inks.py`), and the example `inks.pdf` has no messages from `check_pdfx`.

### Next: M48 to M50, from a comparison with OpenPDF 4

OpenPDF (Java) was built and run in December 2026. Of 16 files that it wrote as PDF/X-4, the 7 sound ones had no
messages from `telchar pdfx`, and all 9 that break a rule had; OpenPDF itself refused one file. What it can do and Telchar
cannot is the source of this list. Its code is under the LGPL and MPL and is not a source for ours.

| | Content | Done when |
|---|---|---|
| M48 | **PDF/A and PDF/UA.** Writing and checking PDF/A-3 (based on PDF 1.7), PDF/A-4 with 4e and 4f, and PDF/UA-2: identification, extension schemas for XMP, output intent, forbidden features. Open: associated files (14.13) need PDF 2.0 today, but PDF/A-3 permits them in PDF 1.7; whether older levels and PDF/UA-1 are worth it | veraPDF accepts sound files and refuses altered ones |
| M49 | **ZUGFeRD / Factur-X.** Electronic invoices: a PDF/A-3 file, or PDF/A-4f, which ZUGFeRD 2.6 permits too, with the XML of the invoice attached as associated file, its relationship, and the XMP entries for profile, version and file name with their extension schema. Finding and extracting the XML of existing invoices. The application brings the XML: Telchar neither makes it nor checks its amounts. Needs M48 | veraPDF accepts the files as PDF/A-3 and PDF/A-4f; a free validator for ZUGFeRD accepts it with a sample invoice; invoices of other programs are read, among them all 65 samples of ZUGFeRD 2.6 (local tests) |
| M50 | **Pages and text of existing files.** Merging, splitting and reordering, with resources, links, outlines, layers, fields and structure; text of a page with positions (9.10) | Compared with pypdf, qpdf, MuPDF and pdfminer |

**What to build for PDF/X-4 and ZUGFeRD, step by step, and what is not needed:** [print-and-invoices.md](print-and-invoices.md).
For ZUGFeRD only PDF/A-3 and PDF/A-4f of M48 are necessary.

Found with the samples of ZUGFeRD 2.6 (`spec/zugferd/`), all of which veraPDF accepts as PDF/A-3, to be solved in M49:

- In 12 of the 65 invoices the name tree of the attached files is not sorted (7.9.6). `Document::check` reports that
  rightly, but listing the files stops with an error. It shall return the files and report the fault.
- All 65 name each attached file twice in `AF` of the catalog. The XML of such a file is one invoice, not two.

Before M48 and M49: which texts are available (ISO 19005-3 and -4, ISO 14289-2; the ZUGFeRD specification is in
`spec/zugferd/`) and under which terms, also for using its samples as fixtures. Without a text, the same holds as for PDF/X-4: no claim of conformance.

Without a date: PDF/X-6; XFDF; barcodes; GIF, BMP and TIFF as input; Brotli and encryption for recipients with ML-KEM, both
outside of ISO 32000-2. Tables, page layout and HTML belong to a layout engine.

### Left out on purpose

- Deprecated in PDF 2.0: sound and movies, trap networks, web capture, procedure sets, OPI, XFA, usage rights,
  `NeedAppearances`, revision numbers of attributes, old encryption in new files and revision 5, `F` as path operator,
  encrypted FDF files, `Win`, `Mac` and `Unix` of launch actions. Reading keeps or reports them.
- Content items in tiling patterns and glyphs (and so `StmOwn`): these are painted repeatedly, content items only once.
- Work of a viewer: halftoning; running scripts, media and presentations (for rendering see above); evaluating requirements; converting colours between devices and coordinates between map projections.
- Scripts and actions from form data: an import never adds them to a document (ADR 0018).
- Work of a layout library: line breaking, bidirectional text, rotating Latin text in vertical lines.
- Shaping beyond what PDF itself defines: positions of combining marks
  (GPOS), and scripts whose syllables are reordered, which are an error (ADR 0031). So are `avar` version 2 and fonts
  with the expert encoding of CFF.
- Limits that protect against malicious files, and choices of the writer that the standard permits, such as encodings.
- Opening other files that a document or form data name, such as appearances in them; lists and links in rich text, whose
  format is not part of PDF.
- WTPDF rules that need human judgement, for example reading order and the quality of descriptions.
