# Implementation plan

Current state: M1–M74 done, M40, M48, M53, M57 and M58 without the texts of their standards, with the limitations that CONFORMANCE.md lists.

## Version 0.6.0

About 250 errors fixed that a search through all parts found, all processors for `optimize` and `compare`, rounding of
picture sizes to the nearest pixel, and glyphs from left to right with the text they belong to (`docs/glyph-map.md`).

## Version 0.5.0

Decided on 2026-12-20: M71 to M74 of ROADMAP.md (stamps, long-term signatures, more GS1 codes, effects). All are done and released. Checking the amounts and taxes of electronic invoices is not part of Telchar.

## Version 0.4.0

Decided on 2026-12-20: M66 to M70 of ROADMAP.md (SVG images, shadows, signing on the command line, codes for payments,
PDF417, Aztec, WebP, PDF/A-2, emoji in form fields). All are done and released. PDF/X-6 and Brotli as a filter come later, if at all.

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

All milestones up to M39 are done, M40 and M48 as far as the sources allow, and M41 to M47, M49 and M50. What Acrobat Reader confirmed, what it does differently and what could not be tested is in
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
  boxes beyond the `CropBox`, invisible text without a font program, versions of ICC profiles, overprinting with
  ICC-based CMYK, and print areas. Also open: which versions a header may have.
- An independent verdict: veraPDF does not check PDF/X and Acrobat Reader has no preflight, so this needs Acrobat Pro or
  pdfToolbox.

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

### Done: M48, PDF/A-3, PDF/A-4 and PDF/UA-2 (ADR 0036)

`DocumentBuilder::pdf_a`, `pdf_ua2` and `follow_pdf_ua2`, `Document::check_pdfa` and `check_pdfua`, the commands `pdfa` and
`pdfua`, the examples `pdfa3.pdf` and `pdfa4.pdf`. The messages agree with those of veraPDF for all test files and
examples (`tools/verify_pdfa.py`). Missing for a claim of conformance: the texts of ISO 19005-3, ISO 19005-4 and
ISO 14289-2.

### Done: M49, electronic invoices (ADR 0037)

`DocumentBuilder::set_invoice`, `Document::invoice` and `check_invoice`, the command `invoice` and the example
`invoice.pdf`. All 65 samples of ZUGFeRD 2.6 are read, also the 12 whose attached files are in the wrong order; the only
problems are PNG files attached to two of them. Rules of Germany and France, text on the pages and other attached files
are checked as well. Mustang, a validator for the whole file, accepts the example and files with all profiles as PDF/A-3; it rejects PDF/A-4f,
which the specification permits.

### Done: M50, pages and text of existing files (ADR 0038, 0039)

`DocumentAssembly` merges, splits and reorders documents, with resources, links, outlines, labels, layers, fields,
attached files and structure. `Document::page_text` returns the glyphs of a page with characters and positions, and words, lines and
places of a text. Commands `assemble` and `text`, example `assembled.pdf`, `tools/verify_assembly.py` and
`tools/verify_text.py`.

### Done: M51, places of combining marks (ADR 0040)

`shape_with` applies GPOS. Glyphs and places are those of HarfBuzz for all words of `tools/verify_shaping.py`, with the test
fonts and about 30 fonts of Windows, also in written files. The text of pages with marks is read again completely.

### Done: M59, scripts whose syllables are reordered (ADR 0048)

`shape_with` shapes 33 scripts of South and South East Asia. Made-up words have the glyphs and places of HarfBuzz with
the fonts of MuPDF and Windows (`tools/verify_syllables.py`). `Document::page_text` reads the texts again completely.

### Done: M60, text of both directions and shaped form fields (ADR 0049)

`draw_text` and `shape` apply the rules of the font to text that needs them. `telchar_fonts::bidi` has the bidirectional
algorithm. Form fields, text boxes and rich text use both, also when they are filled in later
(`tools/verify_bidi.py`, `tools/verify_shaped_forms.py`).

### Done: M61 and M62, fonts of existing files (ADR 0050, 0051)

`Document::optimize` reduces embedded fonts to the glyphs in use and joins subsets of the same font.
`Document::convert_to_pdfa` embeds missing fonts from given files; 240 of 243 files of other programs can be converted.

### Done: M63 and M64, more scripts and glyphs with colours (ADR 0052, 0053)

Variation selectors, Korean from single letters, Syriac, the other scripts of the Universal Shaping Engine, and marks in
vertical text (`tools/verify_syllables.py`). Emoji are drawn in colour with Type 3 fonts
(`tools/verify_color_glyphs.py`).

### Done: M65, web fonts (ADR 0054)

`Font::parse` unpacks WOFF and WOFF2 files, with a Brotli decoder of its own (`tools/make_brotli_data.py --check`,
`tools/verify_web_fonts.py`).

### Done: audit with damaged and foreign files (ADR 0002, addendum)

307 files of other programs went through all commands and were compared with MuPDF, PDFium and pdfminer; millions of
damaged files and decoder inputs (with overflow checks) found no panic. Fixed what refused whole documents for one bad
value, what showed blank pages for damaged stream data, streams with indirect filters, and slow or wrong fonts. New:
`repair` and `tools/verify_repair.py`. Damaged values that identify something stay errors. A second round compared
text, pictures and assembled pages of the same files again: differences that remain come from other programs (MuPDF
does not read output intents of pages, takes ZapfDingbats codes as letters) or from documented choices (gray as black
ink of a CMYK output intent, images enlarged without `Interpolate` are not smoothed).

### Done: using all processors for `optimize` and `compare`

Measured in December 2026 on 8 cores (16 threads), against version 0.5.0, with files that are the same byte for byte:
`optimize` of the ITU-T T.800 standard (11 MB, many images) 2.4 s instead of 17.2 s, the PDF 2.0 standard 5.4 s instead of
14.1 s, the Altona test suite (126 MB) 34 s instead of 109 s, a ZUGFeRD appendix 2.8 s instead of 3.9 s; `compare` of the
T.800 standard with a stamped copy 3.4 s instead of 18.6 s, of the PDF 2.0 standard 5.8 s instead of 23.3 s.
Each thread gets a `Document::for_thread` copy. Before this, `optimize` unpacked the fonts that stay whole once for every
other font program, and built the path of keys to every object without using it. Making a document with text is about
a fifth faster, because Flate compression is. Link-time optimization was tried and changed nothing. Drawing a single page
has no single slow part left; it is the next candidate for threads, in bands of the page.

### Done: drawing whole pages faster, and reading fonts

Measured in December 2026 with the first 300 pages of the PDF 2.0 standard at 96 dpi, on one core: the pictures of
glyphs are now kept (ADR 0034), so that a `Preview` needs 14 ms for a page instead of 31 ms (median 9 ms instead of
28 ms); MuPDF needs 8 ms and PDFium 5 ms. `render_page` needed 34 ms instead of 45 ms, because it began with nothing and
read the fonts of every page again. Now a `Document` keeps its fonts (up to 128 fonts or 32 MiB), their programs are
decoded once instead of up to three times, and CFF glyphs are no longer interpreted for widths that nobody asks for: 60
pages of the standard need 26 ms each instead of 33 ms, and reading a font takes about two thirds of the time
(`font_times`, an example of `telchar-render`; the pictures of 658 files are the same as before). What remains is mostly
decompression of the programs, and the pictures of glyphs, which only `Preview` keeps: programs that draw many pages
should still use one. Several pages can be drawn at the same time if each thread has its own
document, now from `Document::for_thread` (8 times as fast with 16 threads on 8 cores).

### Where M49 and M50 come from: a comparison with OpenPDF 4

OpenPDF (Java) was built and run in December 2026. Of 16 files that it wrote as PDF/X-4, the 7 sound ones had no
messages from `telchar pdfx`, and all 9 that break a rule had; OpenPDF itself refused one file. What it could do and Telchar
could not was the source of these milestones. Its code is under the LGPL and MPL and is not a source for ours.

**What to build for PDF/X-4 and ZUGFeRD, step by step, and what is not needed:** [print-and-invoices.md](print-and-invoices.md).

**Use by an application** was tried in December 2026 with the example `letter.rs` (letter and invoice over several pages,
only with the public API). It led to `justified`, `draw_shaped_text`, `with_tag`, `with_artifact`, texts in forms and
hyphens for fonts without them. Breaking lines and pages stays the work of the application or of a layout library.

Without a date: PDF/X-6; Brotli as a filter and encryption for recipients with ML-KEM, both
outside of ISO 32000-2. Tables, page layout and HTML belong to a layout engine.

### Left out on purpose

- Deprecated in PDF 2.0: sound and movies, trap networks, web capture, procedure sets, OPI, XFA, usage rights,
  `NeedAppearances`, revision numbers of attributes, old encryption in new files and revision 5, `F` as path operator,
  encrypted FDF files, `Win`, `Mac` and `Unix` of launch actions. Reading keeps or reports them.
- Content items in tiling patterns and glyphs (and so `StmOwn`): these are painted repeatedly, content items only once.
- Work of a viewer: halftoning; running scripts, media and presentations (for rendering see above); evaluating requirements; converting colours between devices and coordinates between map projections.
- Scripts and actions from form data: an import never adds them to a document (ADR 0018).
- Work of a layout library: line breaking, placing the runs of bidirectional text (fonts `bidi` tells their order), rotating Latin text in vertical lines.
- The Syriac abbreviation mark (ADR 0052), `avar` version 2 and fonts with the expert encoding
  of CFF, which are an error.
- Limits that protect against malicious files, and choices of the writer that the standard permits, such as encodings.
- Opening other files that a document or form data name, such as appearances in them; lists and links in rich text, whose
  format is not part of PDF.
- Parts of SVG that still images rarely use (ADR 0055), which are an error; time-stamps over `https://` on the command line (ADR 0057).
- WTPDF rules that need human judgement, for example reading order and the quality of descriptions.
