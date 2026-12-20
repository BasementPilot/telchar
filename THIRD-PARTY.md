# Third-party material

Telchar has no third-party dependencies and contains no third-party code. Some
files are generated from data that others publish. If you distribute Telchar,
also as part of a program, keep these notices.

## Unicode data

- `crates/telchar-fonts/src/joining.rs`, from the Unicode Character Database 18.0.0
- `crates/telchar-fonts/src/combining.rs`, from the Unicode Character Database 14.0.0
- `crates/telchar-fonts/src/syllabic.rs`, from the Unicode Character Database 15.0.0 and 14.0.0
- `crates/telchar-fonts/src/bidi_data.rs`, from the Unicode Character Database 15.0.0
- `crates/telchar-crypto/src/stringprep_tables.rs`, from data of Unicode 3.2 and
  the tables of RFC 3454

Copyright (c) 1991-2026 Unicode, Inc. Unicode License V3:
[LICENSE-DATA.md](crates/telchar-fonts/LICENSE-DATA.md) and
[LICENSE-UNICODE.txt](crates/telchar-crypto/LICENSE-UNICODE.txt)

## Adobe data

- `crates/telchar-document/src/cmaps.bin`, from the CMap resources and mapping
  resources of Adobe. BSD 3-Clause License:
  [LICENSE-DATA.md](crates/telchar-document/LICENSE-DATA.md)
- `crates/telchar-fonts/src/glyph_names.txt`, from the Adobe Glyph List and the
  Adobe Glyph List For New Fonts. BSD 3-Clause License, at the beginning of the file

## Dictionary of Brotli

- `crates/telchar-filters/src/brotli_dictionary.bin`, and the transformations in
  `crates/telchar-filters/src/brotli.rs`, from RFC 7932. BSD 3-Clause License:
  [LICENSE-DATA.md](crates/telchar-filters/LICENSE-DATA.md)

## Numbers of the WebP format

- `crates/telchar-images/src/webp/tables.rs`, from RFC 6386 (VP8, copyright Google
  Inc.) and RFC 9649 (copyright IETF Trust). BSD 3-Clause License:
  [LICENSE-DATA.md](crates/telchar-images/LICENSE-DATA.md)

## Facts from standards

Some tables contain values that standards define, for example the codes of fax
data (ITU-T T.6), the nesting rules of structure elements (ISO/TS 32005), and the
widths and encodings of the standard 14 fonts (ISO 32000-2), and the patterns
of PDF417 codes (ISO/IEC 15438). The programs that
made them are in `tools/`; the short tables of `telchar-barcodes` were written by
hand. The standards themselves are not part of the repository.

## Only for tests

- `tests/fixtures/fonts/Inter-Regular.ttf`: copyright The Inter Project Authors,
  SIL Open Font License 1.1, [Inter-OFL.txt](tests/fixtures/fonts/Inter-OFL.txt).
  The example files in `examples/output/` contain parts of it.
- Other test files were made for Telchar, some of them with other programs such
  as OpenSSL, MuPDF, pypdf, pyHanko and libtiff.

None of them is part of the packages.
