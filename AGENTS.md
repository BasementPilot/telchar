# Instructions for development sessions (humans and coding agents)

Read this file first. It lets a new session continue without the original
conversation. Keep it accurate.

## Name (permanent decision)

The project is called **Telchar**; its crates are `telchar` and `telchar-*`,
its program is `telchar`. Motto: *Born in Franconia. Forged in Rust.* Technical
names describe what things do: no fictional
terms in the API.

## Mission

Build Telchar: a zero-dependency PDF processing engine written in pure Rust,
targeting ISO 32000-2 (PDF 2.0, with errata), production-grade and
standards-driven. Telchar alone must be able to
produce complete PDFs with text, images and vector graphics.

## Independence (permanent decision, ADR 0001)

```
Application or layout library ──► Telchar ──► PDF 2.0
Telchar = native font engine + graphics engine + image engine + PDF writer
```

- Telchar is an open source project of its own. It never depends on another
  project, never waits for one, and contains no placeholder code for one.
  Public texts (README, guide, documentation of the API) present it as such
  and do not name projects that may use it.
- Telchar implements fonts and text itself (crate `telchar-fonts`):
  TrueType/OpenType parsing, metrics, cmap, advance widths, subsetting,
  embedding, font descriptors, CIDFontType2, Type 0 fonts, ToUnicode CMaps,
  text measurement and positioning, text operators.
- Paragraph layout, line breaking, pagination, tables, XSL-FO, and XML
  processing such as XSLT are the work of software on top of Telchar's public
  API. Keep the API low-level, explicit and stable enough for that.

## Non-negotiable rules

1. **Zero third-party dependencies.** Only `std`/`core`/`alloc` and internal
   workspace crates. No dev-, build- or proc-macro dependencies, no FFI, no
   vendored code, no network access during build or `cargo test`. Verify with
   `cargo tree --workspace` and `grep '^name = ' Cargo.lock`.
   Font files and other test fixtures are input data, not dependencies; they
   must be appropriately licensed and their licence kept next to them.
2. Stable Rust, Edition 2024, `#![forbid(unsafe_code)]` in every crate.
3. No `unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` in production code
   (Clippy denies them; test code is exempt).
4. Follow ISO 32000-2 and its errata; never invent behaviour the standard
   defines. Read the clause before implementing (see "Specifications").
   Unimplemented features raise `ErrorKind::Unsupported(clause)` — never a
   silently wrong result.
5. Never present incomplete features as complete; keep CONFORMANCE.md honest.
   Nothing is "Done" until it is tested and, for output features, verified
   with an independent reader (`tools/verify_pdf.py`).
6. Do not publish crates, push, or create releases without explicit authorization.
7. Commits are authored solely by the configured git user (BasementPilot);
   never add AI co-author trailers.
8. The licensed specifications live in `spec/` (gitignored, copyrighted).
   Never commit them or text extracted from them beyond short clause references.

## Specifications (local, `spec/`)

- `ISO_32000-2_sponsored_EC3.pdf` — PDF 2.0 with Errata Collection 3 (June 2026).
  Text extract for searching: `spec/text/ISO_32000-2_sponsored_EC3.txt`
  (regenerate with `pdftotext -layout`). Errata pages are at the end; clauses
  with errata are marked "Goto errata". EBNF grammars from the errata are
  embedded attachments (extract with PyMuPDF to `spec/attachments/`).
- `spec/itu/`: ITU-T T.4, T.6 (facsimile), T.88 (JBIG2, 08/2018, with conformance data in `t88soft/data`), T.800 (JPEG 2000, 06/2019).
  `t81/`: T.81 (JPEG, 09/1992), the copy on the W3C website.
- `spec/models/` (U3D and PRC models), `spec/print/` (ICC profiles, Ghent and Altona test suites for PDF/X-4): for local tests only.
- ISO/TS 32001 (hash algorithms), 32002 (digital signatures), 32003 (AES-GCM),
  32004 (integrity protection), 32005 (structure namespace), PDF Association
  application notes AN001–AN003, Well-Tagged PDF 1.0.

## Architecture in one paragraph

`telchar-syntax` (objects, lexer, parser, serializer; no deps) <-
`telchar-file` (header, xref, trailer, reader, writer, incremental updates,
encryption, byte ranges and MACs; uses `telchar-crypto` and `telchar-pki`) <- `telchar-document` (catalog, page tree, content streams, graphics
operators, resources, text; uses `telchar-filters` (7.4) and `telchar-fonts`
(clause 9, uses `telchar-filters` for web fonts) `telchar-images` (8.9) and `telchar-barcodes`) <- `telchar-render` (pictures of pages) <- `telchar` (facade) <- `telchar-cli`. Parsers are
iterative with explicit depth limits. Details: docs/architecture.md;
decisions: docs/decisions/.

## Workflow

After each meaningful increment:

1. `cargo fmt --all`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (includes doctests)
4. `cargo doc --workspace --no-deps`
5. Dependency check (rule 1), and that everything compiles for browsers:
   `CARGO_TARGET_DIR=target/wasm cargo build -p telchar --target wasm32-unknown-unknown`
6. Regenerate examples: `cargo run -p telchar --example <name>` and verify:
   `python -I tools/verify_pdf.py <png-dir> examples/output/*.pdf`
   (development only; MuPDF and pypdf act as independent readers)
7. Update CONFORMANCE.md, ROADMAP.md, docs/implementation-plan.md, CHANGELOG.md (short, for users;
   `docs/development-log.md` has the steps until 0.1.0)

Every feature needs positive, negative, edge-case and error tests, using the
specification's own examples where it has them. Put clause references in
comments where behaviour is subtle. Scripted edits on Windows must write
UTF-8 with `\n` line endings.

## Where things are

- Errors (`ErrorKind::clause()`): `crates/telchar-syntax/src/error.rs`
- Objects / lexer / parser / serializer: `crates/telchar-syntax/src/`
- Xref, trailer, reader, writer, update, checks: `crates/telchar-file/src/`; files with damaged
  cross-reference information: `repair.rs` (ADR 0002), `python -I tools/verify_repair.py`
- Encryption: primitives in `crates/telchar-crypto/src/`, security handler in
  `crates/telchar-file/src/security.rs` (ADR 0006); check with
  `python -I tools/verify_encryption.py`; fixtures of other writers from
  `tools/make_encryption_fixtures.py`, tables from `tools/make_crypto_tables.py`
- Signatures: hash functions, RSA and curves in `crates/telchar-crypto/src/`; X.509, CMS,
  time-stamps, MAC tokens in `crates/telchar-pki/src/` (no PDF knowledge, no network);
  `crates/telchar-file/src/integrity.rs` (byte ranges, MAC);
  `crates/telchar-document/src/`: `signature` (signing, DSS), `verify`, `modification`
  (changes after signing: forbidden unless a rule permits them), `fields` (ADR 0007).
  Check with `python -I tools/verify_signatures.py` (OpenSSL, `cryptography`). Fixtures from
  `tools/make_pki_fixtures.py` (test keys), `tools/make_signed_fixtures.py` (files signed by
  OpenSSL), `tools/make_signature_vectors.py`
- Encryption for recipients: `crates/telchar-file/src/public_key.rs`; `crates/telchar-pki/src/`: `envelope`, `pkcs12`, `password`; fixtures from `tools/make_recipient_fixtures.py` (pyHanko),
  `tools/make_security_fixtures.py` (OpenSSL: keys, lists, constraints), `tools/make_security_vectors.py`. Chains: `chain`, `names`, `policy`, `revocation` (ADR 0029)
- Seed values, legal attestations, `crates/telchar-document/src/`: `seed_value`, `attestation` (ADR 0029); `cargo build -p telchar-cli`, then `python -I tools/verify_signing_rules.py`
- Linearization: `crates/telchar-file/src/` `linearize` (which object goes where), `hints` (hint
  tables), `linearized` (assembly, reading, checks) (ADR 0008, 0030); `python -I tools/verify_linearization.py`; hybrid-reference files: `hybrid`, `python -I tools/verify_hybrid.py`
- Changing existing files (ADR 0030), `crates/telchar-document/src/`: `template` (form fields on templates, pages from templates), `editor` (`DocumentEditor`: attached files, collections,
  viewports, parts, requirements); `python -I tools/verify_templates.py`, `tools/verify_edited.py`
- Attached files and layers: `crates/telchar-document/src/` `attachment`, `optional`; check with
  `python -I tools/verify_attachments.py` and `tools/verify_layers.py`
- Forms, `crates/telchar-document/src/`: `form` (types), `form_writer`, `form_reader` (reading, filling in), `form_check`,
  `appearance`, `field_font`, `button` (icons, other looks) (ADR 0009, 0028); `standard_fonts.rs` is generated by `tools/make_font_tables.py`;
  `cargo build -p telchar-cli`, then `python -I tools/verify_forms.py` and `tools/verify_buttons.py [<page rendered by another engine>]`
- Rich text, `crates/telchar-document/src/`: `rich_text` (types, reading, writing), `rich_layout` (appearances) (ADR 0019, 0028); `cargo build -p telchar-cli`, then `python -I tools/verify_rich_text.py`
- Form data (FDF): objects in `crates/telchar-file/src/fdf.rs`; `crates/telchar-document/src/`: `fdf` (types, reading, writing), `fdf_exchange` (export, import), `east_asian` (encodings; `east_asian.bin` is generated by `tools/make_east_asian_tables.py`) (ADR 0018, 0028); `cargo build -p telchar-cli`, then `python -I tools/verify_fdf.py`
- Form data as XML (XFDF, ADR 0042), `crates/telchar-document/src/`: `xfdf` (file, fields), `xfdf_annotation`, `xfdf_object` (appearances of stamps), `annotation_redraw` (appearances for imported annotations without one); `cargo build -p telchar-cli`, then `python -I tools/verify_xfdf.py [<file.xfdf>...]` (PDFBox in `target/mustang/`)
- Actions, presentations, articles, viewer preferences, `crates/telchar-document/src/`: `action`, `action_reader` (listing, checks),
  `presentation`, `presentation_check` (ADR 0013); `python -I tools/verify_presentation.py`
- Collections and wrapper documents, `crates/telchar-document/src/`: `collection` (types, writing), `collection_reader` (ADR 0016); `python -I tools/verify_collections.py`
- Measures and maps, `crates/telchar-document/src/`: `measure` (types, measuring, writing), `geospatial`, `measure_reader` (ADR 0017); `python -I tools/verify_measure.py`
- Multimedia, `crates/telchar-document/src/`: `media` (renditions, screen annotations), `view3d` (views, cameras), `artwork` (3D streams and annotations, measurements), `rich_media`, `multimedia` (reading), `multimedia_check` (tables of entries, rules) (ADR 0032); `python -I tools/verify_multimedia.py`
- Document parts and requirements, `crates/telchar-document/src/`: `part`, `requirement` (ADR 0015); `python -I tools/verify_parts.py`
- Annotations, `crates/telchar-document/src/`: `annotation` (types), `annotation_shapes`, `annotation_writer`, `annotation_reader`
  (reading, adding, removing), `annotation_check`, `annotation_path` (curves) (ADR 0010, 0027); `python -I tools/verify_annotations.py`,
  `tools/verify_annotation_options.py [<page rendered by another engine>]`
- Applying redactions, `crates/telchar-document/src/`: `redaction` (API, overlays, structure, search), `redact_content` (content streams), `redact_path`,
  `redact_image`, `glyph_font` (where glyphs are), `rewrite` (copy of the objects) (ADR 0020); `cargo build -p telchar-cli`, then `python -I tools/verify_redaction.py [<seed> [<file.pdf>...]]`
- Filters (Flate, LZW, ASCII85, predictors): `crates/telchar-filters/src/`; the compressor against zlib: `tools/check_deflate.py` (see its first lines)
- Scans: `ccitt`, `jbig2/`, `mq` (arithmetic decoder) in `crates/telchar-filters/src/` (ADR 0022); `python -I tools/verify_scans.py`;
  JPEG 2000: `jpx/`, `crates/telchar-document/src/jpeg2000.rs`, `python -I tools/verify_jpeg2000.py`, fixtures from `tools/make_jpx_fixtures.py` (an encoder);
  JPEG: `dct`, fixtures from `tools/make_jpeg_fixtures.py` (an encoder and a reference decoder);
  fixtures from `tools/make_fax_fixtures.py`, `tools/make_jbig2_fixtures.py` (a JBIG2 encoder), tables from `tools/make_fax_tables.py`;
  with `spec/`: `cargo test -p telchar-filters --test jbig2 -- --ignored`
- Font engine (TrueType, cmap, kerning, subsetting; `cff`, `charstring`, `vertical`: ADR 0012): `crates/telchar-fonts/src/`;
  check with `python -I tools/verify_fonts.py`, also with other fonts (see its first lines)
- Font formats and shaping (ADR 0031), `crates/telchar-fonts/src/`: `type1`, `cff2`, `variation`, `glyf`, `shape`, `joining` (generated by `tools/make_joining.py`), `glyph_name` (lists from `tools/make_glyph_names.py`), `embedded` (programs in PDF files);
  fixtures from `tools/make_font_fixtures.py`; `CARGO_TARGET_DIR=target/rel cargo build --release -p telchar-fonts --examples`, then with the same variable `python -I tools/verify_font_formats.py`, `tools/verify_shaping.py` (both also for other fonts)
- Scripts in which letters change places (ADR 0048), `crates/telchar-fonts/src/shape/`: `syllable` (which script, limits of syllables), `indic`, `khmer`, `myanmar`, `universal`; categories in `syllabic.rs`, generated by `tools/make_syllabic.py`; check as marks, and against a HarfBuzz library: `HARFBUZZ=<library> python -I tools/verify_syllables.py [<script>...]`
- Web fonts (ADR 0054): `web_font` in `crates/telchar-fonts/src/`, `brotli` in `crates/telchar-filters/src/` (dictionary and fixtures from `tools/make_brotli_data.py`); `cargo build -p telchar-filters --examples`, then `python -I tools/make_brotli_data.py --check`; `cargo build --release -p telchar-fonts --examples`, then `python -I tools/verify_web_fonts.py [<font>...]` (both need Node.js); fixtures from `tools/make_web_font_fixtures.py`
- Glyphs with colours (ADR 0053): `color` in `crates/telchar-fonts/src/` (reading), `color_glyph` and `color_glyph/gradient` in `crates/telchar-document/src/` (Type 3 fonts; in form fields: `field_font`); `cargo build --release -p telchar-cli`, `cargo build --release -p telchar-document --example color_glyphs`, then `python -I tools/verify_color_glyphs.py [--show <folder>] [<font> <text>...]` (uses Edge or Chrome)
- Variation selectors, Korean from single letters (`shape/hangul`), Syriac, vertical marks: ADR 0052; checked as the syllables above
- Places of marks (ADR 0040): `shape/position` and `combining` (generated by `tools/make_combining.py`) in `crates/telchar-fonts/src/`; `cargo build --release -p telchar-fonts -p telchar-document --examples`, then `python -I tools/verify_shaping.py`
- Glyphs and the text they belong to: `ShapedRun::left_to_right` in `crates/telchar-fonts/src/shape.rs`, `docs/glyph-map.md`, example `glyph_map.rs`
- Text of both directions (ADR 0049): `bidi` in `crates/telchar-fonts/src/` (`bidi_data.rs` is generated by `tools/make_bidi.py`), `shape/reach` (glyphs that typing can need); `cargo build --release -p telchar-fonts --example dump_bidi`, then `ICU=<library> FRIBIDI=<library> python -I tools/verify_bidi.py`.
  Shaped form fields: `field_font`, `appearance`, `rich_layout`; `cargo build --release -p telchar-document --example form_lines --example shaped_lines`, then `python -I tools/verify_shaped_forms.py`
- Simple fonts, CMaps, `crates/telchar-document/src/`: `simple_font`, `cmap` (`cmaps.bin` is generated by `tools/make_cmap_tables.py`), `font_program` (glyphs of codes); `python -I tools/verify_typography.py`. Licences of generated tables: `LICENSE-DATA.md` of the crates
- Type 3 fonts, `crates/telchar-document/src/`: `type3`, `type3_check` (ADR 0014); `python -I tools/verify_type3.py [<page rendered by another engine>]`
- Catalog, page tree, content, geometry, text: `crates/telchar-document/src/`
- Tagged PDF, `crates/telchar-document/src/`: `marked` (content marks), `structure` and
  `attributes` (writing), `standard` (types, nesting rules), `tags` (reading, diagnostics),
  `attribute_rules` (table of attributes: values, inheritance, defaults), `tagged_form` (content items of forms),
  `tagging` (annotations of existing files), `wtpdf`, `wtpdf_table` (ADR 0004, 0026);
  `structure_rules.rs` is generated by `tools/make_structure_rules.py`; `python -I tools/verify_structure.py`
- Image engine (PNG, JPEG, stencil masks; `gif`, `bmp`, `tiff`, `webp`: ADR 0045, `cargo build -p telchar-images -p telchar --examples`, then `python -I tools/verify_image_files.py [<image>...]`, fixtures with `--fixtures`): `crates/telchar-images/src/`; `image`, `image_check`, `image_color` (PNG colour chunks),
  `inline_image` and `external` (stream data in other files) in `crates/telchar-document/src/` (ADR 0011, 0021); `python -I tools/verify_image_options.py`
- Barcodes (ADR 0041): `crates/telchar-barcodes/src/`: `qr`, `micro_qr`, `data_matrix`, `pdf417` (`pdf417/patterns.rs` is generated by `tools/make_pdf417_table.py`), `aztec`, `linear`, `databar`, `gs1` (also Digital Link); drawn by `ContentBuilder::draw_barcode`; `cargo build -p telchar-barcodes --examples`, then `python -I tools/verify_barcodes.py [<file.pdf>...]`
- Colour and painting, `crates/telchar-document/src/`: `color`, `icc`, `function`,
  `calculator` (Type 4 programs), `shading`, `pattern`, `transparency`, `output_intent` (ADR 0005)
- Halftones, transfer functions, reference XObjects, checks of graphics states and patterns, `crates/telchar-document/src/`: `halftone`, `reference`, `graphics_check` (ADR 0023);
  `python -I tools/verify_print_control.py [<CMYK profile> <file.pdf>]` (see its first lines)
- Reading colour spaces, output intents, print production, `crates/telchar-document/src/`: `color_reader`, `output_intent`, `production` (separations, `Trapped`, printer's marks), `xml` (reader for rich text and spectral data) (ADR 0024); `python -I tools/verify_production.py [<page rendered by another engine>]`
- PDF/X-4, `crates/telchar-document/src/`: `pdfx` (builder mode, document rules), `pdfx_content` (colours and fonts where they paint) (ADR 0033); profile from `tools/make_cmyk_profile.py`; `cargo build -p telchar-cli`, then `python -I tools/verify_pdfx.py [<file that names PDF/X-4>...]` (with `spec/print/`)
- PDF/A (parts 2 to 4) and PDF/UA (ADR 0036), `crates/telchar-document/src/`: `pdfa` (builder mode, document rules), `pdfa_content` (what is painted), `pdfa_syntax` (bytes of the file), `xmp_schema` (known properties, descriptions of own ones), `pdfua` (both parts: writing, identification); PDF/UA-1 (ADR 0046): `pdfua1` (document, annotations, language), `pdfua1_content`, `pdfua1_structure`; shared with PDF/X: `content_use` (walks through all content that paints), `font_check` (fonts and the codes shown, also for WTPDF);
  `cargo build -p telchar-cli`, then `python -I tools/verify_pdfa.py [<file.pdf>...]` (veraPDF)
- Existing files to PDF/A (ADR 0047), `crates/telchar-document/src/`: `pdfa_convert` (API, metadata, output intent, missing appearances), `pdfa_repair` (single objects), `font_embed` (missing fonts from given files, ADR 0051); `cargo build -p telchar-cli`, then `python -I tools/verify_to_pdfa.py [--font [<name>=]<file>]... [<file.pdf>...]` (veraPDF, MuPDF)
- Electronic invoices (ADR 0037): `invoice` in `crates/telchar-document/src/`; `cargo build -p telchar-cli`, then `python -I tools/verify_invoice.py [<file.pdf>...]` (veraPDF with Saxon; more with `spec/zugferd/` and Mustang in `target/mustang/`)
- Pages of existing files to new ones (ADR 0038), `crates/telchar-document/src/`: `assembly`, `assembly_structure`; `cargo build -p telchar-cli`, then `python -I tools/verify_assembly.py [<file.pdf>...]`
- Smaller files (ADR 0043, 0050): `optimize` and `font_subset` (glyphs in use; `embedded_subset` in `crates/telchar-fonts/src/` makes the programs) in `crates/telchar-document/src/`, `jpeg_encoder` in `crates/telchar-filters/src/`; `cargo build -p telchar-cli`, then `python -I tools/verify_optimize.py [<file.pdf>...]`
- SVG images (ADR 0055), `crates/telchar-document/src/`: `svg` (API), `svg/`: `tree` (elements), `style` (style sheets), `values`, `draw` and `canvas` (to PDF), `server` (gradients, patterns), `text`, `filter`, `raster`; `cargo build --release -p telchar-cli`, `cargo build --release -p telchar-document --example svg_images`, then `python -I tools/verify_svg.py [--show <folder>] [<image.svg>...]` (Edge or Chrome)
- Shadows and glows (ADR 0056), `crates/telchar-document/src/`: `shadow` (API, also bevels), `grid` (pixels, blur), `coverage/` (areas and lines to pixels, also used by `telchar-render`); `python -I tools/verify_shadows.py [--show <folder>]` (Edge or Chrome)
- Effects (ADR 0059), `crates/telchar-document/src/`: `text_effect` (outlines, patterns, text along paths), `image_effect` (grey, two colours, contrast), `lighting` (light on surfaces, for bevels and SVG), `svg/noise` (`feTurbulence`, `feDisplacementMap`); `cargo run -p telchar --example effects`, then `python -I tools/verify_effects.py [--show <folder>]` (Edge or Chrome)
- Signing on the command line (ADR 0057, 0061), `crates/telchar-cli/src/`: `sign` (also long-term data), `http` (time-stamps, OCSP, revocation lists: the only use of the network); `tests/sign.rs`; long-term: fixtures from `tools/make_long_term_fixtures.py`, `cargo build -p telchar-cli`, then `python -I tools/verify_long_term.py` (OpenSSL, pyHanko)
- Stamps (ADR 0060): `crates/telchar-document/src/editor/stamp.rs`, `crates/telchar-cli/src/stamp.rs`; `cargo build -p telchar-cli`, then `python -I tools/verify_stamp.py`
- Codes for payments (ADR 0058): `payment` in `crates/telchar-barcodes/src/`, `swiss_payment` in `crates/telchar-document/src/`; example `swiss_bill.rs`
- Comparing documents (ADR 0044): `compare`, `difference` (sequences) in `crates/telchar-render/src/`; `cargo build -p telchar-cli`, then `python -I tools/verify_compare.py [--show <folder>] [<file.pdf>...]`
- Text of pages with positions (ADR 0039): `page_text` in `crates/telchar-document/src/`; `python -I tools/verify_text.py [--show] [<file.pdf>...]`
- RGB to CMYK (ADR 0035): `conversion` in `crates/telchar-document/src/`; `cargo build -p telchar-document --example ink_samples`, then `python -I tools/verify_inks.py [<press.icc>...]`
- Pictures of pages (ADR 0034), `crates/telchar-render/src/`: `interpret` (content to a list of items; `interpret/annotations`), `guides` (page boundaries), `canvas` (painting; areas to pixels: `coverage` in `telchar-document`), `glyphs` (coverage of glyphs that is kept), `picture` (the list), `layer` (transparency), `shade` (shadings), `preview` and `changes` (only what has changed), `path`, `image`, `color` (colour spaces to sRGB, inks of proofs), profiles: `icc_transform` in `crates/telchar-document/src/` (`python -I tools/verify_profiles.py [<profile.icc>...]` compares with LittleCMS); what it reads from documents: `drawing` and `shading_reader` in `crates/telchar-document/src/`, PNG: `png_writer` in `crates/telchar-images/src/`;
  `cargo build -p telchar-cli`, then `python -I tools/verify_render.py [--show <folder>] [<file.pdf>...]` and `tools/verify_plates.py` (inks); speed: examples `speed` and `font_times` (fonts, pages of a file) of the crate, `tools/measure_speed.mjs` (see its first lines)
- Metadata and document data, `crates/telchar-document/src/`: `metadata` (simple form), `xmp` (data), `metadata_reader`, `page_piece`, `names` (name dictionary, templates), `language`, `catalog_check` (entries that no other check examines), `crates/telchar-file/src/extension.rs` (ADR 0025); `python -I tools/verify_document_data.py`
- Pixel check of the graphics example: `python -I tools/verify_graphics.py`
- Pixel check of the colour example: `python -I tools/verify_color.py` (MuPDF); second engine:
  `powershell -File tools/render_windows.ps1 examples/output/color.pdf <dir>`, then
  `python -I tools/verify_color.py <dir>`
- Fixtures: `tests/fixtures/fonts/` (Inter, SIL OFL 1.1; CFF fonts generated by `tools/make_cff_fixture.py`), `tests/fixtures/images/`
  (generated by `tools/make_image_fixtures.py`, checked against Pillow)
- Pixel check of the images example: `python -I tools/verify_images.py [<page rendered by another engine>]`
- Structure check of tagged files: `python -I tools/verify_tags.py <file.pdf>`
- WTPDF validation with veraPDF (development only, installed outside the repository):
  `cargo run -p telchar --example tagged -- <declared.pdf>`, then
  `verapdf -f wt1a <declared.pdf>` and `-f wt1r`
- All objects of the examples against the Arlington PDF Model (veraPDF build for it in `target/arlington`, see the first
  lines of the tool): `python -I tools/verify_arlington.py [<file.pdf>...]`; what is not followed is explained there
- Command line program: `crates/telchar-cli/src/`; a new command also needs an entry in `help.rs`, which `tests/help.rs` compares with the program
- Guide for users of the library: `crates/telchar/src/guide.md` (its programs are doctests); for contributors: `CONTRIBUTING.md`, `SECURITY.md`, `docs/security.md` (limits); origin of data: `THIRD-PARTY.md`; releases: `docs/releasing.md`; CI: `.github/workflows/ci.yml`
- Examples: `crates/telchar/examples/` -> `examples/output/`; how an application uses the API: `letter.rs`; tests for it: `text_lines` in `crates/telchar-document/tests/`. The program in `README.md` is compiled as a doctest
- Behaviour of viewers (Acrobat Reader), what could not be tested: `docs/viewers.md`
- Next tasks: `docs/implementation-plan.md`
