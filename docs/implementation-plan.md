# Implementation plan

Current state: M1–M39 done, with the limitations that CONFORMANCE.md lists.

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

All milestones up to M39 are done. What Acrobat Reader confirmed, what it does differently and what could not be tested is in
[viewers.md](viewers.md).

### Next: M40 PDF/X-4 (ISO 15930-7:2010)

PDF/X-4 is a restriction of PDF 1.6, not a part of PDF 2.0 (that is PDF/X-6, ISO 15930-9). Telchar can write
everything that such a file contains; what is missing is a mode that enforces the rules, and a check of existing files.
The text of ISO 15930-7 is not in `spec/`. The rules below come from secondary sources: the PDF/X-6 application notes of
printtechnologies.org, the Library of Congress (fdd000124), iText, mPDF and other projects, and the X-4 files of the
Altona and Ghent suites. They must be compared with the standard before a file is called conforming.

| Part | Rules on which the sources agree | Exists already |
|---|---|---|
| Version | based on PDF 1.6; the files of both suites have the header 1.7, object streams and cross-reference streams | `DocumentBuilder::with_version` |
| Identification | `pdfxid:GTS_PDFXVersion` = `PDF/X-4`, namespace `http://www.npes.org/pdfx/ns/id/` | `Metadata::properties`, no field of its own |
| Metadata | XMP with title, the dates, `xmpMM` `DocumentID`, `VersionID`, `RenditionClass`; `pdf:Trapped` `True` or `False`; same values in the information dictionary | all but `xmpMM` as fields |
| Output intent | one for the document, `GTS_PDFX`, embedded printer profile for gray, RGB or CMYK; none for pages | `OutputIntent` also accepts display profiles |
| Colour | device colours only if they fit the output intent or a default colour space; one alternate for each spot colour | colour spaces, default colour spaces, reader; no such check |
| Boxes | `TrimBox` or `ArtBox`, not both, inside `BleedBox` and `MediaBox` | page boundaries |
| Fonts | all embedded | always for text of pages; form fields may use standard fonts |
| Forbidden | encryption, scripts and actions, form fields and annotations inside the `BleedBox`, PostScript and reference XObjects, external data, OPI, transfer functions, LZW | readers for all of these |
| Permitted | transparency, layers, JPEG 2000, JBIG2, 16-bit images, OpenType fonts | yes |

Only the standard can settle: versions of ICC profiles, the blending colour space of page groups, overprinting with
ICC-based CMYK, `AS` in layer configurations, halftones, alternate images, attached files, signatures, annotations that touch
the `BleedBox`, and whether the header 1.7 is right.

Steps: (1) `DocumentBuilder` for PDF/X-4, which adds identification and metadata and refuses what is forbidden;
(2) `Document::check_pdfx` and the CLI command `pdfx`; (3) an example with a CMYK profile that may be redistributed, spot
colours, transparency and layers; (4) the files of the Altona and Ghent suites have to pass, altered copies have to fail.
First, examine what `telchar check` reports for files of the Ghent suites (7.5.4 free objects, F.4.2 hint tables, 14.3.2
metadata): the files or the checks are wrong. veraPDF does not check PDF/X and Acrobat Reader has no preflight, so an
independent verdict needs Acrobat Pro or pdfToolbox.

After that: PDF/X-6, PDF/A-4 and PDF/UA-2, the last two checked with veraPDF.

### Left out on purpose

- Deprecated in PDF 2.0: sound and movies, trap networks, web capture, procedure sets, OPI, XFA, usage rights,
  `NeedAppearances`, revision numbers of attributes, old encryption in new files and revision 5, `F` as path operator,
  encrypted FDF files, `Win`, `Mac` and `Unix` of launch actions. Reading keeps or reports them.
- Content items in tiling patterns and glyphs (and so `StmOwn`): these are painted repeatedly, content items only once.
- Work of a viewer: rendering, compositing, halftoning and scan conversion; running scripts, media and
  presentations; evaluating requirements; converting colours between devices and coordinates between map projections.
- Scripts and actions from form data: an import never adds them to a document (ADR 0018).
- Work of a layout library: line breaking, bidirectional text, rotating Latin text in vertical lines.
- Shaping beyond what PDF itself defines: positions of combining marks
  (GPOS), and scripts whose syllables are reordered, which are an error (ADR 0031). So are `avar` version 2 and fonts
  with the expert encoding of CFF.
- Limits that protect against malicious files, and choices of the writer that the standard permits, such as encodings.
- Opening other files that a document or form data name, such as appearances in them; lists and links in rich text, whose
  format is not part of PDF.
- WTPDF rules that need human judgement, for example reading order and the quality of descriptions.
