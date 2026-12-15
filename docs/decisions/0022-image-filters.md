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

**JPEG 2000 files are read, not decoded, when they are embedded.** Decoding takes seconds for large photographs. The headers
and the lengths of the tile-parts are checked instead. A codestream alone becomes a file, as 7.4.9 asks for a file.

**The colour space stays in the file.** `ColorSpace` is only written if the caller states one or calls
`without_icc_profile`, and then the one in the file has no effect. A file with a colour space that is neither sRGB, gray, sYCC, CMYK nor a
profile that PDF permits is an error until the caller states one. One opacity channel for all colours becomes `SMaskInData`; other
opacity is an error, because it would be lost.

**The filter returns only the colours.** What `JPXDecode` delivers is not defined by PDF beyond that. Telchar gives packed
samples of 1, 2, 4, 8 or 16 bits, scaled to their whole range, with sYCC converted to sRGB. `JpxImage` gives everything else: unscaled samples, the opacity, the
indices of a palette. Redaction uses that to make an equivalent image with plain samples, a soft mask and `Matte`.

**JPEG 2000 is tested with our own encoder as well.** `tools/make_jpx_fixtures.py` covers what OpenJPEG does not write: all styles of code-blocks,
regions of interest, changes of the progression order, packed packet headers, tile-parts in any order, different components,
palettes. OpenJPEG decodes these files to the same samples, with two exceptions that the tool explains. Files of one pixel that OpenJPEG writes with more coding passes than
the standard permits are rejected; OpenJPEG reads other values from them than it was given.

**Readers differ.** PDFium and the engine of Windows ignore premultiplied opacity in the file, and MuPDF multiplies it
twice; PDFium does that with other opacity, which Windows ignores. PDFium stops with an error at stencil masks with JPEG 2000 data. Where this matters, a soft mask (`ImageOptions::soft_mask`) and another
filter are safer. PDFium needs `BitsPerComponent` for Indexed spaces, so it is written although it has no effect.

**JPEG: what PDF permits, and the extended process with 8 bits.** That one only allows more tables, and other readers decode it
as well. Embedding still refuses it, as 7.4.8 asks for baseline or progressive images. Scans that improve a progressive image can be
absent if the image ends properly; data that are cut off are an error, not half an image.

**Chrominance is interpolated.** T.81 does not say how components with fewer samples are enlarged. Telchar takes their samples to be in
the middle of the pixels they stand for, and mixes neighbours linearly. For the usual factor 2 that is what libjpeg does, with differences of at
most 4; for images of up to 4 pixels in width and for other factors libjpeg repeats samples, or does not decode the image at all.

**Redacted JPEG images become lossless.** Coding them again would change the rest of the image. Damaged images are treated like
those with unsupported features: redaction is an error unless the caller permits to remove them as a whole.
