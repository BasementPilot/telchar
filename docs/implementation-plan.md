# Implementation plan

Current state: M1–M13 done (see CONFORMANCE.md). Next, in order:

## (done) M4 Filters (7.4) — crate `telchar-filters`
- ASCIIHexDecode, ASCII85Decode (encode + decode), RunLengthDecode, LZWDecode
  (EarlyChange), FlateDecode (RFC 1950/1951 inflate; deflate with fixed and
  dynamic Huffman + LZ77), PNG and TIFF predictors (7.4.4.4).
- Filter chains with DecodeParms arrays; DCT/JPX/JBIG2/CCITT pass-through
  only (raise Unsupported when decoding is required).
- Writer: Flate-compress content streams by default.

## (done) M5 Object and cross-reference streams (7.5.7, 7.5.8)
## (done) M6 Fonts and text (`telchar-fonts`, ADR 0001)
## (done) M6b OpenType/CFF fonts embedded whole (FontFile3 /OpenType, CIDFontType0). Follow-ups: CFF subsetting, CID-keyed CFF (charset CID mapping), vertical writing
## (done) M7 Images
## (done) M8 metadata and text strings
## (done) M9 navigation
## (done) M10 ExtGState, functions, shadings, patterns, form XObjects
## (done) M11 tagged PDF (ADR 0004). Follow-ups: PDF/UA-2 identification schema, content items inside form XObjects, ClassMap, remaining Layout attributes
## (done) M10b colour spaces, tiling patterns, all shadings, functions, groups, soft masks, output intents (ADR 0005). Follow-ups: PDF/A identification schema, stencil and explicit masks (8.9.6.2, 8.9.6.3), ICC profiles from PNG `iCCP` and JPEG APP2
## (done) M12 encryption with passwords (ADR 0006). Follow-ups: public-key security handlers (7.6.5), encrypting only embedded files (with M14)
## (done) M13 signatures and integrity (ADR 0007). Follow-ups: PKCS #12 keys, legal attestations (12.8.7), seed values, signature fields in tagged documents, creating other form fields (12.7)
## Next, in order:
1. M14 linearization, associated/embedded files, optional content.
