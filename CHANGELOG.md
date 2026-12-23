# Changelog

What users of Telchar notice. The format is that of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/): before 1.0, a new minor version
(0.2.0) can change the API.

## [Unreleased]

## [0.6.0] - 2026-12-23

### Added

- `Document::for_thread` gives a copy of an opened document that other threads
  can use, also of encrypted documents, without the password or the file again.
- `RenderOptions::rounding`: with `Rounding::Nearest`, the size of a picture is
  rounded to the nearest pixel instead of up, with the same scale.
- `ShapedRun::left_to_right` gives the glyphs of a run in the order in which they
  are shown, with their places and the bytes of the text that they belong to; see
  `docs/glyph-map.md` and the example `glyph_map`.

### Changed

- `optimize` and `compare` use all processors, with the same results. On 8
  cores, comparing long documents takes a quarter to a fifth of the time, and
  `optimize` up to a seventh for files with many images; files with few
  streams gain less.
- Flate compression is faster with the same bytes, and `optimize` no longer
  unpacks some fonts once for every other font.
- The command line program rejects unknown, repeated and surplus options, and
  settings of `stamp` after the last `--text` or `--picture`, which it ignored
  until now. No command overwrites its input.
- `ContentBuilder` reports operators that are used in the wrong place, such as
  path operators within a text object, and `q` and `Q` that cross its limits;
  `check` reports the latter, too.
- Errors when writing: copies of a page with annotations, pages with annotations
  that were never added, and outlines with more than 256 levels.
- `PdfFile::get` puts names, numbers and other small values that are objects of
  their own in place of the references to them, and leaves out entries that are
  null. `PdfFile::get_stored` returns the object as it is in the file.
- `Function::eval_near` and `ColorFunction::eval_near` give values where a
  Type 4 function is undefined, and shadings with such functions are drawn.
- More limits against files that are made to need much time or memory; see
  `docs/security.md`.

### Fixed

A search for errors in all parts of Telchar found about 250. The most
important ones:

- Signatures: several changes after signing were not noticed, such as pages or
  annotations that lead to objects with another generation number, and
  structure elements. Name constraints of certificates could be avoided with
  a period at the end of a host name or a name that cannot be read.
- Redaction: text, pictures and paths could stay in the file if they were in
  patterns, soft masks, Type 3 glyphs, wide outlines, tables or values of fields
  on other pages. Less of what is visible outside of the marks is lost.
- Files with references to objects that do not exist, with numbers and names as
  objects of their own, or with a few damaged fields, fonts or glyphs can be read,
  filled in and signed. Text and pictures of damaged pages are shown as far as
  possible.
- Putting files together keeps identifiers, roles, articles and the
  resources of forms apart, and form data as FDF and XFDF can always be read again.
- SVG images: places of text with `dx`, anchors, `textPath` and from right to left,
  kerning, `font`, wrong declarations in style sheets, percentages, repeated
  gradients, markers, dashes, very small view boxes, filters, and clipping
  paths and masks of `use`.
- Writing: links to named destinations with letters beyond ASCII work, later
  metadata replace the earlier ones completely, and a document can still be finished
  after an error that the application has handled.
- Keys and recipients: PKCS #12 files with SHA-3, RSA-OAEP with an empty label, and
  PEM files that begin with a byte order mark.
- Fonts: kerning classes, glyph 0 of composite fonts, CFF fonts with several
  matrices, and fonts with old or short tables.
- PDF/A: metadata in several languages, inline images, extensions of PDF 2.0
  in files of PDF 1.7, and false alarms about long documents.
- Many panics, endless loops and very long times with damaged or hostile files.

## [0.5.0] - 2026-12-20

### Added

- The command `stamp` adds page numbers, headers, footers, watermarks, Bates numbers
  and pictures to the pages of a file; `DocumentEditor::stamp_page` does it in the
  library. Rotated pages and crop boxes are taken into account.
- `telchar sign --long-term` stores the answers of the authorities about the
  certificates in the file (PAdES B-LT), and `--archive` protects them with a
  document time-stamp (PAdES B-LTA). `--trust` gives the root certificate.
- Micro QR codes, GS1 QR codes, addresses of GS1 Digital Link
  (`gs1_digital_link`), GS1 DataBar and GS1 DataBar Expanded.
- Text with outlines, filled with a gradient or a picture, or invisible:
  `TextLook` with `draw_text_with_look`, and `add_picture_pattern`.
- `draw_text_on_path` writes text along a curve.
- Bevels for shapes, text and pictures: `Bevel` and `add_bevel`.
- `ImageSource::grayscale`, `duotone` and `adjusted` (brightness, contrast,
  saturation).
- SVG images: the filters for light (`feDiffuseLighting`, `feSpecularLighting`),
  noise (`feTurbulence`) and `feDisplacementMap`.

### Fixed

- Some Data Matrix codes with bytes beyond ASCII lost a byte and could not be
  read.

## [0.4.0] - 2026-12-20

### Added

- SVG images: `SvgImage` and `DocumentBuilder::add_svg` draw them as paths,
  gradients and text, sharp at every size. Filters such as blurs and shadows work,
  too. What is not supported, such as animations, is an error.
- Soft shadows, inner shadows and glows for text, shapes and pictures:
  `Silhouette`, `Shadow`, `add_shadow` and `add_inner_shadow`. What throws the shadow stays
  text or a path. `ImageSource::with_soft_edges` and `blurred` are for pictures.
- The command `sign` signs a file with a key from a PKCS #12 or PEM file, also
  visibly, as a certification, and with a time-stamp.
- `CreditTransfer` makes QR codes for SEPA transfers (GiroCode), and `SwissPayment`
  those of Swiss QR-bills. `PageBuilder::draw_swiss_payment` draws the whole payment
  part. Account numbers, references and amounts are checked.
- PDF417 and Aztec codes, as on tickets and boarding passes.
- `ImageSource::from_bytes` also reads WebP files.
- PDF/A-2 (levels 2b and 2u): writing, checking and converting.
- Emoji in fonts that have them as SVG images are shown in colour.
- Form fields show emoji in colour, also when Telchar fills them in later. The
  characters have to be given to `add_field_font_with`.

### Changed

- Form fields with emoji in a font that has colours show them in colour.
  Until now, they had the colour of the text.
- `pdfa --level` on the command line also takes `2b` and `2u`.

## [0.3.0] - 2026-12-20

### Added

- `Document::optimize` and the command `optimize` make files smaller: equal fonts
  and images are merged, data are compressed better, and what is not in use is
  left out. Embedded fonts only keep the glyphs that the document shows, and
  subsets of the same font become one. Everything looks as before. With
  `--max-dpi`, images with more pixels than needed are reduced. `--keep-fonts` is
  for files whose text is still to be edited.
- `encode_jpeg` in `telchar-filters`.
- `compare_documents` and the command `compare` find what is different between two
  files: changed words, places that look different, and pages that were added or
  removed. `draw_comparison` shows both versions side by side.
- `ImageSource::from_bytes` also reads GIF, BMP and TIFF files. `TiffFile` and
  `ImageSource::tiff_page` are for files with several pages, such as scans, and
  tell their resolution.
- PDF/UA-1, the standard for accessible files that most laws and checking programs
  still name: `DocumentBuilder::pdf_ua1` and `follow_pdf_ua1`, also together with
  PDF/A-3, `Document::check_pdfua1`, and `pdfua --part 1` on the command line.
- Tagged files can be written for PDF 1.4 to 1.7, not only for PDF 2.0.
- `Document::convert_to_pdfa` and the command `to-pdfa` convert existing files to
  PDF/A-3 or PDF/A-4. They say what was changed and what was lost. If something is
  in the way, such as fonts that are not embedded, they say so and write no file.
- Fonts that are not embedded can be given as files: `PdfaOptions::font` and
  `font_for`, or `to-pdfa --font Helvetica=LiberationSans-Regular.ttf`.
- `shape_with` also shapes scripts in which letters are joined and change places:
  those of India, Sinhala, Tibetan, Khmer, Myanmar, Javanese, Balinese and others.
  Until now, they were an error.
- Emoji and other glyphs with colours are shown in colour, also in vertical text
  and in files for archives. `DocumentBuilder::set_color_glyphs` turns this off.
  `Font::color_glyph` in `telchar-fonts` tells how such a glyph is painted. Form
  fields show emoji in one colour.
- Web fonts (WOFF and WOFF2) can be used like other font files, everywhere where a
  font is given, also on the command line. `Font::is_collection` tells whether a
  file has several fonts.
- `decode_brotli` in `telchar-filters`.
- Variation selectors choose the form of a character, such as emoji or text, and
  old forms of Chinese characters.
- Syriac, Korean written as single letters, Mongolian, N'Ko, Adlam and many rare
  scripts are shaped. Until now, they were an error.
- Accents and other marks are also placed in vertical text.
- Form fields, text boxes and rich text show Arabic, Hebrew, Hindi, Khmer and
  other scripts correctly, also mixed with Latin text, and also when a field is
  filled in later.
- `telchar_fonts::bidi` tells the order of text that has letters of both
  directions, and `Shaping::right_to_left` the direction of a run without letters.
- `subset_embedded`, `subset_with_layout` and `Font::reachable_glyphs` in
  `telchar-fonts`.

### Changed

- `draw_text`, `shape` and `measure` refuse text of both directions, which they
  showed in the wrong order, and letters that have to be joined if the font has no
  rules for it. `telchar_fonts::bidi` divides such text into runs.
- `Document::check_pdfua` follows the part of PDF/UA that the file claims, or its
  version. `check_pdfua2` always checks part 2.
- The checks for PDF/A list up to 1000 messages about each subject, not about the
  whole file, so that no subject is hidden by another.

### Fixed

- `draw_text` and `shape` no longer show Arabic, Hindi and similar scripts letter by
  letter.
- Redacting and merging without signatures also removes the legal attestation,
  which would count wrongly.
- The check for PDF/A finds JPEG 2000 images that are in CMYK without a profile.
- `Document::page_text` no longer finds a space after several glyphs of which the
  first one has the whole text.

## [0.2.0] - 2026-12-19

### Added

- `shape_with` places accents, vowel signs and other marks by the rules of the
  font (OpenType GPOS): on letters, on ligatures and on other marks, for example
  in Arabic, Hebrew, Thai and Vietnamese. Cursive letters meet each other, and
  kerning goes across marks. `ShapedText::offsets` has the places, and
  `Cluster::placements` of `telchar-fonts`.
- A character that a font does not have is made from a letter and marks, if the
  font has those.
- `is_combining_mark` in `telchar-fonts`.
- Barcodes (new crate `telchar-barcodes`, `telchar::barcodes`): QR Code, Data
  Matrix, GS1 DataMatrix, Code 128, GS1-128, EAN-13, EAN-8, UPC-A, Code 39,
  Interleaved 2 of 5 and ITF-14. `ContentBuilder::draw_barcode` draws them as
  areas, in any colour or pattern.
- QR codes with room for a logo (`QrOptions::logo_percent`), which stay
  readable, and with corners in another colour (`Barcode::split_finders`).
- XFDF, the XML form of form data: `Fdf::parse_xfdf` and `Fdf::write_xfdf` for
  fields and annotations. The commands `export` and `import` use it too, for
  files with the extension `.xfdf` and by the content.
- `Annotator::set_text_font`: the font for imported text boxes and stamps that
  have no appearance, and `ImportedAnnotations::undrawn`: what was not drawn.
- `Document::drawn_font` reads a font for drawing and keeps it for other pages.
  `EmbeddedProgram::outlines` and `EmbeddedOutlines::size` in `telchar-fonts`.

### Changed

- `ShapedText` has the new field `offsets`, and `Cluster` has `placements` and
  `characters`. Programs that build these types themselves need to set them.
- `Annotator::import` draws annotations that have no appearance in the form data.
- A check box or radio button in form data can also have the text that a state
  stands for.
- Text with marks cannot be shown with character spacing, or before a font is
  chosen; both are errors.
- Drawing pages with `render_page` is faster, by up to a quarter for pages
  of text: fonts are read once for a document, and in about two thirds of the
  time.

### Fixed

- Text of pages: a mark above or below a letter no longer ends a word or a line.
- Kerning that a font has only for other scripts is not applied by `shape_with`.

## [0.1.1] - 2026-12-18

### Changed

- The descriptions of the crates on crates.io and docs.rs say what they can do.
  The code is the same as in 0.1.0.

## [0.1.0] - 2026-12-18

The first release: a PDF 2.0 engine without dependencies and without `unsafe`
code. It needs Rust 1.88 and also compiles to WebAssembly.

- **Writing**: text in TrueType, OpenType, Type 1 and variable fonts as subsets,
  vector graphics, images, colour management, transparency, links, outlines,
  forms, annotations, layers, attached files, multimedia and 3D.
- **Accessibility**: tagged PDF, with PDF/UA-2 and checks for Well-Tagged PDF.
- **Archiving, invoices and print**: PDF/A-3 and PDF/A-4, ZUGFeRD and Factur-X,
  and PDF/X-4, both writing and checking.
- **Reading**: text with positions, structure, metadata, forms, annotations and
  images, also from files with damaged cross-reference information.
- **Changing**: merging and splitting, filling in forms, annotating, and
  redacting, which removes the content below the marks.
- **Security**: encryption with AES-256 for passwords and certificates,
  signatures with time-stamps and long-term validation, and their verification.
- **Drawing**: pages as pictures, with colour profiles, proofs and plates.
- The program `telchar` for the command line.

Good to know:

- Telchar is new. Nobody outside of the project has tested it widely, and its
  cryptography has not been audited.
- It does not claim conformance with ISO 32000-2. [CONFORMANCE.md](https://github.com/BasementPilot/telchar/blob/main/CONFORMANCE.md)
  lists clause by clause what is done and what is missing.
- The rules for PDF/X-4, PDF/A and PDF/UA-2 come from public sources and other
  validators, as the texts of these standards were not available.
- Breaking lines and pages is left to the application.

How Telchar got here is in the [development log](https://github.com/BasementPilot/telchar/blob/main/docs/development-log.md).

[Unreleased]: https://github.com/BasementPilot/telchar/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/BasementPilot/telchar/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/BasementPilot/telchar/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/BasementPilot/telchar/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/BasementPilot/telchar/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/BasementPilot/telchar/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/BasementPilot/telchar/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/BasementPilot/telchar/releases/tag/v0.1.0
