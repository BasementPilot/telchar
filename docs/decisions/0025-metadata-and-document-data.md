# ADR 0025: Metadata and document data

Date: 2026-12-15. Status: accepted.

**XMP is a tree of properties, not text.** `Xmp` reads and writes the part of RDF that ISO 16684-1 uses: text, URIs,
structures, the three kinds of arrays, and qualifiers. Names have the namespace and not the prefix, as the prefix is free.
What `Xmp` writes it reads again with the same result; a fuzz test checked this. `Metadata` stays the simple form for the
properties that PDF names; its new field `properties` takes the others.

**XML that is not well-formed is an error.** The reader follows XML 1.0 for characters, line ends and white space in
attributes, also for rich text and spectral data. Document type declarations are refused, so that entities cannot cause
much work. `Document::metadata` returns an error for broken XMP and does not fall back to the information dictionary
without notice.

**Which source counts.** The metadata stream comes before the information dictionary, and `Lang` of the catalog before
`dc:language`. The checks compare the dates (14.3.4) as points in time; without a time zone in one of them, only the local
time is compared.

**Metadata of a font belongs to the font program** (Table 347), and so it is written with the font file stream.

**Page pieces.** `is_current` compares the date of the data with `LastModified` of the page or form, as 14.5 describes. The
second-class names of Annex E are only a recommendation for the keys and are not enforced. `PageBuilder::add_piece` sets
`LastModified` of the page to the latest date of its pieces unless the program gives one.

**Templates are pages outside of the page tree.** `DocumentBuilder::add_template` takes a `PageBuilder`, so that everything
on them is written like on a page. Three things are refused: form fields (how their names change in pages made from a
template is the work of the program that does this; `Unsupported("12.7.7")`), tagged content (a template is not part of
the structure) and beads. Form fields on templates, and pages made from them in
existing files, came with ADR 0030.

**Name trees.** All ten trees are read and checked. `Renditions` is written with multimedia (M38).
`AlternatePresentations`, `IDS` and `URLS` are deprecated and not written. `Limits` that are wrong are reported for leaves
and intermediate nodes, but they do not prevent reading: all nodes are visited.

**A document has at least one page.** The errata added this to Table 30. `DocumentBuilder::finish` returns an error for
a document without pages, which it did not before.

**Each error is reported once.** `catalog_check` only examines entries that no other check does. A test file for each entry
with two wrong types showed which ones these are. For templates, it also examines the entries that other checks examine for
pages.

**Redaction looks at what is not shown.** The search for removed text now includes templates and named appearances, and
related files and private data are listed as not searched. Before, text in a template was not reported. Marks on a template
are refused, as they would stay without effect.

**Languages** are checked for the form of BCP 47, not with the registry of subtags, which changes.

**Tests.** The XMP of the example is read by Python's XML parser and pypdf, name trees and related files by pypdf, the
attachment by qpdf and MuPDF. MuPDF and PDFium show the template like the page that was made from it. The specification
files show real errors: `Limits` in the root of the parent tree, and `PieceInfo` without `LastModified`.
