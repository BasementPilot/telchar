# ADR 0004: Logical structure model and nesting rules

Date: 2026-12-15. Status: accepted.

**Elements are arena handles.** `DocumentBuilder::add_element` returns an
`ElementId`; `PageBuilder::begin_tag` and `add_tagged_link` attach content.
Children are stored in call order, so the caller controls the logical content
order (14.8.2.5) independently of painting order. Marked-content identifiers,
parent tree keys, `Pg` and MCR/OBJR dictionaries are never the caller's task.

**Invalid structures are errors.** `finish` applies the nesting matrix of
Annex L and ISO/TS 32005 Table 5 and refuses to write a file that violates it.
The same function (`standard::check_rules`) produces diagnostics for files
being read. `tools/make_structure_rules.py` generates the matrix from the
licensed documents and cross-checks both; only codes are stored.

**Div under L.** 14.8.4.8.2 describes nested lists "within a Div" of the parent
list, but Annex L and Table 5 do not permit `Div` as a child of `L`. The
matrices are normative tables and agree with each other, so they win. Nested
lists go directly into `L` or into `LBody`.

**WP containing Figure.** Annex L has an undefined code there; Table 5 of
ISO/TS 32005 (any number) is used.

**PDF 1.7 structures are read leniently.** The matrix is applied only when an
element resolves to the PDF 2.0 namespace (ISO/TS 32005 5.2). Telchar itself
always writes explicit namespaces and hence requires PDF 2.0.

**Structure destinations** are written together with a page destination (`SD`
and `D`), so readers without support for 12.3.2.3 still navigate.

**Characters sharing a glyph** get separate character codes, because each code
needs its own Unicode value (14.8.2.6). TrueType fonts use a `CIDToGIDMap`
stream with Identity-H, which all tested readers understand. CFF fonts have no
such map and use an embedded encoding CMap.

**WTPDF checks are a subset.** `Document::check_wtpdf` covers rules a program
can decide. An empty result is not a conformance claim, and Telchar never
writes a PDF Declaration unless the caller asks for it in `Metadata`.

**Comparison with veraPDF 1.30.4** on deliberately faulty files. Differences
that remain on purpose, because the text of WTPDF supports our reading: a row
fully covered by row spans from above has the same number of logical cells and
is regular (8.2.5.26; veraPDF reports it); a `RowSpan` beyond the last row
(8.2.5.26), private use characters in text strings (8.6) and an `FENote`
without citations (8.2.5.14.1) are reported here but not by veraPDF.

**Declaration URIs** follow PDF Association erratum 395
(`http://pdfa.org/declarations/wtpdf#reuse1.0`); the original WTPDF 1.0 text
has a slash before `#`.
