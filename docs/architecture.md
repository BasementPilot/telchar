# Architecture

## Overview

```mermaid
flowchart TD
    A[Application or layout library] --> D[Telchar]
    D --> F[Native Font Engine]
    D --> G[Graphics Engine]
    D --> I[Image Engine]
    D --> W[PDF Writer]
    W --> PDF[PDF 2.0]
```

Telchar is an independent library (ADR 0001). It contains its own font,
graphics and image engines and produces complete PDFs without any third-party
crate or other project. Breaking lines and pages is left to the application
or to a layout library on top.

## Crates

```
telchar-syntax       7.2, 7.3   objects, lexer, parser, serializer, Error
      ^
telchar-crypto       7.6, 12.8  SHA-2, SHA-3, AES (CBC, GCM, key wrap), RC4,
      ^                         MD5, RSA, ECDSA, EdDSA, SASLprep, random
                                numbers; no dependencies
telchar-pki          12.8.3,    ASN.1, X.509, CRL, OCSP, CMS, time-stamps,
      ^              12.8.4     MAC tokens; uses only telchar-crypto
telchar-file         7.5, 7.6,  header, xref table, trailer, PdfFile reader,
      ^              14.4       FileWriter, IncrementalUpdate, encryption,
                                byte ranges and MACs, linearization (Annex F),
                                check_file, repair of damaged files
telchar-filters      7.4        ASCIIHex, ASCII85, LZW, Flate, RunLength,
      ^                         predictors, pipelines, DecodeLimits, Brotli
telchar-fonts        9          TrueType, CFF and Type 1 fonts, metrics, shaping,
      ^                         permissions, subsetting
telchar-images       8.9        PNG, GIF, BMP, TIFF, WebP, JPEG inspection, samples
      ^
telchar-barcodes     8.5        QR codes, Data Matrix, PDF417, Aztec, barcodes:
      ^                         modules, outlines; contents of payment codes
      ^
telchar-document     7.7, 7.8,  catalog, page tree (balanced), inheritance,
      ^              8, 12.3,   resources, ContentBuilder, content parser,
                     14.6-14.9  navigation, structure tree, WTPDF checks,
                                PDF/X-4, PDF/A, PDF/UA, invoices,
                                assembling pages, text with positions,
                     7.10, 11   colour spaces, ICC, functions, shadings,
                                patterns, transparency groups, soft masks,
                     12.8       signing, verification, change analysis
                     7.11, 8.11 attached files, layers
telchar-render       8-11       pictures of pages: interpreter of content,
      ^                         scan conversion, colours, PNG
telchar              facade     re-exports
      ^
telchar-cli          binary     info / check / wtpdf / pdfx / tags / pages /
                                objects / files / layers / render /
                                signatures
```

`telchar-fonts` (clause 9) depends only on `telchar-syntax` for errors and
on `telchar-filters` for unpacking web fonts, and is usable without PDF; `telchar-document` turns its subsets into Type 0 /
CIDFontType2 fonts. `telchar-images` supplies samples;
`telchar-document` writes them as image XObjects in any colour space.

## Design principles

- **Types enforce the standard where possible.** A stream can only be the
  body of an indirect object (7.3.8.1), so `Object` has no stream variant.
  Dictionaries treat a null value as an absent key (7.3.7).
- **Strict parsing, separate diagnostics.** Parsers reject input that is
  ambiguous or unreadable. Requirements whose violation does not prevent
  reading are reported by `check_file` / `Document::check` as `Diagnostic`s
  naming the clause.
- **Every error names its clause.** `ErrorKind::clause()`; unimplemented
  features raise `ErrorKind::Unsupported(clause)`.
- **No recursion on untrusted depth.** Object parsing, serialization and page
  tree traversal are iterative with explicit limits.
- **Deterministic output.** Same input, same bytes, including the file
  identifier (MD5 of the content plus optional caller entropy). Encrypted
  files are the exception, unless the caller supplies the random numbers.
- **Low-level, composable API.** `DocumentBuilder` accepts finished content
  streams and resources; layout libraries can build on it.

## Reading pipeline

`PdfFile::parse`: locate `%PDF-` (offsets are relative to it), read
`startxref`, follow `Prev` through every section (cycle-checked), merge
entries newest-first and unlock encrypted files with the password.
Cross-reference streams and hybrid `XRefStm` sections are decoded with the
filters crate. Objects are parsed lazily by `get`, with indirect stream
lengths resolved through the cross-reference table; compressed objects are
read from cached, decoded object streams. Strings and stream data are
decrypted on the way out of `get`.

## Writing pipeline

`FileWriter`: header + binary comment, objects in number order, one
cross-reference section covering 0..=max, trailer with `Size`, `Root`, `ID`.
For a linearized file the same objects are planned (`linearize`), renumbered
and assembled with hint tables (`linearized`, `hints`; ADR 0008). For a
hybrid-reference file, `hybrid` decides which objects old readers do not see
(ADR 0030).
`IncrementalUpdate`: appends changed objects, a section with entry 0, changed
and relinked free entries (as in Annex H.7), and a trailer with `Prev`.
