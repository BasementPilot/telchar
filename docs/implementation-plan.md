# Implementation plan

Current state: M1–M7 done (see CONFORMANCE.md). Next, in order:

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
## Next: M8 metadata and text strings (7.9.2–7.9.4, 14.3), M9 navigation (outlines, links, name trees)
