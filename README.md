# Telchar

A PDF 2.0 library (ISO 32000-2:2020 with errata) in pure Rust, without
third-party dependencies and without `unsafe` code. It writes, reads, checks,
changes, signs and draws PDF files.

It is not released yet, and its API can still change. What is done, and what
is not, is stated clause by clause in [CONFORMANCE.md](CONFORMANCE.md).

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

Telchar places what it is told to place: it measures text and justifies
lines, but breaking paragraphs into lines and pages is the work of the
application or of a layout library. The example
[letter.rs](crates/telchar/examples/letter.rs) shows how an application does
that, for an accessible letter with an invoice over several pages.

## More

- [Examples](crates/telchar/examples), one for each area; run one with
  `cargo run -p telchar --example letter`. They write to `examples/output/`.
- The documentation of the API: `cargo doc --workspace --no-deps --open`
- The program: `cargo run -p telchar-cli -- check file.pdf`
- [How it is built](docs/architecture.md) and [why](docs/decisions)

Rust 1.88 or later is needed.
