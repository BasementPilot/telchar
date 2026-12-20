# ADR 0045: GIF, BMP and TIFF files

Date: 2026-12-19. Status: accepted.

**They become samples, like PNG files.** PDF has no filter for these files as a whole. `telchar-images` decodes them to an
`Image`, and `ImageSource::from_bytes` recognizes them. Colour tables stay colour tables, gray stays gray, CMYK stays CMYK.

**Two kinds of TIFF data stay as they are or become smaller.** A page that is one JPEG image is embedded without decoding,
because storing a photo again without loss would make it much larger, and with loss worse. Facsimiles become Group 4 data,
the best of their family, also if the file has many strips. A photo in several JPEG strips is stored without loss.

**TIFF files are opened as a whole,** with `TiffFile`, since scans have many pages. Each page states its resolution, which
a program needs for pages of the right size. Small previews and masks are not pages. The image is turned upright, as
the file says, because nothing in a PDF image could say it.

**What is not known is an error, not a guess:** samples with a sign or a fraction, 12 or 32 bits, L*a*b*, inks other than CMYK,
old JPEG data (compression 6), JPEG 2000, JBIG2, LZMA, Zstandard and WebP in TIFF files, JPEG and PNG in BMP files.

**Habits of programs are respected where they are common:** LZW codes that begin with the lowest bit (TIFF before version
6), colour tables with 8 instead of 16 bits, an opacity in BMP files that is 0 everywhere and means nothing, GIF
pictures that are larger than their area, and GIF files that are cut off behind the last pixel. A picture with missing
pixels is an error.

**Colours mixed with their opacity are separated.** TIFF permits samples that are already multiplied with the opacity. PDF could
take them with a matte colour (11.6.5.2), but then all users of `Image` would have to know about it. The calculation
loses at most half a step of what can be seen.

**Only the first picture of a GIF file counts.** Its animation has no meaning on a page.

**WebP files** came later: lossless (RFC 9649), lossy (RFC 6386) and with opacity. They become samples as well, since PDF has
no filter for them; a photo is therefore larger in the PDF file than as WebP. Of an animation, the first picture is read. Colour profiles of the file are kept. The
pictures have the same pixels as those of libwebp.
