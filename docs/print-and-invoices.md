# Build guide: PDF/X-4 and ZUGFeRD

What to build, in which order, and what not to build. It details M40, M47, M48 and M49 of
[implementation-plan.md](implementation-plan.md). Names of new functions are proposals; everything else is a requirement.
Last checked against the code on 2026-12-17.

## Overview

| Step | Needed for | State | Blocked by |
|---|---|---|---|
| X1 Rules of PDF/X-4 from public sources | PDF/X-4 | done (M40, ADR 0033) | — |
| X2 Checks that are known to be missing | PDF/X-4 | open | partly the text of ISO 15930-7 |
| X3 RGB to CMYK (M47) | PDF/X-4, convenience | open | — |
| X4 Comparison with the standard and a preflight program | claim of conformance | open | ISO 15930-7:2010; Acrobat Pro or pdfToolbox |
| A1 Read attachments of faulty files | ZUGFeRD, reading | open | — |
| A2 Associated files in PDF 1.7 | PDF/A-3 | open | — |
| A3 XMP extension schemas, prefix `fx` | PDF/A-3, ZUGFeRD | open | — |
| A4 PDF/A-3 and PDF/A-4f: writing and checking (first half of M48) | ZUGFeRD | open | A2, A3 |
| Z1 Reading invoices (M49) | ZUGFeRD | open | A1 |
| Z2 Writing invoices (M49) | ZUGFeRD | open | A4 |
| Z3 Checking invoices (M49) | ZUGFeRD | open | Z1, A4 |

Recommended order: A1, Z1 (useful alone, small), A2, A3, A4, Z2, Z3. X2 and X3 are independent of these.
PDF/A-4, 4e, PDF/UA-2 and the older levels are **not** needed for ZUGFeRD and come after it.

## Part 1: PDF/X-4

### What exists (do not build again)

`DocumentBuilder::pdf_x4`, `Document::check_pdfx` with `problems` and `unsettled`, the command `telchar pdfx`, the example
`pdfx4.pdf`, `tools/verify_pdfx.py`. Covered: identification, metadata, output intent, page boxes, colours where they
paint, spot colours, embedded fonts, graphics states, interaction, forbidden features. Of 16 files written by OpenPDF,
the 7 sound ones got no message and the 9 faulty ones all did.

### X2: checks that are missing

1. **Glyphs missing in embedded fonts:** for each code that is shown, the program shall have a glyph other than
   `.notdef`. `font_program` finds glyphs of codes. The same check is needed for PDF/A (A4), so write it once, outside of `pdfx`.
2. **Versions of ICC profiles:** `icc` reads the header. Which versions are permitted needs a source; until then
   a newer one is `unsettled`.
3. **Overprinting with ICC-based CMYK** (overprint mode 1): find it where it paints, like colours. `unsettled` until
   the standard is here.
4. **Print areas in viewer preferences** (`ViewArea`, `ViewClip`, `PrintArea`, `PrintClip`): same treatment.
5. **Entries newer than PDF 1.6:** only report what changes the printed result. A complete table belongs to M46.

Done when each has a positive and a negative test, and the 34 files of the local suites without messages stay so.

### X3: RGB to CMYK (M47)

- Input: an RGB colour or image, its profile (sRGB if none), the profile of the output intent, an intent, black point
  compensation. Output: DeviceCMYK values or samples.
- The conversions of M43 in `telchar-render` go to sRGB. Here the tables "from CIE" (`B2A0` to `B2A2`) are needed.
  Crate direction: `telchar-document` must not depend on `telchar-render`, so first decide, in an ADR, where the
  conversion lives.
- Images keep their soft mask and size. Already CMYK, gray and spot colours stay as they are.
- Never convert silently: the application calls it. `pdf_x4` continues to refuse RGB with a CMYK intent.
- Pure black text: offer an option that makes RGB black and grays to K only, because a profile gives four inks.

Done when compared with LittleCMS like M43, and a converted file has no messages from `check_pdfx`.

### Not needed for PDF/X-4

- PDF/X-1a, X-3, X-4p (external profile), X-5; X-6 stays without a date.
- Trapping, imposition, rasterizing, converting a finished foreign PDF to PDF/X-4.
- Shipping profiles of printing conditions: the application brings the one that its printer asks for.
- M44 and M45 (done): they show print files on the screen, but writing and checking do not depend on them.

## Part 2: the base for ZUGFeRD

### A1: read attachments of faulty files

`Document::attachments` uses `navigation::read_tree`, which returns an error for unsorted or duplicate keys. 12 of the 65
samples have them, and `telchar files` then shows nothing.

- Add a tolerant way to read a tree that returns the entries in file order together with the fault. Damaged
  structures (wrong types, cycles, depth) stay errors.
- Use it for `attachments` and collections. `Document::check` keeps reporting 7.9.6.
- Leave strict: number trees of structure and page labels, and `modification` (signatures).
- The same file can be in `AF` twice (all 65 samples). Compare object numbers of the file specifications.

Done when `telchar files` lists every attachment of all 65 samples and `check` still reports the 12.

### A2: associated files in PDF 1.7

`check_association` in `attachment.rs` demands PDF 2.0, which is right for plain PDF. PDF/A-3 permits `AF` and
`AFRelationship` in PDF 1.7. Permit them if the builder is in the PDF/A-3 mode (A4), not for PDF 1.7 in general. Look for
the same condition where `AFRelationship` is written.

### A3: XMP extension schemas

PDF/A-3 demands a description of every property outside of the predefined schemas.

- Add the prefixes `pdfaExtension` (`http://www.aiim.org/pdfa/ns/extension/`), `pdfaSchema`
  (`http://www.aiim.org/pdfa/ns/schema#`) and `pdfaProperty` (`http://www.aiim.org/pdfa/ns/property#`) to `PREFIXES` in
  `xmp.rs`. For these the prefix itself is prescribed. Add `fx` (Z2) too: unknown namespaces get `ns0`, `ns1` and so
  on, but ZUGFeRD demands the prefix `fx`.
- A type for a schema (name, namespace, prefix) and its properties (name, value type, category `internal` or `external`,
  description) that becomes a bag of structures with a sequence of properties. `XmpValue` can already express this.
- The check reports properties that are neither predefined nor described.

### A4: PDF/A-3 and PDF/A-4f

Follow the design of `pdfx`: a constructor of the builder, for example `DocumentBuilder::pdf_a(level, metadata, intent)`,
whose `finish` examines its own output with `Document::check_pdfa` and returns no file if there are problems. One
implementation of the rules for own and foreign files.

| | PDF/A-3 | PDF/A-4f |
|---|---|---|
| Based on | PDF 1.7 | PDF 2.0 |
| Identification | `pdfaid:part` 3, `conformance` B or U | `part` 4, `conformance` F, `rev` 2020 |
| Level to write | **U** (B plus Unicode for all text), since the writer always has ToUnicode; check B and U | F |
| `Info` dictionary | permitted; veraPDF does not compare it with XMP, our writer keeps both equal | only with `PieceInfo`, then only `ModDate` |
| Attached files | any type | at least one |

Rules to implement for both, in this order:

1. File structure: header, binary comment, `ID`, no encryption, no LZW, no external streams.
2. Output intent `GTS_PDFA1` with an embedded profile (`OutputIntent::srgb` exists); device colours only if it or a
   default colour space covers them.
3. Fonts: embedded, consistent widths, no `.notdef`, character maps (shared with X2).
4. Graphics: no transfer functions, only known blend modes, colour space for blending, limits for JPEG 2000,
   no `Alternates`, no `OPI`, no reference XObjects; interpolation off.
5. Annotations: permitted types, flags (print on; hidden, invisible and no view off), appearances present.
6. Forms: appearances, no `NeedAppearances`, no XFA.
7. Actions: no launching, sounds, movies, scripts and so on.
8. Metadata: XMP uncompressed, identification, extension schemas (A3, for PDF/A-3).
9. Attached files: media type, `F` and `UF`, `AFRelationship`, associated with the document or a part of it.
10. Layers: each configuration has a name of its own, `Order` contains all layers; no `AS` in PDF/A-3 (veraPDF has no
    such rule for PDF/A-4f).

**Source of the rules.** The texts of ISO 19005-3 and -4 are not here. veraPDF is: its program file contains its
rules as `org/verapdf/pdfa/validation/PDFA-3B.xml`, `PDFA-3U.xml` and `PDFA-4F.xml`, 146, 148 and 109 of them, ordered by
clause. They can be used like the sources in ADR 0033: to learn what is checked, without copying their wording. First
check their licence and record the decision in an ADR. Until the standards are here: no claim of conformance.

Done when, for 3B, 3U and 4F: veraPDF accepts an example with text, images, transparency, a link and an attached file;
for each of the ten groups an altered file is refused by both veraPDF and `check_pdfa`; all 65 samples have no
problems; our checker and veraPDF are compared on all files in `examples/output`, with each difference explained.

## Part 3: ZUGFeRD / Factur-X (M49)

Source: ZUGFeRD 2.6.0 = Factur-X 1.10.0, `spec/zugferd/`, text in `spec/text/ZUGFeRD_2.6.0_EN.txt`. Relevant are chapters
5.3.1, 6 and 7.7 and the rules `BR-HYBRID-*` at the end. Everything about the content of the XML can be skipped.

### What the file looks like

| Profile | `fx:ConformanceLevel` | File name | `AFRelationship` | `fx:Version` |
|---|---|---|---|---|
| MINIMUM | `MINIMUM` | `factur-x.xml` | `Data` | `1.0` |
| BASIC WL | `BASIC WL` | `factur-x.xml` | `Data` | `1.0` |
| BASIC | `BASIC` | `factur-x.xml` | `Alternative` | `1.0` |
| EN 16931 | `EN 16931` | `factur-x.xml` | `Alternative` | `1.0` |
| EXTENDED | `EXTENDED` | `factur-x.xml` | `Alternative` | `1.0` |
| XRECHNUNG | `XRECHNUNG` | `xrechnung.xml` | `Alternative` | that of XRechnung, now `3.0` |

- Germany permits only `Alternative` for BASIC and above; France also `Source` and `Data`. Default `Alternative`, can be
  changed for these profiles except XRECHNUNG.
- The file is embedded with media type `text/xml` (or `application/xml`) and `Params` with `ModDate`, listed in
  `EmbeddedFiles`, and in `AF` of the catalog, once. `F` and `UF` are the file name of the table.
- XMP: namespace `urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#` (with `#`), prefix `fx`, properties `DocumentType`
  (always `INVOICE`), `DocumentFileName` (equal to `F`), `Version`, `ConformanceLevel`, and the extension schema named
  `Factur-X PDFA Extension Schema` with these four, all `Text` and `external`. The hybrid rules name the extension schema
  without an exception, so write it into PDF/A-4f too.
- The numbers 2.6 and 1.10 of the release are **not** written anywhere.
- Further attachments: PDF, TXT, GIF, TIFF, JPG, CSV, XML, JSON, XLS, XLSX, ODS with the right media type. Other
  representations of the invoice are named `factur-xubl.xml` and `factur-xedifact.edi`.

### Z1: reading

For example `Document::invoice() -> Result<Option<Invoice>>` with the XML as bytes, file name, profile, version,
relationship, and the diagnostics of Z3.

1. Read the four properties; take the attachment with the name in `DocumentFileName`.
2. Without metadata: look for `factur-x.xml`, then `xrechnung.xml`, in `AF` and `EmbeddedFiles`, and report the missing
   metadata.
3. For old files also accept the namespace of ZUGFeRD 2.0 (chapter 6.3.2) and `zugferd-invoice.xml`.
4. Two different primary files: an error that names both, never a guess. The same object twice is one file.
5. Limit the size of the decoded XML as for other streams.

CLI: `telchar invoice <file.pdf> [--output <file.xml>]`.

### Z2: writing

For example `DocumentBuilder::set_invoice(&Invoice)` in a document in the mode PDF/A-3 or PDF/A-4f; an error in any other
document. The application gives the XML, the profile and the modification date. The method adds the file, the association, the
metadata and the schema. Called twice: an error.

Example `invoice.pdf`: a one-page invoice with embedded fonts and real text, built with the public API, and an XML of our
own for the profile EN 16931. Do not copy a sample into the repository: the terms of use were not examined.

### Z3: checking

`Document::check_invoice`, also used by `finish`. Errors: not PDF/A-3 or 4f by its own metadata, wrong namespace or
prefix, unknown value of type, profile or file name, name different from `F`, not exactly one primary file, file
missing in `AF` or `EmbeddedFiles`, relationship not permitted for the profile. Warnings: `Version` other than in the
table, profile of the metadata different from that in the XML, other formats of attachments.

The profile in the XML is the text of `GuidelineSpecifiedDocumentContextParameter/ID`; the reader in `xml` suffices:

| Text | Profile |
|---|---|
| `urn:factur-x.eu:1p0:minimum` | MINIMUM |
| `urn:factur-x.eu:1p0:basicwl` | BASIC WL |
| `urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:basic` | BASIC |
| `urn:cen.eu:en16931:2017` | EN 16931 |
| `urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended` | EXTENDED |
| `urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_` and a version | XRECHNUNG |

Document in the API that MINIMUM and BASIC WL are no electronic invoices under German VAT law.

### Tests and completion

- Unit tests: each profile, each error of Z3 by an altered file, XML with a byte order mark, a missing date.
- `tools/verify_invoice.py`: veraPDF for PDF/A; pypdf extracts the XML and it has the same bytes; the metadata are compared
  with the table; with `spec/`, all 65 samples are read and their XML equals what pypdf extracts.
- The XML of our example is checked with the XSD and the Schematron of its profile in `spec/zugferd/Schema/`.
- A free validator for the whole file, such as Mustang (Java). Downloading it needs the permission of the user.
- CONFORMANCE.md, ROADMAP.md, CHANGELOG.md, AGENTS.md ("Where things are"), and an ADR for PDF/A and invoices.

### Not needed for ZUGFeRD

- Making the XML from invoice data, an XML schema or Schematron validator in Rust, checking sums, taxes or code lists.
  This belongs to the application or to a crate above Telchar.
- Making the visible invoice from the XML; tables and page layout (a layout library).
- Plain XRechnung without a PDF, Order-X, UBL, EDIFACT beyond attaching files.
- ZUGFeRD 1.0, sending invoices (Peppol, portals), signatures, the ZUGFeRD logo (it has rules of its own).
- PDF/A-1, PDF/A-2, level A and PDF/UA, RGB to CMYK, and everything of M44 and M45 (both done since).
- Files that are PDF/X-4 and ZUGFeRD at once: attached files are `unsettled` in PDF/X-4.
