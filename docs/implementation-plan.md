# Implementation plan

Current state: M1–M24 done, with the limitations that CONFORMANCE.md lists. M25–M39
below close them.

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
## (done) M16 annotations (ADR 0010). Follow-ups: applying redactions, rich text, curved paths, screen, 3D and rich media annotations, tagging annotations in existing files
## (done) M17 image gaps (ADR 0011). Follow-ups: `Interpolate`, colour chunks of PNG without a profile
## (done) M18 font gaps (ADR 0012). Follow-ups: CFF2, vertical kerning, CFF in simple fonts
## (done) M19 actions and presentations (ADR 0013). Follow-ups: events of annotations other than widgets, scripts in streams
## (done) M20 Type 3 fonts (ADR 0014)
## (done) M21 document parts and requirements (ADR 0015). Follow-ups: changing the parts of existing files, requirements with `Encrypt` and `DigSig`
## (done) M22 collections and wrapper documents (ADR 0016). Follow-ups: changing the collections of existing files
## (done) M23 measures and maps (ADR 0017). Follow-ups: changing the viewports of existing files
## (done) M24 forms data format (ADR 0018). Follow-ups: pages from templates, icons, East Asian encodings

## Next: closing the gaps in PDF 2.0

Every limitation in CONFORMANCE.md belongs to a milestone here or to "Left out on purpose"
below. A milestone that closes a gap removes it from the matrix; one that finds a new gap adds it to both.
M25 to M39 come in this order, unless something else is needed first. A milestone can be split into several commits.

| # | Milestone | Clauses | What is missing | Checked with, besides MuPDF and pypdf |
|---|---|---|---|---|
| M25 | Rich text | 12.7.4.3, 12.5.6.2, 12.5.6.6, 12.7.8 | `DS` and `RV` of text fields: reading, writing, filling in, appearances; `RC` and `DS` of annotations and free text; rich text in FDF; `ExData` | Acrobat Reader |
| M26 | Applying redactions | 12.5.6.23 | Removing text, vector graphics, images, inline images, forms and annotations under the marks, also from marked content, `ActualText` and structure; `RO`; a new file without earlier revisions; a search for what remains | PDFium, qpdf, pdfminer |
| M27 | Images | 8.9.3–8.9.7, 11.6.5.2, 7.3.8 | `Interpolate`, `Decode`, `Intent`, alternate images, `Matte`; PNG chunks `gAMA`, `cHRM`, `sRGB`, `cICP`; inline images in patterns and Type 3 fonts, their size limit when reading; `DL`; external stream data as an explicit choice of the caller, never by itself | PDFium |
| M28 | Image filters | 7.4.6–7.4.9 | Decoding DCT, CCITTFax, JBIG2 and JPX; embedding CCITT, JBIG2 and JPX data as images; the remaining JPEG processes | Pillow, PDFium |
| M29 | Content and graphics | 8.4.5, 8.5.2, 8.6.5.8, 8.6.5.9, 8.6.7, 8.6.8, 8.7.3, 8.7.4, 8.10.4, 8.11.3, 10.4–10.7, 7.10, 9.3, 9.4 | `Font`, `BG`, `UCR`, `TR`, `HT` and `HTO` as data (not applied); `v`, `y`, `SC`, `sc`, `TD`, `'` and `"` in the builder; `ExtGState` of shading patterns; reference XObjects; `Range` and `Order 3` of functions, reading functions; diagnostics of uncoloured cells; visibility by layers across nested forms; tests of rendering intents and overprint | Ghostscript (separations, halftones) |
| M30 | Colour and print production | 8.6.5.5, 8.6.6.3–8.6.6.5, 14.11.3, 14.11.4–14.11.6, 12.5.6.20 | `Alternate` and `Metadata` of ICC profiles; Indexed tables as streams; `DestOutputProfileRef`, `MixingHints`, `SpectralData`; separation dictionaries; `Trapped`; colorants and `MarkStyle` of printer's marks; NChannel checked by rendering | Ghostscript, veraPDF |
| M31 | Metadata and document data | 14.3.2, 14.3.4, 14.5, 7.12, 7.7.2, 7.7.3.3, 7.7.4, 7.11, 14.9.2, 7.9.6, 7.9.7, 12.7.7 | Metadata of any object, XMP as data when reading and not only as text; page-piece dictionaries; extensions of other developers; validation of the other catalog and page entries; all name trees of the name dictionary; named pages and templates; `RF`, `ID` and `V` of file specifications; BCP 47; `Limits` of intermediate nodes | qpdf |
| M32 | Structure | 14.7.2, 14.7.5, 14.7.6, 14.8.5, 14.9.6, 14.6, 14.13, 12.5 | `ClassMap`, revision numbers, all Layout attributes, attribute values when reading; content items in form XObjects; pronunciation; property lists as resources; associated files of graphics objects; tagging annotations in existing files; more rules of WTPDF | veraPDF |
| M33 | Annotations | 12.5.4–12.5.6, 12.6.3, 8.11.4 | Border styles and `Border` for all types; `Path` of polygons, polylines and ink; down and rollover appearances; own icons; `BM`, highlighting modes; additional actions; `ListMode`, states by zoom and language checked with a viewer; projection annotations | Acrobat Reader, PDFium |
| M34 | Forms and actions | 12.5.6.19, 12.7.4, 12.7.6, 12.7.8, 12.6.4 | Button icons and captions; the remaining submit flags; form fields with Type 3 fonts, with other Type 0 fonts, and with Symbol and ZapfDingbats; FDF: icons, templates, `Differences`, embedded files, East Asian encodings, annotations in layers, contents of selected files; `Win`, `Mac`, `Unix` of launch actions; scripts as streams | Acrobat Reader |
| M35 | Security | 7.6.5, 7.6.7, 12.7.5.5, 12.8 | Public-key security handlers; checking the security handler of an encrypted payload; PKCS #12 keys; seed values; legal attestations; `Changes`, `Prop_Build`, `Prop_AuthTime`; `TU` and `TS`; BER indefinite lengths; delta and indirect CRLs, name and policy constraints; templates and structure changes after signing | OpenSSL, pyHanko, Acrobat Reader |
| M36 | Changing existing files | 12.3.5, 12.9, 14.12, 12.11, 7.5.8.4, Annex F | Collections, viewports, document parts and requirements of existing files; all requirements with `Encryption`, `DigSig`; writing hybrid-reference files; linearized files with threads, thumbnails and renditions, the remaining hint tables, the overflow hint stream | qpdf (`--check-linearization`) |
| M37 | Fonts | 9.2–9.10 | CFF2; Type 1 charstrings; CFF and Type 1 in simple fonts; variable fonts at a chosen instance; embedded CMap files and the other predefined CMaps; several characters per code; `StemV`; vertical kerning; GSUB ligatures and contextual forms; diagnostics of Type 3 bounding boxes and direct font objects | fontTools, PDFium |
| M38 | Multimedia and 3D | 13, 12.5.6.18, 12.5.6.24, 12.5.6.25, 12.6.4.14, 12.6.4.16, 12.6.4.18, 12.10 | Screen annotations with renditions, 3D annotations with views, rich media, their actions, geospatial data of 3D. The media are embedded, not interpreted | Acrobat Reader |
| M39 | Tests that no program here could do | 12.2–12.10, 14.12, ISO/TS 32003, 32004 | Portfolios, presentation steps, remote targets, measures, maps and printing of watermarks in a viewer; AES-GCM and integrity protection in a second reader; canonical equivalence of folder names | Acrobat Reader |

After that: PDF/A-4 and PDF/UA-2 identification schemas, checked with veraPDF.

### Left out on purpose

- Deprecated in PDF 2.0: sound and movies, trap networks, web capture, procedure sets, OPI, XFA, usage rights,
  `NeedAppearances`, old encryption in new files and revision 5, `F` as path operator. Reading keeps or reports them.
- Work of a viewer: rendering, compositing, halftoning and scan conversion; running scripts, media and
  presentations; evaluating requirements; converting colours between devices and coordinates between map projections.
- Work of a layout library: line breaking, bidirectional text, rotating Latin text in vertical lines.
- Limits that protect against malicious files, and choices of the writer that the standard permits, such as encodings.
- WTPDF rules that need human judgement, for example reading order and the quality of descriptions.
