# Implementation plan

Current state: M1–M24 done (see CONFORMANCE.md), so every milestone of ROADMAP.md is. What follows are
follow-ups.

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
## Next: the gaps in PDF 2.0 itself come first, in this order:
1. Rich text (12.7.4.3), applying redactions (12.5.6.23).
2. Small gaps: `Interpolate`, alternate images, `Matte`, `ClassMap`, reference XObjects, metadata of other objects, page-piece dictionaries, halftones and transfer functions as data, hint tables for threads and thumbnails.

After that: PDF/A-4 and PDF/UA-2 identification schemas, checked with veraPDF; public-key security handlers (7.6.5), PKCS #12 keys.
