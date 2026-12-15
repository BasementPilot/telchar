# ADR 0001: Telchar is independent of other projects

Date: 2026-12-15. Status: accepted (permanent).

## Context

Layout libraries and XML tools can use Telchar to write PDF files. Early
planning considered deferring text output to a layout library because PDF 2.0 requires `FirstChar`, `LastChar`, `Widths` and
`FontDescriptor` even for the standard 14 fonts (Table 109), and their
metrics are not part of ISO 32000-2.

## Decision

- Telchar never depends on such projects. Dependencies only point to Telchar.
- Telchar implements fonts and text natively in a dedicated crate
  `telchar-fonts`: TrueType/OpenType parsing, metrics extraction,
  character-to-glyph mapping, advance widths, subsetting, embedding, font
  descriptors, CIDFontType2, Type 0 fonts, ToUnicode CMaps, text measurement,
  positioning and the text operators.
- Missing standard-14 metrics are no reason to add dependencies or postpone
  text: Telchar embeds user-provided TrueType fonts and reads all metrics
  from their tables.
- Telchar must produce complete PDFs with text, images and vector graphics
  on its own.
- XMP metadata is written by Telchar itself, not through an XML library.

## Consequences

Telchar exposes stable low-level APIs (document builder, resources, content
streams, fonts, text measurement) that layout libraries can use. Paragraph
layout, line breaking, pagination, tables and XSL-FO stay outside of Telchar.
