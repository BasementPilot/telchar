# Roadmap

Milestones are implemented in dependency order. A milestone is complete only
when every item is implemented, tested (positive, negative, edge cases), and
its output verified by an independent reader. See CONFORMANCE.md for the
clause-level status.

| # | Milestone | Clauses | Status |
|---|---|---|---|
| M1 | Syntax: lexical conventions and objects | 7.2, 7.3 (errata #300, #327, #379) | Done |
| M2 | File structure: header, xref table, trailer, incremental updates, file identifiers | 7.5.1–7.5.6, 14.4 | Done |
| M3 | Document structure and vector graphics: catalog, page tree, inheritance, resources, content streams, path/colour/state operators | 7.7.1–7.7.3, 7.8, 7.9.5, 8.2–8.6 (device colour), Annex A | Done |
| M4 | Filters: ASCIIHex, ASCII85, RunLength, LZW, Flate (inflate + deflate), predictors; filtered stream writing | 7.4 | Done |
| M5 | Compressed file structure: object streams, cross-reference streams, hybrid files | 7.5.7, 7.5.8 | Done |
| M6 | Native fonts and text (`telchar-fonts`): TrueType/OpenType parsing, metrics, cmap, kerning, subsetting, embedding, CIDFontType2, Type 0, ToUnicode, text operators, measurement | 9.2–9.10 | Done |
| M6b | OpenType fonts with CFF outlines (CIDFontType0) | 9.7.4.2, 9.9 | Done; see M18 |
| M7 | Images (`telchar-images`): image XObjects, SMask, colour keys, Indexed, PNG decoding, JPEG pass-through (DCTDecode) | 8.9, 11.6.5 | Done |
| M8 | Text strings, dates, metadata (XMP written natively), document information | 7.9.2–7.9.4, 14.3 | Done |
| M9 | Navigation and interactivity: name/number trees, destinations, outlines, link annotations, page labels | 7.9.6, 7.9.7, 12.3, 12.4, 12.5 | Done |
| M10 | Form XObjects, ExtGState, blend modes, axial/radial shadings and shading patterns, Type 2/3 functions | 8.4.5, 8.7.4, 8.10, 7.10, 11.3 | Done |
| M10b | ICC and calibrated colour spaces, Separation/DeviceN, tiling patterns, all shading types, Type 0/4 functions, transparency groups, soft-mask dictionaries, output intents | 8.6.5, 8.6.6, 8.7.3, 8.7.4.5, 7.10, 11.4, 11.6, 14.11.5 | Done (limitations in CONFORMANCE.md) |
| M11 | Tagged PDF and accessibility: marked content, artifacts, structure tree, namespaces, attributes, nesting rules, structure destinations, WTPDF checks (subset) | 14.6–14.9, 12.3.2.3, Annex L, ISO/TS 32005 | Done (limitations in CONFORMANCE.md; checked with veraPDF) |
| M12 | Encryption: standard security handler with AES-256 in CBC and GCM mode, reading and updating of RC4/AES-128 files (`telchar-crypto`) | 7.4.10, 7.6, ISO/TS 32003 | Done (password-based; public-key handlers 7.6.5 are a follow-up) |
| M13 | Digital signatures and integrity: signature fields, CAdES, time-stamps, certification and field locks, long-term validation data, verification with analysis of later changes, MACs of encrypted files (`telchar-pki`) | 12.7.5.5, 12.8, ISO/TS 32001, 32002, 32004 | Done (limitations in CONFORMANCE.md) |
| M14 | Linearization (writing and checking), embedded and associated files, file attachment annotations, encryption of attachments only, optional content (layers) | Annex F, 7.11, 14.13, 12.5.6.15, 7.6.6, 8.11 | Done (limitations in CONFORMANCE.md) |
| M15 | Interactive forms: text, choice and button fields, appearances, filling in, checks, tagged forms | 12.5.6.19, 12.7.3–12.7.6, 14.8.5.6 | Done (limitations in CONFORMANCE.md) |
| M16 | Annotations: notes, text boxes, lines, shapes, text markup, stamps, ink, watermarks, printer's marks, redaction marks; replies and states; adding to and removing from existing files | 12.5.2–12.5.6, 14.11.3 | Done (limitations in CONFORMANCE.md) |
| M17 | Images: stencil and explicit masks, progressive JPEG, embedded ICC profiles, inline images, checks of image dictionaries | 7.4.8, 8.9.5–8.9.7 | Done (limitations in CONFORMANCE.md) |
| M18 | Fonts: subsets of CFF fonts, CID-keyed CFF, vertical writing | 9.2.4, 9.7.4, 9.9 | Done (limitations in CONFORMANCE.md) |
| M19 | Actions and presentations: all actions except multimedia, events, scripts, viewer preferences, page boundaries, transitions, presentation steps, articles, thumbnails | 12.2, 12.3.4, 12.4.3, 12.4.4, 12.6, 12.7.6.4, 14.11.2 | Done (limitations in CONFORMANCE.md) |
| M20 | Type 3 fonts: bitmap fonts, pictograms, coloured glyphs | 9.6.4 | Done (limitations in CONFORMANCE.md) |
| M21 | Document parts, actions that go to them, document requirements | 14.12, 12.6.4.5, 12.11 | Done (limitations in CONFORMANCE.md) |
| M22 | Collections with folders and navigators, unencrypted wrapper documents | 12.3.5, 12.3.6, 7.11.6, 7.6.7 | Done (limitations in CONFORMANCE.md) |
| M23 | Measures, viewports, dimension lines, maps | 12.9, 12.10 | Done (limitations in CONFORMANCE.md) |
| M24 | Forms data format (FDF) | 12.7.8 | Done (limitations in CONFORMANCE.md) |
| M25 | Rich text of fields and annotations | 12.7.4.3, 12.5.6.2, 12.5.6.6 | Done (limitations in CONFORMANCE.md) |
| M26 | Applying redactions | 12.5.6.23 | Done (limitations in CONFORMANCE.md) |
| M27 | Images: `Decode`, `Interpolate`, alternate images, matte colours, colours of PNG files, data in external files | 7.3.8, 8.9.3–8.9.7, 11.6.5.2 | Done (limitations in CONFORMANCE.md) |
| M28 | Image filters: CCITTFax, JBIG2, JPX and DCT | 7.4.6–7.4.9 | Done (limitations in CONFORMANCE.md) |
| M29 | Parameters for devices, halftones, functions from files, reference XObjects, remaining operators | 7.10, 8.4–8.11, 9.4, 10.4–10.7 | Done |
| M30 | Colour and print production: alternate spaces, output intents, separations, printer's marks | 8.6.5.5, 8.6.6, 14.11.3–14.11.6 | Done |
| M31 | Metadata and document data: XMP of any object, page pieces, extensions, names, templates, languages | 7.7, 7.9.6, 7.11, 7.12, 12.7.7, 14.3, 14.5, 14.9.2 | Done |
| M32 | Structure: classes, all Layout attributes, attribute values, content items in forms, pronunciation, tagging annotations in existing files, more rules of WTPDF | 14.6–14.9, 14.13, 12.5 | Done |
| M33 | Annotations: all border styles, curves, own icons and appearances, blend modes, visible links, projection annotations, `ListMode` | 12.5, 8.11.4 | Done |
| M34 | Forms and actions: icons, captions and other looks of buttons, all submit options, more fonts in fields, tab stops and vertical alignment of rich text, all entries of form data, scripts in streams | 12.5.6.19, 12.6.4, 12.7 | Done |
| M35 | Security: encryption for recipients, PKCS #12, seed values, legal attestations, all entries of signatures and validation data, delta and indirect revocation lists, name and policy constraints, templates and structure after signing | 7.6.5, 7.6.7, 12.7.5.5, 12.8 | Done |
| M36 | Changing existing files: form fields on templates, pages made from templates, also those of form data; collections, attached files, viewports, document parts and requirements of existing files; hybrid-reference files; all hint tables of linearized files | 7.5.8.4, 12.3.5, 12.7.7, 12.7.8, 12.9, 12.11, 14.12, Annex F | Done |
| M37 | Fonts: Type 1, CFF and CFF2, instances of variable fonts, simple fonts, shaping with ligatures and Arabic forms, all predefined and embedded CMaps, diagnostics of Type 3 glyphs and of fonts in WTPDF | 9.2–9.10, 14.8.2.5.3 | Done |
| M38 | Multimedia and 3D: renditions and screen annotations, 3D artwork with views, measurements and comments, rich media, their actions | 12.5.6.18, 12.5.6.24, 12.5.6.25, 12.6.4, 12.10, 13 | Done |
| M39 | The remaining tests, listed in docs/implementation-plan.md | 7–14 | Done, see docs/viewers.md |
| M40 | PDF/X-4: writing and checking files for print production | ISO 15930-7 | Rules of public sources done (ADR 0033); comparison with the text of the standard is missing |
| M41 | Images of pages as PNG in any resolution: `telchar-render` | 8, 9, 10.7 | Done (ADR 0034); what is not drawn exactly is in the warnings |
| M42 | Painting only what has changed, fast enough for typing in a browser (WebAssembly) | — | Done (ADR 0034) |
| M43 | Colour conversion with ICC profiles for previews | 8.6, 10.3, 10.4 | Done (ADR 0034) |
| M44 | Rendering shadings, patterns, Type 3 glyphs, transparency | 8.7, 9.6.4, 11 | Done (ADR 0034) |
| M45 | Proofs: annotations, layers, overprinting, separations | 8.6.7, 8.11, 10.8, 12.5 | Done (ADR 0034) |
| M46 | Own files checked against the Arlington PDF Model | 7–14 | Done |
| M47 | Converting RGB colours and images to CMYK | 8.6, 10.3 | Done |
| M48 | PDF/A-3, PDF/A-4 and PDF/UA-2: writing and checking | ISO 19005, ISO 14289-2 | Rules of veraPDF done (ADR 0036); comparison with the texts of the standards is missing |
| M49 | ZUGFeRD / Factur-X: electronic invoices: writing, reading and checking | 14.13, ISO 19005-3 | Done (ADR 0037) |
| M50 | Merging, splitting and reordering files; text of pages with positions | 7.7, 9.10 | Done (ADR 0038, 0039) |
| M51 | Places of combining marks (GPOS) | 9.3.7, 9.4 | Done (ADR 0040) |
| M52 | Barcodes (`telchar-barcodes`): QR Code, Data Matrix, GS1, Code 128, EAN, UPC, Code 39, ITF | 8.5 | Done (ADR 0041) |
| M53 | Form data as XML (XFDF): fields and annotations | 12.7.8, ISO 19444-1 | Done without the text of ISO 19444-1 (ADR 0042) |
| M54 | Smaller files (`Document::optimize`), JPEG encoder | 7.3 to 7.5, 8.9 | Done (ADR 0043) |
| M55 | Comparing two documents: text and pictures of pages | 9.10 | Done (ADR 0044) |
| M56 | GIF, BMP and TIFF files as input | 8.9 | Done (ADR 0045) |
| M57 | PDF/UA-1: writing and checking | ISO 14289-1 | Done (ADR 0046), without the text of the standard |
| M58 | Converting existing files to PDF/A | ISO 19005 | Done (ADR 0047), without the texts of the standards |
| M59 | Scripts whose syllables are reordered: India, Khmer, Myanmar, Tibetan and others | 9.4 | Done (ADR 0048) |
| M60 | Text of both directions, shaped text in form fields and with `draw_text` | 9.4, 12.7.4.3 | Done (ADR 0049) |
| M61 | Subsets of fonts in existing files, joining subsets | 9.9.2 | Done (ADR 0050) |
| M62 | Embedding missing fonts from given files for PDF/A | 9.9, ISO 19005 | Done (ADR 0051) |
| M63 | Variation selectors, Korean from single letters, Syriac, rare scripts, marks in vertical text | 9.4, 9.7.4.3 | Done (ADR 0052) |
| M64 | Glyphs with colours (emoji) | 9.6.4 | Done (ADR 0053) |
| M65 | Web fonts (WOFF, WOFF2) as font files | 9.9 | Done (ADR 0054) |
| M66 | SVG images, also as glyphs of fonts | 8.10 | Done (ADR 0055); what still images rarely use is an error |
| M67 | Soft shadows, glows, filters of SVG images | 11.6.5 | Done (ADR 0056) |
| M68 | Signing on the command line, with time-stamps | 12.8 | Done (ADR 0057) |
| M69 | Codes for payments: SEPA transfers, Swiss QR-bills | 8.5 | Done (ADR 0058) |
| M70 | PDF417 and Aztec codes, WebP images, PDF/A-2, emoji in colour in form fields | 8.5, 8.9, ISO 19005-2, 12.7 | Done (ADR 0041, 0045, 0036, 0053) |
| M71 | Stamps on pages of existing files; the command `stamp` | 8.10, 14.8.2.2 | Done (ADR 0060) |
| M72 | Long-term signatures on the command line (PAdES B-LT, B-LTA) | 12.8.4 | Done (ADR 0061) |
| M73 | Micro QR, GS1 QR codes, GS1 Digital Link, GS1 DataBar | 8.5 | Done (ADR 0041), without the texts of the standards |
| M74 | Effects: text with outlines, gradients and pictures, text along paths, bevels, pictures in other colours, light and noise in SVG filters | 9.3.6, 8.7, 9.4.2 | Done (ADR 0059) |
