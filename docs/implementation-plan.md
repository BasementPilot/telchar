# Implementation plan

Current state: M1–M10 done (see CONFORMANCE.md). Next, in order:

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
## Next, in order:
1. M11 Tagged PDF: structure tree (14.7), marked content (14.6), role maps, ParentTree number tree (reuses M9 trees), alt text, WTPDF 1.0 checks.
2. M10b ICCBased colour with an embedded sRGB profile and OutputIntents (14.11.5), needed for PDF/A-style output.
3. M12 AES-256 encryption (7.6.4, 7.6.5): SHA-256/384/512 and AES in pure Rust.
4. M13 signatures (12.8, ISO/TS 32001/32002).
5. M14 linearization, associated/embedded files, optional content.
