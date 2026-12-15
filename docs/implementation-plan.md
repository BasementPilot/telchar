# Implementation plan

Current state: M1–M14 done (see CONFORMANCE.md), so every milestone of ROADMAP.md is. What follows are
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
## (done) M6b OpenType/CFF fonts embedded whole (FontFile3 /OpenType, CIDFontType0). Follow-ups: CFF subsetting, CID-keyed CFF (charset CID mapping), vertical writing
## (done) M7 Images
## (done) M8 metadata and text strings
## (done) M9 navigation
## (done) M10 ExtGState, functions, shadings, patterns, form XObjects
## (done) M11 tagged PDF (ADR 0004). Follow-ups: PDF/UA-2 identification schema, content items inside form XObjects, ClassMap, remaining Layout attributes
## (done) M10b colour spaces, tiling patterns, all shadings, functions, groups, soft masks, output intents (ADR 0005). Follow-ups: PDF/A identification schema, stencil and explicit masks (8.9.6.2, 8.9.6.3), ICC profiles from PNG `iCCP` and JPEG APP2
## (done) M12 encryption with passwords (ADR 0006). Follow-ups: public-key security handlers (7.6.5), unencrypted wrapper documents (7.6.7)
## (done) M13 signatures and integrity (ADR 0007). Follow-ups: PKCS #12 keys, legal attestations (12.8.7), seed values, signature fields in tagged documents, creating other form fields (12.7)
## (done) M14 linearization, attached files, layers (ADR 0008). Follow-ups: portable collections (7.11.6), related files, hint tables for threads, thumbnails and renditions
## Next, in order:
1. Interactive forms other than signature fields (12.7) and the remaining annotation types (12.5.6).
2. Image gaps: stencil and explicit masks (8.9.6.2, 8.9.6.3), progressive JPEG pass-through, embedded ICC profiles.
3. Font gaps: CFF subsetting, CID-keyed CFF, vertical writing.
4. PDF/A-4 and PDF/UA-2 identification schemas, checked with veraPDF.
5. Public-key security handlers (7.6.5), PKCS #12 keys.
