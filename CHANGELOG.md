# Changelog

## Unreleased

- M1: PDF objects, lexer, iterative parser and canonical serializer (7.2, 7.3, errata #300/#327/#379).
- M2: File header, cross-reference table, trailer, reader with Prev chain, writer, incremental updates following Annex H.7, MD5 file identifiers, file-structure diagnostics.
- M3: Catalog, balanced page tree, inherited page attributes, resources, content stream builder and parser (Annex A operator table), document diagnostics, CLI, vector graphics example.
- M4: `telchar-filters`: ASCIIHex, ASCII85, LZW, Flate (native inflate and deflate with package-merge Huffman codes), RunLength, TIFF and PNG predictors, filter pipelines with limits; content streams are Flate-compressed by default.
- M5: Object streams and cross-reference streams (read and write), hybrid-reference files (read), stream-based incremental updates, `XrefMode` for `FileWriter` and `DocumentBuilder`.
- M6: `telchar-fonts`: native TrueType parsing, cmap, metrics, GPOS/kern pair kerning, embedding permissions, subsetting; Type 0 / CIDFontType2 text with font descriptors, subset tags and ToUnicode CMaps; text operators, shaping and measurement APIs; Inter (OFL) fixture and text example.
- M6b: OpenType fonts with name-keyed CFF outlines, embedded whole as CIDFontType0 with FontFile3 /OpenType; generated CFF test font; fonts embedded whole carry no subset tag.
- M7: `telchar-images`: native PNG decoder (all colour types, depths, tRNS, Adam7, CRC-32) and baseline JPEG inspection; image XObjects with Flate/PNG prediction, soft masks, colour key masks, Indexed palettes and DCTDecode pass-through; images example with a pixel-level check.
- M8: Text strings (PDFDocEncoding, UTF-16BE, UTF-8, language escapes), dates, native XMP metadata streams, Info dictionary with CreationDate/ModDate, catalog Lang, metadata diagnostics; CLI shows Info and metadata.
- M9: Name and number trees, explicit and named destinations, document outline, page labels, link annotations with GoTo and URI actions; reader access and structural diagnostics; navigation example verified with MuPDF and pypdf.
- M10: Graphics state parameter dictionaries (ExtGState), blend modes, Type 2/3 functions, axial and radial shadings, shading patterns, form XObjects; graphics example with pixel checks.
- M11: Tagged PDF: marked content and artifacts, structure elements with typed attributes, custom namespaces with role maps, parent and ID trees, tagged links, structure destinations; nesting rules of Annex L and ISO/TS 32005 enforced when writing; structure reader with diagnostics; `check_wtpdf` for the machine-checkable subset of WTPDF 1.0; PDF Declarations in XMP; CLI commands `tags` and `wtpdf`. Characters that share a glyph now keep distinct character codes and extract correctly. `Link` gained `contents` and `areas`, `ShapedText` gained `codes`, `Metadata` gained `declarations`.
