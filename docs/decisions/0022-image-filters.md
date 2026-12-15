# ADR 0022: Image filters

Date: 2026-12-15. Status: accepted.

**The decoders are in `telchar-filters`,** so that they work wherever a filter chain is decoded: for samples, for
redaction, for checks. Limits apply to the decoded size; JBIG2 also needs memory for symbols and regions, which
together may take eight times the limit of the packed image.

**Global segments are data, not a reference.** `JBIG2Globals` refers to another object, which the filter crate does not
know. `FilterSpec::globals` takes the decoded stream. `Document::stream_data` finds it; without it, decoding is an
error instead of an image without its symbols.

**Data are embedded as they are, but decoded once.** An image that no reader can show should fail when it is written.
Decoding also gives the height of facsimile data. Of JBIG2 files, only the segments of one page are used, with page number 1,
and those for the ends of pages and files are left out (7.4.7). Pages of a file share one stream with global segments.

**Black is black.** `ImageSource::Fax` ignores `BlackIs1`, as it only changes the values that the filter returns, and the
colour space expects 0 for black. Other colours are a matter of the colour space or of a stencil mask.

**JBIG2 is tested with our own encoder.** `tools/make_jbig2_fixtures.py` codes known pixels with all templates, typical
prediction, refinement, stripes, own Huffman tables, aggregated symbols and turned halftones. PDFium and MuPDF
decode these files, each except for some features. The example in T.88, H.1 is decoded exactly. The conformance data
that come with T.88 (08/2018) are only usable in part: in `codeStreamTest1_TT1.jb2`, two bytes differ from the same data in H.1 and
contradict their explanation there; in six others, text regions do not refer to any symbols, and only the
generic regions can be compared. PDFium and MuPDF refuse these files as well. One file has colours, which PDF does not permit. The licence of these data does not
fit this repository, so that the test is ignored unless they are in `spec/`.

**Uncompressed mode of facsimile coding** is an extension of T.4 and T.6 that hardly any program writes. It raises
`Unsupported`.
