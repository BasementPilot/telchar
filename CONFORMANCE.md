# Conformance

Telchar does **not** claim ISO 32000-2 conformance. This file records, clause
by clause, what is implemented, how it is tested, and what is missing.

Status values: **Done** (implemented, tested, output verified by an
independent reader where applicable), **Partial** (limitations listed),
**Unsupported** (raises `ErrorKind::Unsupported(clause)`), **Planned**.

Independent verification: generated examples are opened with MuPDF
(no repairs, no warnings) and pypdf in strict mode via `tools/verify_pdf.py`.
The structure of tagged files is walked independently by `tools/verify_tags.py`
(pypdf for the tree, pdfminer.six for the marked content). veraPDF
1.30.4 reports the declared variant of `tagged.pdf` as compliant with both WTPDF
1.0 profiles (machine-checkable rules only). Its PDF/UA-2 profile reports a
single failure: Telchar does not write the PDF/UA identification schema.
Signatures and time-stamps are verified with OpenSSL and the Python package
`cryptography`, MAC tokens with a separate implementation, all in
`tools/verify_signatures.py`. Linearized files are checked by
`tools/verify_linearization.py`, which was written from Annex F because no
independent validator was available.

## Coverage matrix

| Clause | Feature | Status | Tests | Known limitations |
|---|---|---|---|---|
| 7.2.2–7.2.3 | Character classes (Tables 1, 2) | Done | syntax `chars` | `{` `}` are regular characters; Type 4 functions have their own tokenizer (`calculator`) |
| 7.2.4 | Comments | Done | syntax `lexer` | — |
| 7.3.2 | Booleans | Done | syntax | — |
| 7.3.3 | Integers and reals (errata #300, #327) | Done | syntax `lexer`, `serialize` | Integers are `i64`; overflow is an error. Reals are written in shortest decimal form, content streams round to 6 decimals |
| 7.3.4.2 | Literal strings, Table 3 escapes, line continuation, EOL normalisation | Done | syntax (spec examples 1–5) | — |
| 7.3.4.3 | Hexadecimal strings | Done | syntax | — |
| 7.3.5 | Names, `#xx` escapes, Table 4 | Done | syntax | Invalid `#` sequences and `#00` are errors |
| 7.3.6 | Arrays | Done | syntax | Nesting depth limit 256 (configurable) |
| 7.3.7 | Dictionaries | Done | syntax | Duplicate keys and non-name keys are errors; null value = absent |
| 7.3.8 | Streams, Table 5, stream extent | Partial | syntax, file, filters | Direct and indirect `Length`; strict EOL rules; `DL` is written for images and checked for its type. Data in external files (`F`, `FFilter`) is never opened by itself: `Document::external_data` names the file, `decode_external` decodes what the caller read, `move_data_to_file` writes such streams |
| 7.3.9 | Null | Done | syntax, file | Undefined references resolve to null |
| 7.3.10 | Indirect objects and references (errata #379) | Done | syntax, file | Object/generation number syntax enforced |
| 7.4.1 | Filter pipelines, DecodeParms (null entries), Table 6 | Done | filters, document (Example 3 chain) | Decode size limit 512 MiB and at most 8 filters per stream (configurable `DecodeLimits`) |
| 7.4.2 | ASCIIHexDecode (decode, encode) | Done | filters | Missing `>` is accepted as end of data |
| 7.4.3 | ASCII85Decode (decode, encode) | Done | filters | All three "shall never occur" conditions are errors |
| 7.4.4.2 | LZWDecode (decode, encode), EarlyChange | Done | filters (Table 7 / Example 2) | Encoder uses EarlyChange 1 |
| 7.4.4 | FlateDecode: RFC 1950/1951 inflate and deflate | Done | filters, zlib interop in both directions | Preset dictionaries are errors; Adler-32 is verified. Encoder about 10 MB/s, decoder about 120 MB/s |
| 7.4.4.4 | Predictors 2 (TIFF, 1-16 bit) and 10-15 (PNG, all five tags) | Done | filters | PNG encoding chooses the filter per row (Predictor 15) |
| 7.4.5 | RunLengthDecode (decode, encode) | Done | filters | — |
| 7.4.6 | CCITTFaxDecode: Group 3 and Group 4, all entries of Table 11, decoding and encoding; embedding as images, stencil masks and inline images; diagnostics | Done | filters `fax` (data of libtiff), document `scans`, `tools/verify_scans.py` (MuPDF, PDFium, libtiff) | The uncompressed mode of T.4 and T.6 raises Unsupported |
| 7.4.7 | JBIG2Decode: all segment types that PDF permits, `JBIG2Globals`; embedding pages of JBIG2 files as images and stencil masks; diagnostics | Done | filters `jbig2` (generated files, H.1 and usable conformance data of T.88), document `scans`, `tools/verify_scans.py` (MuPDF, PDFium) | Telchar does not encode JBIG2. No other reader at hand decodes the template with 12 adaptive pixels; it is tested with conformance data of T.88, and with typical prediction only with Telchar's own generator. Parts of that data contradict T.88 and are rejected (ADR 0022) |
| 7.4.8 | DCTDecode: baseline and progressive JPEG of T.81, also with 8 bits and four tables (extended sequential), restart intervals, `DNL`, all sampling factors; `ColorTransform` and the Adobe marker; diagnostics | Done | filters `dct` (generated files with computed pixels, files of libjpeg), document `redaction` | The other processes of T.81 (arithmetic coding, 12 bits, lossless, hierarchical) are not permitted in PDF and raise Unsupported. Telchar does not encode JPEG. Embedding: see 7.4.8 below (ADR 0022) |
| 7.4.9 | JPXDecode: everything in T.800, with the JP2 file format and what JPX files have in common with it (several colour spaces with precedence, any ICC profile); embedding files as they are with their colour space and opacity (`SMaskInData`) or with a colour space of the document, also as stencil masks; diagnostics | Partial | filters `jpx` (generated files, files of OpenJPEG, example J.10 of T.800), document `jpeg2000`, `tools/verify_jpeg2000.py` (MuPDF, PDFium) | Samples with more than 31 bits (PDF permits 38) and the extensions of T.801 and T.814 in codestreams raise Unsupported. The colour spaces of T.801 (CIELab, e-sRGB and others; that Recommendation is not at hand) can only be used with a colour space of the document. Of samples with 16 bits and lossy compression, the last two bits can differ from other decoders. Telchar does not encode JPEG 2000 (ADR 0022) |
| 7.4.10 | Crypt filter | Done | file `security`, filters | Decrypted by the file layer; must be the first filter |
| 7.5.2 | File header, binary comment | Done | file | Leading bytes before `%PDF-` supported; missing binary comment is a diagnostic |
| 7.5.3 | File body | Done | file | — |
| 7.5.4 | Cross-reference table, free list | Done | file (Examples 2, 3) | Strict 20-byte entries; gaps and free-list errors are diagnostics |
| 7.5.5 | Trailer, Table 15, startxref, %%EOF | Done | file | — |
| 7.5.6 | Incremental updates | Done | file (Annex H.7 stages 1–4) | See ADR 0003 for entry 0 |
| 7.5.7 | Object streams (Table 16): reading, writing | Done | file `compressed_structure`, examples | Writer puts at most 200 objects in a stream, never streams or bare references; `Extends` is not written (readers locate objects through the xref) |
| 7.5.8.1–7.5.8.3 | Cross-reference streams (Tables 17, 18): W, Index, types 0/1/2, unknown types as null | Done | file, examples | Field widths up to 8 bytes |
| 7.5.8.4 | Hybrid-reference files (XRefStm, search order) | Partial | file | Read only; the writer produces pure table or pure stream files |
| 7.5.6 | Incremental updates of stream-based files | Done | file, example `incremental-update.pdf` | The update uses the same kind of section as the latest one |
| 7.6.2, 7.6.3 | Encryption of strings and streams; AES-256-CBC (`AESV3`) | Done | crypto, file `security`, example `encrypted.pdf` | Verified with MuPDF and pypdf |
| 7.6.3.2 | RC4 and AES-128 (`V` 1, 2, 4; deprecated) | Read and update only | file `security` | New files always use AES-256; `V` 0 and 3 raise Unsupported |
| 7.6.4 | Standard security handler, revision 6: passwords, permissions, Algorithms 2.A, 2.B, 8–13 | Done | file `security` | Permissions are reported; only updates without any permission to change are refused |
| 7.6.4 | Standard security handler, revisions 2–4 (deprecated) | Read and update only | file `security` | Revision 5 raises Unsupported |
| 7.6.5 | Public-key security handlers | Unsupported | file | Follow-up of M13 |
| 7.6.6 | Crypt filters, `Identity`, unencrypted metadata, encryption of embedded files only | Done | file `security`, document `attachments`, example `attachments-encrypted.pdf` | Written: one filter for everything, optionally without metadata, or for embedded files only. MuPDF ignores `EFF`; the result was checked with pypdf and `cryptography` |
| 7.6.7 | Unencrypted wrapper documents: writing, reading, diagnostics | Done | document `collections`, `tools/verify_collections.py` (pypdf, MuPDF) | The payload is the caller's encrypted file; its security handler is not checked against the stated filter |
| 7.11.1–7.11.3, 7.11.5 | File specifications: strings and dictionaries, paths, URLs, `UF`, `Desc`, `AFRelationship`, `RF` (related files), `ID`, `V`; diagnostics | Done | document `attachment`, `attachments`, `document_data`, `tools/verify_document_data.py` (pypdf, MuPDF, PDFium, qpdf) | — |
| 7.11.4 | Embedded files: media type, size, dates, checksum; `EmbeddedFiles` name tree | Done | document `attachments`, `tools/verify_attachments.py` (pypdf, MuPDF) | — |
| 7.11.6 | Collection items and subitems of files and folders | Done | document `collections`, `tools/verify_collections.py` (pypdf) | — |
| ISO/TS 32003 | AES-256-GCM (`AESV4`, `V` 6, `R` 7) with extension declaration | Done | crypto, file `security`, example `encrypted-gcm.pdf` | Verified with a decryptor in Python (`tools/verify_encryption.py`), as no available reader supports it |
| 7.12 | Extensions dictionary: writing and reading extensions of any developer, diagnostics | Done | file `extension`, document `document_data` | ISO/TS 32001 to 32004 are declared automatically |
| ISO/TS 32001 | SHA-3 and SHAKE256 in signatures and time-stamps | Done | crypto, pki, document `signature` | — |
| ISO/TS 32002 | ECDSA (NIST and Brainpool curves), Ed25519, Ed448 | Done | crypto, pki, document `signature` (all nine key types) | Checked with OpenSSL, EdDSA with `cryptography` |
| ISO/TS 32004 | MAC tokens, standalone and attached to signatures | Done | pki `mac`, file `integrity`, example `signed-encrypted.pdf` | The attached token was checked with an independent implementation; no reader that supports this was available |
| 7.7.2 | Catalog: Type, Version, Pages, page mode and layout, `OpenAction`, base URI and the entries in the rows below; types of all entries of Table 29 checked | Done | document, `document_data` | `SpiderInfo` and `NeedsRendering` are deprecated: checked, not written by an API. `Legal` (12.8.5) is only checked to be a dictionary |
| 7.7.3.2 | Page tree nodes, Count, Parent | Done | document | Builder writes balanced trees (fan-out 32); reader detects cycles and shared nodes |
| 7.7.3.3 | Page objects: boundaries, Rotate, Resources, Contents, `UserUnit`, `Dur`, `Trans`, `Thumb`, `B`, `AA`, `PresSteps`, `Metadata`, `PieceInfo`, `LastModified`, `TemplateInstantiated`; types of all entries of Table 31 checked | Done | document, `document_data` | `PZ` and the deprecated `ID` only with `set_entry`; `DPart` comes from the document parts; `VP`: see 12.9; `SeparationInfo`: see 14.11.4 |
| 7.7.3.4 | Inheritance of page attributes | Done | document | — |
| 7.8.2 | Content streams, BX/EX, operand counts, inline images | Done | document | — |
| 7.8.3 | Resource dictionaries | Done | document | — |
| 7.9.5 | Rectangles | Done | document | — |
| 8.3.3–8.3.4 | Transformation matrices | Done | document | — |
| 8.4.2 | Graphics state stack, q/Q balance | Done | document | — |
| 8.4.3–8.4.4 | Line width, cap, join, miter, dash; `cm`, `gs` | Done | document, example | — |
| 8.4.5 | Graphics state parameter dictionaries (Table 57): LW LC LJ ML D RI OP op OPM FL SM SA BM SMask CA ca AIS TK UseBlackPtComp, Font, BG/BG2, UCR/UCR2, TR/TR2, HT, HTO; diagnostics for these dictionaries in all resources and shading patterns | Done | document `graphics`, `halftone`, `graphics_check`, pixel checks `tools/verify_graphics.py`, `tools/verify_color.py`, `tools/verify_print_control.py` | The Windows PDF engine ignores `Font`; PDFium shows wrong characters with it, unless `Tf` follows |
| 11.3.5 | Blend modes (all 16 non-deprecated names) | Done | document, pixel check (Multiply) | — |
| 11.3.7 / 11.6.4 | Constant alpha (CA, ca) | Done | pixel check | — |
| 11.4, 11.6.6 | Transparency group XObjects and page groups: isolated, knockout, blending colour spaces (11.3.4) | Done | document `transparency`, pixel check `tools/verify_color.py` | Groups are written, not composited (no renderer) |
| 11.5, 11.6.5.1 | Soft-mask dictionaries: Alpha, Luminosity, backdrop, transfer function, None | Done | document `transparency`, pixel check `tools/verify_color.py` | — |
| 7.10 | Functions of types 0 (sampled), 2 (exponential), 3 (stitching) and 4 (PostScript calculator, Annex B), written, read (`Document::function`) and evaluated; diagnostics | Done | document `function`, `calculator`, pixel checks `tools/verify_color.py`, `tools/verify_print_control.py` | The standard does not say which cubic splines `Order 3` means; the choice made here is in ADR 0023. Functions that are direct objects are only checked where they are read (halftones, transfer functions) |
| 8.7.4.5 | Shadings of all types: 1 function-based, 2 axial, 3 radial, 4 and 5 triangle meshes, 6 Coons, 7 tensor-product; Background, BBox, AntiAlias (`sh`) | Done | document `shading`, pixel check `tools/verify_color.py` | Mesh data uses whole bytes (ADR 0005). Background with meshes is unverified by rendering: MuPDF and Windows do not paint it |
| 8.7.4 | Shading patterns (PatternType 2), `/Pattern cs ... scn`; `ExtGState` for parameters that apply to the painting | Done | pixel check, `tools/verify_print_control.py` | — |
| 8.11.2 | Optional content groups and membership dictionaries: policies, visibility expressions, intents | Done | document `optional` (truth tables) | — |
| 8.11.3 | Optional content in content streams, XObjects and annotations | Done | document `optional`, `tools/verify_layers.py` (MuPDF) | `Layers::visible_content` follows nested forms, not tiling patterns and Type 3 glyphs |
| 8.11.4 | Configurations, usage, automatic states, list of layers (`ListMode`), alternatives, locked layers | Done | document `optional`, `tools/verify_layers.py` | Automatic states by zoom and language were only checked with the reader of Telchar, because MuPDF, PDFium and the Windows engine ignore them. No viewer was available to show the effect of `ListMode` |
| 8.7.3 | Tiling patterns, coloured and uncoloured; tiling types 1–3 | Done | document `pattern`, pixel check `tools/verify_color.py` | Colours, images and colour-related parameters of `gs` in uncoloured cells, and in forms that they paint, are errors when writing, and reported when reading |
| 8.10 | Form XObjects (BBox, Matrix, own Resources, Group) | Done | pixel check | — |
| 8.5.2 | Path construction (m l c v y h re) | Done | document, pixel check `tools/verify_print_control.py` | — |
| 8.5.3 | Path painting (S s f f* B B* b b* n) | Done | document, example | `F` (deprecated) is parsed only |
| 8.5.4 | Clipping (W W*) | Done | example | — |
| 8.6.8 | Colour operators (G g RG rg K k CS cs SC sc SCN scn) | Done | document, pixel checks `tools/verify_color.py`, `tools/verify_print_control.py` | Component count and range enforced |
| 8.6.5.2–8.6.5.4 | CalGray, CalRGB, Lab | Done | document `color`, pixel check `tools/verify_color.py` | — |
| 8.6.5.5 | ICCBased: profiles of ICC versions 2–4 (Table 67), generated sRGB, RGB and gray profiles | Done | document `icc`, `production`, pixel check `tools/verify_color.py`, `tools/verify_production.py` (pypdf), LittleCMS | Profiles are checked, not evaluated; a `Range` is checked when reading, but not returned |
| 8.6.5.6 | Default colour spaces (DefaultGray, DefaultRGB, DefaultCMYK) | Done | pixel check `tools/verify_color.py` | — |
| 8.6.6.4–8.6.6.5 | Separation, DeviceN and NChannel with colourants, process and mixing hints; reading and checks | Done | document `color`, `production`, pixel check `tools/verify_color.py`, `tools/verify_production.py` (inks of NChannel with MuPDF; colours also with PDFium and the Windows PDF engine) | No tested program uses the mixing hints |
| Annex A | Operator table (73 operators, arity) | Done | document | — |
| 14.4 | File identifiers (MD5, RFC 1321) | Done | file | Content hash plus optional caller entropy |
| 7.9.2 | Text strings: PDFDocEncoding (Table D.3), UTF-16BE and UTF-8 with BOM, language escapes | Done | syntax `text`, document | Writer uses PDFDocEncoding or UTF-16BE |
| 7.9.4 | Dates (parse, format, validation, legacy apostrophe) | Done | syntax `date` | — |
| 14.3.2 | Metadata streams (XMP, ISO 16684-1) of the document, pages, images, forms, fonts and other objects: writing and reading as properties with structures, arrays, language alternatives and qualifiers; diagnostics | Done | document `xmp`, `document_data`, `tools/verify_document_data.py` (pypdf, MuPDF, PDFium, qpdf) | RDF beyond ISO 16684-1 (`rdf:nodeID`, references between descriptions) is an error; the types of properties are not checked against their schemas |
| 14.3.3 | Document information dictionary | Done | document | Builder writes only CreationDate and ModDate, and before PDF 2.0 Trapped (others deprecated in 2.0); reader decodes all entries and diagnoses invalid ones |
| 7.9.6 / 7.9.7 | Name and number trees: balanced writing with Limits, reading with checks of order and of the Limits of all nodes | Done | document `navigation`, `document_data` | Wrong `Limits` are reported and do not prevent reading |
| 12.2 | Viewer preferences (Table 147), page mode, page layout | Done | document `actions`, `tools/verify_presentation.py` (MuPDF, pypdf) | — |
| 12.3.2 | Explicit destinations (all Table 149 forms), named destinations (Dests name tree, catalog Dests) | Done | document, MuPDF, pypdf | — |
| 12.3.2.3 | Structure destinations (`SD` with `D`) for links, outline items and named destinations | Done | document `structure`, MuPDF (page destination) | — |
| 12.3.3 | Document outline: linked lists, Count (open/closed), colour, flags; reader validates structure | Done | document, MuPDF, pypdf | — |
| 12.3.4 | Thumbnail images | Done | document `actions`, `tools/verify_presentation.py` (MuPDF, pypdf) | The caller provides the images; not in linearized files |
| 12.4.2 | Page labels (all styles, prefix, St) | Done | document, MuPDF, pypdf | — |
| 12.4.3 | Articles: threads and beads, with their metadata entries; `Document::articles`, diagnostics | Done | document `actions`, `tools/verify_presentation.py` (MuPDF, pypdf) | Not in linearized files |
| 12.4.4 | Presentations: display duration, all transitions, navigation nodes | Done | document `actions`, `tools/verify_presentation.py` (MuPDF, pypdf) | No available viewer plays the steps; the script follows 12.4.4.2 |
| 12.5.2, 12.5.3 | Entries of all annotations, flags, blend modes (in the appearance or as `BM`); unique names; reading with `Document::annotations`, diagnostics | Done | document `annotations`, `tools/verify_annotations.py`, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | MuPDF, PDFium and the Windows engine ignore `BM`, so that its effect was not seen |
| 12.5.4 | Border styles: solid, dashed, beveled, inset, underlined, cloudy; round corners (`Border`) | Done | document `annotations`, `tools/verify_annotations.py`, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | — |
| 12.5.5 | Appearance streams for all annotations that are created; own normal, rollover and down appearances, also of widgets | Done | document `annotations`, `buttons`, `tools/verify_annotations.py`, `tools/verify_annotation_options.py`, `tools/verify_buttons.py` (MuPDF, PDFium, pypdf), Windows PDF engine | Text fields and choice fields have only the normal appearance (ADR 0028). No viewer was available to show how the appearances change |
| 12.5.6.2, 12.5.6.3 | Markup annotations: author, dates, opacity, replies, groups, states | Partial | document `annotations`, `tools/verify_annotations.py` (MuPDF, pypdf), Windows PDF engine | `ExData` only for geographic data (`MarkupGeo`). Rich text as in 12.7.4.3 |
| 12.5.6.4 | Text annotations with the seven standard icons or own ones | Done | document `annotations`, `tools/verify_annotations.py`, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | The Windows PDF engine shows an icon of its own for all notes |
| 12.5.6.5 | Link annotations (`Dest`, `A`, `PA`, `P`, `QuadPoints`, `Contents`) with visible borders, highlighting modes and own appearances | Done | document, MuPDF, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | MuPDF does not draw links |
| 12.5.6.6 | Free text annotations with callouts and cloudy borders | Partial | document `annotations`, `tools/verify_annotations.py` (MuPDF, pypdf), Windows PDF engine | Rich text as in 12.7.4.3 |
| 12.5.6.7 | Line annotations: all line endings, leader lines, captions, measures | Done | document `annotations`, `measure`, `tools/verify_annotations.py`, `tools/verify_measure.py` (MuPDF, pypdf), Windows PDF engine | |
| 12.5.6.8, 12.5.6.9 | Square, circle, polygon and polyline annotations, also with cloudy borders and curves (`Path`) | Done | document `annotations`, `tools/verify_annotations.py`, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | — |
| 12.5.6.10, 12.5.6.11 | Highlights, underlines, squiggly underlines, strikeouts; carets | Done | document `annotations`, `tools/verify_annotations.py` (MuPDF, pypdf), Windows PDF engine | — |
| 12.5.6.12, 12.5.6.13 | Rubber stamps (14 standard names, own names, images, forms) and ink, also with curves (`Path`) | Done | document `annotations`, `tools/verify_annotations.py`, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | — |
| 12.5.6.14 | Popup annotations | Done | document `annotations`, `tools/verify_annotations.py` (MuPDF, pypdf), Windows PDF engine | — |
| 12.5.6.15 | File attachment annotations with appearances for the four standard icons, or own icons | Done | document `attachments`, MuPDF, Windows, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | — |
| 12.5.6.19 | Widget annotations: appearance characteristics (`MK`) with icons, captions for every state and their arrangement, icon fit, border styles, highlighting, visibility | Done | document `forms`, `buttons`, `tools/verify_buttons.py` (MuPDF, PDFium, pypdf), Windows PDF engine | No viewer was available to show the faces for the cursor and the pressed button |
| 12.5.6.20, 14.11.3 | Printer's mark annotations with several appearances, `MarkStyle` and `Colorants` | Done | document `annotations`, `production`, `tools/verify_annotations.py`, `tools/verify_production.py` (MuPDF, pypdf), Windows PDF engine | That marks should be outside of the trim box is not checked |
| 12.5.6.22 | Watermark annotations with `FixedPrint` | Done | document `annotations`, `tools/verify_annotations.py` (MuPDF, pypdf), Windows PDF engine | How viewers place them when printing was not checked |
| 12.5.6.23 | Redaction annotations: marking, overlay text, `RO`; applying them to text, paths, images, inline images, shadings, forms, patterns, annotations, fields and structure, in a new file | Partial | document `redaction`, `tools/verify_redaction.py` (random marks on all examples; MuPDF, PDFium, pypdf, pdfminer, qpdf) | Images with damaged data or unsupported features (7.4.6–7.4.9) are an error or are removed as a whole; a JPEG or JPEG 2000 image is written without loss afterwards, so that it needs more space; predefined CMaps other than Identity, CMaps based on other embedded ones, and Symbol and ZapfDingbats without widths are an error. Remaining copies of the text elsewhere (outline, metadata) are reported, not changed; embedded files and text in images are not searched. Gap widths and font subsets still hint at the removed text (ADR 0020) |
| 12.5.6.24 | Projection annotations, with and without an appearance | Partial | document `annotation_options`, `tools/verify_annotation_options.py` (MuPDF, PDFium, pypdf), Windows PDF engine | `ExData` of 3D measurements (`3DM`) is not written |
| 12.5.6.16–12.5.6.18, 12.5.6.21, 12.5.6.25 | Sound, movie, screen, trap network, 3D and rich media annotations | Planned | — | Read with their common entries only; sound, movie and trap network are deprecated and will not be written |
| 12.7.3 | Interactive form dictionary (`Fields`, `DR`, `DA`, `SigFlags`, calculation order `CO`) | Done | document `forms` | `NeedAppearances` and `XFA` (deprecated) are not written |
| 12.7.4 | Field dictionaries: names, hierarchy, inheritance, flags; variable text with `DA`, `Q`, automatic font size | Done | document `forms`, `buttons`, `tools/verify_forms.py` (pypdf, MuPDF) | Filling in also works with Symbol, ZapfDingbats, Type 3 fonts and Type 0 fonts with embedded CMaps; not with predefined CMaps except `Identity-H`, and not with vertical writing. Rich text: see the next row |
| 12.7.4.3 | Rich text of fields and annotations (`DS`, `RV`, `RC`): reading, writing, filling in, appearances | Partial | document `rich_text`, `tools/verify_rich_text.py` (MuPDF, PDFium, pypdf) | The format follows the XFA specification, see ADR 0019 and 0028. Not supported, but reported: lists, links. Without a bold, italic or condensed font in the file, the appearance imitates it. Not tested with a viewer that edits rich text |
| 12.7.5.2–12.7.5.4 | Push-buttons, check boxes, radio buttons, text fields, choice fields: creating, reading, filling in, checking | Done | document `forms`, `tools/verify_forms.py` (pypdf, MuPDF in both directions) | Scripts for formatting and calculating are written, not run; filling in reports them |
| 12.7.6.2–12.7.6.4 | Submit-form with all flags and `CharSet`, reset-form and import-data actions | Done | document `forms`, `actions`, `buttons`, `tools/verify_buttons.py` (pypdf) | Carrying them out is work for a viewer |
| 12.7.8 | Forms data format (FDF): reading and writing files with all entries, also appearances and options of fields, pages, scripts, `Differences`, embedded files and the East Asian encodings; export from and import into documents | Partial | file `fdf`, document `fdf`, `tools/verify_fdf.py` (pdfminer, MuPDF, pypdf), `tools/verify_buttons.py`, encodings compared with Windows | Read and written, but not applied to documents: pages from templates. Never applied: scripts, actions. Appearances from other files (`APRef` with `F`) and actions are only reported. No encrypted FDF files (deprecated). Not tested with a viewer that imports FDF |
| 12.7.5.5 | Signature fields: prepared or created when signing, visible or invisible, `Lock` | Partial | document `signature`, MuPDF, pypdf | Binding seed values (`SV`) raise Unsupported |
| 12.8.1 | Signature dictionaries, `ByteRange` | Done | document `signatures`, OpenSSL | `Changes`, `Prop_Build` and `Prop_AuthTime` are not written |
| 12.8.2.2, 12.8.2.4 | DocMDP and FieldMDP: writing, analysis of later changes | Done | document `modification` | Page templates and additions to the structure tree count as forbidden changes (ADR 0007) |
| 12.8.2.3 | Usage rights signatures (deprecated) | Not used | — | Ignored when reading |
| 12.8.3 | `ETSI.CAdES.detached`, `adbe.pkcs7.detached`; signature time-stamps | Done | pki, document, OpenSSL in both directions | No BER indefinite lengths |
| 12.8.3 | `adbe.pkcs7.sha1`, `adbe.x509.rsa_sha1` (deprecated) | Read only | document, files signed by OpenSSL | — |
| 12.8.4 | Document security store, validation-related information; CRL and OCSP | Done | document `signature`, `verify` | No delta or indirect CRLs, no name or policy constraints; `TU` and `TS` are not written |
| 12.8.5 | Document time-stamps | Done | document, OpenSSL in both directions | — |
| 12.8.6 | Permissions dictionary: `DocMDP` | Done | document | — |
| 12.8.7 | Legal attestation dictionary | Planned | — | — |
| 12.6.2, 12.6.3 | Actions, sequences (`Next`), events of the document, pages, annotations and fields; `Document::actions`, diagnostics | Done | document `actions`, `tools/verify_presentation.py` (MuPDF, pypdf) | Scripts are written and listed, never run or checked (ADR 0013). Additional actions are written for widgets; screen annotations, the only others that have them (Table 190), are not written |
| 12.6.4.2–12.6.4.4 | Go-to actions, also to other files and embedded files, with structure destinations in other files | Done | document `actions` (examples of the standard), MuPDF (links in the document) | Remote and embedded targets were not checked with a viewer |
| 12.6.4.5 | Go-to-document-part actions: writing, reading, diagnostics | Done | document `parts`, `tools/verify_parts.py` (pypdf) | None of the viewers used for testing follows them |
| 12.6.4.6 | Launch actions | Done | document `actions`, `buttons` | `Win`, `Mac` and `Unix` are reported but not written: they are deprecated |
| 12.6.4.7, 12.6.4.8 | Thread actions; URI actions (ASCII, percent-encoded UTF-8, `IsMap`) with the base URI of the document | Done | document `actions`, MuPDF | — |
| 12.6.4.11–12.6.4.13 | Hide, named and set-OCG-state actions | Done | document `actions`, `tools/verify_presentation.py` (MuPDF, pypdf) | Only the four named actions of Table 216 are written |
| 12.6.4.15 | Transition actions | Done | document `actions` | — |
| 12.6.4.17 | ECMAScript actions as strings and streams; scripts of the document (`JavaScript` name tree) | Done | document `actions`, `buttons`, MuPDF starts the script of a field | Scripts are never run |
| 12.6.4.9, 12.6.4.10, 12.6.4.14, 12.6.4.16, 12.6.4.18 | Sound, movie, rendition, 3D view and rich media actions | Planned | — | Listed when reading; sound and movie are deprecated and will not be written |
| 14.6 | Marked content: BMC BDC EMC MP DP, nesting with text objects; artifacts (Table 363); `Span` properties; property lists in resources | Done | document `marked`, `structure`, `optional` | Property lists with references are resources (`begin_properties`). The errata require proper nesting with `q`/`Q` and `BX`/`EX`: enforced when writing, checked in files of PDF 2.0 only |
| 14.7.2, 14.7.5 | Structure tree: elements (Table 355), MCR, OBJR, parent tree, ID tree; reading and diagnostics | Done | document `structure`, `structure_details`, `tools/verify_tags.py`, `tools/verify_structure.py`, veraPDF | Content items in form XObjects (`Stm`) for forms that are painted once; not in patterns and Type 3 glyphs. `StmOwn` is read, not written |
| 14.7.4, 14.8.6 | Structure namespaces and role maps (`RoleMapNS`); `RoleMap` when reading | Done | document `structure` | — |
| 14.7.6 | Attribute objects, classes, user properties, attributes of namespaces; values with classes, inheritance and defaults | Done | document `structure_details`, `tools/verify_structure.py` (pypdf) | Revision numbers (14.7.6.3, deprecated) are read, not written |
| 14.8.4, Annex L, ISO/TS 32005 | Standard structure types and nesting rules, enforced when writing, diagnosed when reading | Done | document `standard`, `structure` | See ADR 0004 for two contradictions in the standards |
| 14.8.5 | Standard attributes: List, Table, PrintField, Artifact, FENote and all Layout attributes; values checked when writing and reading | Done | document `attribute_rules`, `structure_details` | Telchar does not lay out text by them. Attributes of other owners (HTML, CSS, ARIA) are not checked |
| 14.9.3–14.9.5 | Alt, ActualText, E | Done | document `structure`, `marked` | — |
| WTPDF 1.0 | Machine-checkable subset for both conformance levels | Partial | document `structure`, `structure_details`, examples `tagged.pdf` and `structure.pdf`, cross-checked with veraPDF on valid and faulty files | Not a conformance check: no judgement of reading order, descriptions or contrast. Of fonts (8.4.5), these are not covered: widths, glyph names outside of a short list, glyphs missing in simple fonts, text with CMaps that Telchar cannot read. Header cells are only reported if they apply to no data cell |
| 14.13 | Associated files of the document, pages, document parts, structure elements, XObjects, annotations and marked content | Done | document `attachments`, pypdf | Requires PDF 2.0. Graphics objects get files with `begin_associated_files` (pages and forms) |
| Annex F | Linearized files: writing with tables, streams and object streams, encryption and MAC; checks of all structures and of the page and shared object hint tables | Done | file `linearized`, document `linearized` (random documents, damaged tables), `tools/verify_linearization.py` | Threads, thumbnails and renditions raise Unsupported; no overflow hint stream; when reading, the tables of F.4.5 to F.4.7 are not checked |
| 14.9.2 | Languages: catalog `Lang`, structure elements, marked content, layers, font descriptors; `MultiLanguageText`; tags checked against the syntax of BCP 47 when writing and reading | Done | document `language`, `document_data` | Subtags are not looked up in the registry |
| 9.2.4 | Glyph metrics, text measurement (`measure`, `ShapedText::width`) | Done | fonts, document `text` | Widths from `hmtx` plus pair kerning; no complex shaping (GSUB ligatures, contextual forms, bidi) |
| 9.3 | Text state operators Tc Tw Tz TL Tf Tr Ts | Done | document, example `text.pdf` | `Tw` has no effect on 2-byte codes (9.3.3); use `TJ` |
| 9.4 | Text objects BT/ET, Td TD Tm T*, Tj TJ ' " | Done | document, example, `tools/verify_print_control.py` | `'` and `"` cannot show kerned text |
| 9.6.3 / ISO/IEC 14496-22 | TrueType parsing: head, hhea, maxp, hmtx, loca, glyf (incl. composites), cmap 0/4/6/12, name, OS/2, post; GPOS PairPos kerning (formats 1, 2, extension), legacy kern format 0 | Done | fonts (cross-checked with MuPDF and fontTools) | Variable fonts embed the default instance |
| 9.6.4, 9.6.5.3 | Type 3 fonts: glyphs with and without colours, resources, encoding, `ToUnicode`, font descriptor; diagnostics | Done | document `type3`, `tools/verify_type3.py` (MuPDF, pypdf, pdfminer, Windows PDF engine), font rules of veraPDF | Bounding boxes of glyphs are not compared with their marks; fonts that are direct objects in resources are not checked; not for form fields (ADR 0014) |
| 9.7.4 | CIDFontType2, CIDSystemInfo, DW, W, CIDToGIDMap (Identity or stream) | Done | document `text` | — |
| 9.2.4, 9.7.4.3 | Vertical writing: DW2, W2, Identity-V; `vhea`/`vmtx`, `VORG` and the GSUB feature `vert` | Done | fonts, document `text`, `tools/verify_fonts.py` (MuPDF, Windows PDF engine) | Characters stand upright: rotating Latin text is up to the caller; no vertical kerning |
| 9.7.4.2 / Table 124 | OpenType with CFF outlines, name-keyed or CID-keyed: CIDFontType0, FontFile3 /CIDFontType0C | Done | fonts `cff`, `charstring`, document, `tools/verify_fonts.py` (outlines compared with fontTools; MuPDF, pypdf, pdfminer, Windows PDF engine), font rules of veraPDF | CFF2 and Type 1 charstrings raise Unsupported; fonts for simple font dictionaries need TrueType outlines |
| 9.7.5.2 | Identity-H and Identity-V encodings | Done | document | Other predefined CMaps are not used |
| 9.7.6 | Type 0 fonts | Done | document | — |
| 9.8 | Font descriptors (Table 120), flags (Table 121) | Done | document | StemV is 0 (unknown); Serif flag from PANOSE when available |
| 9.9 | Embedded TrueType programs (FontFile2, Length1), fsType permissions | Done | fonts, document | Subsets keep glyph IDs; required tables plus cvt/fpgm/prep |
| 9.9.2 | Subsets of TrueType and CFF fonts, unique six-letter tags; no tag for fonts with all glyphs | Done | fonts, document | — |
| 9.10.3 | ToUnicode CMaps (bfchar, UTF-16BE) | Done | document, text extraction with MuPDF, pypdf and pdfminer | One character per code |
| 9.6.2.2 | Standard 14 fonts | Not used | — | PDF 2.0 requires widths and descriptors; Telchar embeds fonts instead (ADR 0001) |
| 8.9.3–8.9.5 | Image XObjects (Table 87): device spaces, the ICC profile of the PNG or JPEG file, the colours stated by the PNG file (`cICP`, `sRGB`, `gAMA`, `cHRM`), or any other space with matching components; `Decode`, `Interpolate`, `Intent`, 1–16 bit, Flate with PNG predictor; diagnostics for image dictionaries | Done | images, document `images`, pixel checks `tools/verify_images.py`, `tools/verify_image_options.py` (MuPDF, PDFium, Windows PDF engine) | Code points for high dynamic range or narrow range have no ICC profile here: other statements of the file count, or else it is an error (ADR 0021) |
| 8.6.6.3 | Indexed colour spaces, with tables as strings and streams | Done | images, document `color`, `production`, pixel checks `tools/verify_color.py`, `tools/verify_production.py` | — |
| 8.9.6.4 | Colour key masking (`Mask` array) | Done | document, pixel check | From PNG `tRNS` (exact values) |
| 8.9.6.2–8.9.6.3 | Stencil masks (also in uncoloured patterns), explicit masks | Done | images, document `images`, `tools/verify_images.py` (MuPDF, Windows PDF engine) | — |
| 11.6.5.2 | Soft-mask images (`SMask`, DeviceGray, any depth), from alpha or given separately, also for JPEG; `Matte` | Done | document `images`, `tools/verify_image_options.py` (MuPDF, PDFium, Windows PDF engine) | Samples are checked against the matte colour, not mixed by Telchar |
| 7.4.8 | DCTDecode pass-through of baseline and progressive JPEG; Adobe APP14 CMYK inversion; `ColorTransform` for plain RGB | Done | images, document `images`, `tools/verify_images.py` (MuPDF, Windows PDF engine) | Extended, lossless, hierarchical and arithmetic-coded JPEGs, which PDF does not permit, raise Unsupported |
| PNG (ISO/IEC 15948) | Decoding: all colour types and depths, PLTE, tRNS, Adam7, colour chunks, CRC-32 | Done | images (23 fixtures cross-checked with Pillow) | Other ancillary chunks are ignored |
| 8.9.7 | Inline images: reading, writing, diagnostics for pages, form XObjects, tiling patterns and Type 3 glyphs | Done | document `inline_image`, `images`, `tools/verify_images.py` (MuPDF, pdfminer, Windows PDF engine) | — |
| 14.11.2 | Page boundaries and their guidelines (`BoxColorInfo`); boxes are checked against MediaBox | Done | document `actions`, `tools/verify_presentation.py` (MuPDF, pypdf) | — |
| 14.11.5 | Output intents of documents and pages (Tables 401, 402): writing, reading, checks | Done | document `output_intent`, `production`, `tools/verify_production.py` (pypdf, LittleCMS), veraPDF (PDF/A-4 rules) | `SpectralData`: only the name of the colourant is checked, not the other rules of ISO 17972-4, and not with an independent program |
| 12.3.5, 12.3.6 | Collections (portfolios): fields, view, sorting, colours, split, folders, navigators; reading, diagnostics | Done | document `collections`, `tools/verify_collections.py` (pypdf, MuPDF) | Not tested in a viewer that presents collections. Collections of existing files cannot be changed. Names in folders are compared without canonical equivalence (ADR 0016) |
| 8.9.5.4 | Alternate images, also by layer; diagnostics | Done | document `images`, `tools/verify_image_options.py` (pypdf) | Which version is shown is up to the viewer; no program here chooses another one |
| 8.10.4 | Reference XObjects: writing, reading, finding the page in the target, diagnostics | Done | document `reference`, `tools/verify_print_control.py` (pypdf) | Nothing tested shows the referenced page; all programs show the proxy |
| 10.4–10.7 | Transfer functions, black generation, undercolour removal, halftones of types 1, 5, 6, 10 and 16 with all predefined spot functions, flatness, smoothness: written, read, diagnostics | Partial | document `halftone`, `tools/verify_print_control.py` (pypdf) | Colour conversion, halftoning and scan conversion themselves are work of a renderer. No program that applies halftones was available for tests |
| 12.7.7 | Named pages and templates: writing, reading, diagnostics | Partial | document `document_data`, `tools/verify_document_data.py` (pypdf, MuPDF, PDFium, qpdf) | Form fields on templates are refused; making pages from templates in existing files is not implemented |
| 7.7.4 | Name dictionary: all trees read and checked; `Dests`, `AP`, `JavaScript`, `Pages`, `Templates`, `EmbeddedFiles` written | Partial | document `names`, `document_data` | `Renditions` not written (multimedia, M38); the deprecated `IDS`, `URLS` and `AlternatePresentations` will not be written |
| 8.6.5.8, 8.6.5.9, 8.6.7 | Rendering intents, black point compensation, overprint control as entries of graphics states, and as operator `ri` | Done | document `graphics`, `content`, `color`, `tools/verify_print_control.py`: separations of overprinted colours with MuPDF; colours of all intents with a CMYK profile, compared with LittleCMS | — |
| 9.7.5.3 | Embedded CMap files | Planned | — | Only the predefined CMaps of 9.7.5.2 |
| 14.9.6 | Pronunciation: `Phoneme`, `PhoneticAlphabet`, `PronunciationLexicon` | Done | document `structure_details`, `tools/verify_structure.py` | The content of lexicons (PLS) is not examined |
| 14.11.7 | Open prepress interface (deprecated) | Not used | — | — |
| 12.9 | Measurement properties: viewports, rectilinear measures, number formats, measures of annotations, images and forms; measuring and the algorithm of 12.9.2; reading, diagnostics | Done | document `measure` (example of the standard), `tools/verify_measure.py` (pypdf, MuPDF) | Not tested in a viewer with measuring tools. Viewports of existing pages cannot be changed |
| 12.10 | Geospatial measures, coordinate systems (EPSG, WKT), point data; reading, diagnostics | Partial | document `measure`, `tools/verify_measure.py` (pypdf, MuPDF) | Coordinate systems are not interpreted or converted; positions come from an affine fit, `PCSM` is not applied (ADR 0017). The geospatial data of 3D annotations are not supported. Not tested in a viewer that knows maps |
| 12.11 | Document requirements: writing, reading with penalties, versions and handlers, diagnostics | Partial | document `parts`, `tools/verify_parts.py` (pypdf) | Not written: `Encryption`, `DigSig` dictionaries, types and extensions of vendors (ADR 0015). Listed, not evaluated |
| 13 | Multimedia, 3D artwork, rich media | Planned | — | Sound and movies are deprecated |
| 14.2 | Procedure sets (deprecated) | Not used | — | — |
| 14.3.4 | Dates of the metadata and of the information dictionary: compared by the checks | Done | document `document_data` | — |
| 14.5 | Page-piece dictionaries of documents, pages and forms, with dates that show whether they are current; diagnostics | Done | document `document_data`, `tools/verify_document_data.py` (pypdf, MuPDF, PDFium, qpdf) | — |
| 14.10 | Web capture (deprecated) | Not used | — | Will not be written; the name trees and page entries are checked for their types |
| 14.11.4 | Separation dictionaries (deprecated) | Done | document `production`, `tools/verify_production.py` (pypdf) | Written only to files before PDF 2.0; read from all |
| 14.11.6 | Trapping: `Trapped` | Done | document `production`, `tools/verify_production.py` (pypdf) | In the information dictionary (deprecated) only before PDF 2.0. Trap networks (deprecated) are not written; their number and place are checked |
| 14.12 | Document parts: hierarchy, levels, metadata, associated files, metadata streams; reading, diagnostics | Done | document `parts`, `tools/verify_parts.py` (pypdf) | Parts of existing files cannot be changed. The independent readers do not interpret parts; the script checks the rules on their objects |
