# Telchar

*Born in Franconia. Forged in Rust.*

[![CI](https://github.com/BasementPilot/telchar/actions/workflows/ci.yml/badge.svg)](https://github.com/BasementPilot/telchar/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/telchar.svg)](https://crates.io/crates/telchar)
[![docs.rs](https://img.shields.io/docsrs/telchar)](https://docs.rs/telchar)
![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-blue)
![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue)

A zero-dependency PDF 2.0 engine (ISO 32000-2) in pure, safe Rust.

Telchar writes, reads, changes, signs, checks and renders PDF files, also as
PDF/A, PDF/UA, PDF/X and ZUGFeRD, as a library and on the command line. Fonts,
compression, images and cryptography are part of it: there are **no third-party
dependencies**.

> **Status:** 0.4. Telchar is new and not widely used, its cryptography has not
> been audited, and its API can still change. What cannot be done fails with a
> clear error instead of a wrong result. [CONFORMANCE.md](CONFORMANCE.md) says
> clause by clause what is done and what is not; Telchar does **not** claim
> conformance.

## What it does

| Area | |
|---|---|
| Writing | Text in TrueType, OpenType, variable and web fonts as subsets, also Arabic, Hindi, Thai, Khmer and other scripts with rules of their own, emoji in colour, vector graphics, images, also SVG, soft shadows and other effects, QR codes and barcodes, codes for payments, colour management, transparency, forms, annotations, attachments, layers |
| Accessibility | Tagged PDF, checks for PDF/UA-1, PDF/UA-2 and Well-Tagged PDF |
| Archiving and invoices | PDF/A-2, PDF/A-3 and PDF/A-4, also from existing files, ZUGFeRD and Factur-X |
| Print | PDF/X-4, CMYK, spot colours, overprinting, output intents |
| Reading | Text with positions, metadata, structure, forms, repair of damaged files |
| Changing | Merging, splitting, making smaller, page numbers and watermarks, filling in forms, annotating, exchanging form data (FDF, XFDF), redacting |
| Security | AES-256, signatures with time-stamps and long-term validation |
| Drawing | Pages as pictures, proofs and plates, what is different between two files |

## Installation

The library:

```text
cargo add telchar
```

The program, from source or as a file from the
[releases](https://github.com/BasementPilot/telchar/releases):

```text
cargo install telchar-cli
```

Rust 1.88 or later is needed. Telchar also compiles for `wasm32-unknown-unknown`.

## Is it for you?

Telchar fits if you need control over what is in a PDF file, in Rust or
WebAssembly, without libraries in C, or if files come from others. Something
else is the better choice if

- you want to turn HTML or Markdown into PDF: Telchar places what it is told to
  place, and leaves breaking lines and pages to the application;
- you need a library that has been in production for years, or cryptography that
  was audited;
- you need OCR.

## A first file

```rust,no_run
use telchar::document::{DocumentBuilder, PageBuilder, Rect, mm};

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(std::fs::read("font.ttf")?)?;
    let mut page = PageBuilder::new(Rect::a4());
    // Coordinates are points (1/72 inch) from the lower left corner.
    page.draw_text(&mut doc, font, 24.0, mm(25.0), mm(260.0), "Hello, PDF 2.0")?;
    doc.add_page(page)?;
    std::fs::write("hello.pdf", doc.finish()?)?;
    Ok(())
}
```

Reading the text of a file, and drawing its first page:

```rust,no_run
use telchar::document::Document;
use telchar::render::{RenderOptions, render_page};

fn main() -> telchar::Result<()> {
    let bytes = std::fs::read("file.pdf")?;
    let doc = Document::open(&bytes)?;
    let pages = doc.pages()?;
    for page in &pages {
        println!("{}", doc.page_text(page)?.text());
    }
    std::fs::write("page.png", render_page(&doc, &pages[0], &RenderOptions::default())?.to_png()?)?;
    Ok(())
}
```

More: the [guide](https://docs.rs/telchar/latest/telchar/guide/), and
[examples](crates/telchar/examples) for each area. One of them,
[letter.rs](crates/telchar/examples/letter.rs), makes an accessible letter with
an invoice over several pages. Run it with `cargo run -p telchar --example letter`.

## Command line

```text
telchar info file.pdf
telchar text file.pdf
telchar check file.pdf
telchar pdfa file.pdf
telchar render file.pdf --page 2 --dpi 150 --output page.png
telchar fill form.pdf "Name=Mia Muster" --output filled.pdf
telchar assemble a.pdf=1-3 b.pdf --output merged.pdf
telchar sign contract.pdf --key my-key.p12 --output signed.pdf
telchar stamp file.pdf --font Inter.ttf --text "{page} / {pages}" --output numbered.pdf
telchar signatures signed.pdf --trust certificates.pem
telchar repair damaged.pdf --output repaired.pdf
```

`telchar --help` lists all commands, `telchar help <command>` explains one. Exit
codes: 0 if all is well, 1 if problems were found, 2 for errors.

## Workspace

| Crate | Purpose |
|---|---|
| `telchar` | All parts in one crate, with the guide |
| `telchar-cli` | The `telchar` program |
| `telchar-document` | Documents, pages, text, graphics, forms, tags, signatures, checks |
| `telchar-render` | Pictures of pages |
| `telchar-fonts` | Font engine: parsing, metrics, shaping, subsetting |
| `telchar-images` | PNG, JPEG, WebP, TIFF, GIF and BMP |
| `telchar-barcodes` | QR codes, Data Matrix, PDF417, Aztec, GS1 DataBar and barcodes |
| `telchar-filters` | Compression and image filters |
| `telchar-file` | File structure, encryption, linearization, repair |
| `telchar-syntax` | Objects, lexer, parser, serializer |
| `telchar-pki` | Certificates, CMS, time-stamps |
| `telchar-crypto` | Hash functions, AES, RSA, elliptic curves |

[How it is built](docs/architecture.md) and [why](docs/decisions).

## Contributing

Contributions are welcome: [CONTRIBUTING.md](CONTRIBUTING.md). Vulnerabilities:
[SECURITY.md](SECURITY.md). Changes: [CHANGELOG.md](CHANGELOG.md). Plans:
[ROADMAP.md](ROADMAP.md).

## Name

Telchar takes its name from the legendary master smith of Nogrod in
J.R.R. Tolkien's legendarium, reflecting precision, craftsmanship and the
careful construction of complex documents. The project comes from Middle
Franconia.

## License

Telchar is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Some files are generated from data of Unicode, Inc., Adobe and others,
whose notices are in [THIRD-PARTY.md](THIRD-PARTY.md).

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
