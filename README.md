# Telchar

A zero-dependency PDF processing engine written in pure Rust, targeting
ISO 32000-2 (PDF 2.0).

**Born in Franconia. Forged in Rust.**

Telchar writes, reads, checks, changes, signs and draws PDF files, without
third-party crates and without `unsafe` code.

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
- [Guide](crates/telchar/src/guide.md): how to do common tasks
- The documentation of the API with the guide: `cargo doc -p telchar --open`
- The program: `cargo run -p telchar-cli -- --help` lists its commands, such as
  `check`, `text`, `render`, `assemble` and `repair`
- [How it is built](docs/architecture.md) and [why](docs/decisions)

Rust 1.88 or later is needed.

## Taking part

[CONTRIBUTING.md](CONTRIBUTING.md) says how to build, test and change Telchar,
and [SECURITY.md](SECURITY.md) how to report a vulnerability. Changes are
listed in [CHANGELOG.md](CHANGELOG.md), plans in [ROADMAP.md](ROADMAP.md).

## The name

Telchar takes its name from the legendary master smith of Nogrod in
J.R.R. Tolkien's legendarium, reflecting precision, craftsmanship and the
careful construction of complex documents. The project comes from Middle
Franconia.
