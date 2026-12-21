# ADR 0043: Smaller files

Date: 2026-12-19. Status: accepted.

**Without a wish, nothing looks different.** `Document::optimize` writes the objects that are in use as a new file, so that
earlier revisions and forgotten objects are gone, with equal objects only once, and compresses again what was compressed
without loss. Only `OptimizeOptions::max_resolution` changes what can be seen. If nothing helps, the result is the old file.

**Only some objects can be merged.** Streams, fonts, their descriptors and encodings, graphics states and colour spaces are
what they say. Pages, annotations, fields, layers and structure elements are something of their own, even if two of them
are equal, and so is content to which the structure refers by number. Objects whose parts became equal are found in
the next round.

**Data without loss** are tried with Flate with the longest search, for images also with PNG predictors, and for those in
black and white with the codes of Group 4. The smallest wins. JPEG, JPEG 2000 and JBIG2 data stay, but lose filters around
them. Metadata stay readable for programs that know nothing about PDF (14.3.2). Damaged data stay as they are.

**An image is only reduced if its size is known wherever it is used.** The content of all pages and forms is followed with
its matrices, and the largest place counts. Patterns, glyphs, soft masks, appearances of annotations and content
that cannot be read are not followed: what they use stays, and `Optimized::not_reduced` counts it. So a large print of
a pattern never gets a coarse image. Images need 1.25 times the wished resolution, since each step costs quality.

**Each new sample is the average of those in its place,** in the colour space of the image. Indices, colour keys, and masks
in black and white have no useful average and stay. Colours that are mixed with a matte colour (11.6.5.2) are reduced
together with their mask, to the same size, because then the averages still belong together.

**Photos need a JPEG encoder,** which Telchar did not have: `encode_jpeg` in `telchar-filters`, baseline, with Huffman
tables made for the image. Only reduced photos are encoded again, with quality 85 unless told otherwise. What was stored
without loss stays without loss.

**Signatures and encryption** are treated as for redactions (ADR 0020): losing them needs permission. Removing signatures now
also removes the legal attestation (12.8.7), which counts what was there when the document was certified.

**Checked** with `tools/verify_optimize.py`: in MuPDF, all pixels of the examples, their text and links are the same as before,
and files for PDF/A, PDF/X and PDF/UA still keep their rules. With `--max-dpi`, also documents of other programs.
Pillow (libjpeg) reads the photos.

**Fonts** lose glyphs that are not in use since ADR 0050.

**All processors** (December 2026): the streams are decoded one after another, because the file is read through caches
that only one thread may use, and then compressed by all processors together, up to 256 MiB of decoded data at a time.
The file is the same byte for byte. Flate compression compares eight bytes at a time and no longer searches twice for the
same match; the codes come out the same.

**Not done:** reducing JPEG 2000 and JBIG2 images, encoding JBIG2, and linearizing the result.
