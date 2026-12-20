# ADR 0054: Web fonts

Date: 2026-12-20. Status: accepted.

Many fonts are only at hand as WOFF or WOFF2 files, made for web pages. Both contain a TrueType or OpenType font in
compressed form; PDF files cannot contain them (9.9).

**They are unpacked first.** `Font::parse` and `Font::from_collection` turn such a file into a usual font file, and
everything else works as before: measuring, shaping, subsets, embedding. No other function knows about web fonts, and
programs inside of PDF files are not unpacked, because they may not be web fonts. `Font::data` is the unpacked file. Web
fonts are read, not written.

**Brotli is implemented in `telchar-filters`** (`decode_brotli`, RFC 7932), so that `telchar-fonts` now uses this crate.
Its dictionary, 120 KB, is part of every program that reads fonts; without it, WOFF2 cannot be read. Brotli is not a filter of
PDF 2.0, and `decode_stream` does not know it.

**Outlines of WOFF2** are stored in another form, and are written anew. They are equal, but bytes of the table `glyf` can
differ, as the specification says. If the glyphs need more space than in the original font, `loca` gets long entries.
Values that a reader does not need, such as the size of the original file, may be wrong. What cannot be read for
certain is an error. Sums of tables in WOFF files are not compared, as for other fonts. Metadata and private data are not read.

**CVE-2026-111497** (a write beyond a buffer in versions 1.0.3 to 1.2.0 of Google's decoder) does not concern Telchar, which
has no code of that library. The fault was that a wrong change of blocks counted as missing input, so that a decoder for
data in parts kept filling a buffer of eight bytes. Here, all data are given at once, wrong data and missing data are both
errors, and code without `unsafe` cannot write beyond a buffer. The tools in `tools/` do use that library through Node.js:
use a version with the correction (22.23.4, 24.22.1, 26.12.1 or later).

**Limit:** an unpacked font has at most 256 MiB.

**Checked:** `tools/make_brotli_data.py --check` compares the decoder with the library of the authors of Brotli, as it is in
Node.js: all transformations of words of every length, all contexts of literals, all levels of compression, and 6000
damaged files, which have to be refused or decoded in the same way. `tools/verify_web_fonts.py` packs fonts with
fontTools and compares the tables with those of fontTools and of the original. 60 web fonts that other programs made
were compared, too. fontTools cannot read collections in WOFF2; the only one that was tried was made for the tests.
