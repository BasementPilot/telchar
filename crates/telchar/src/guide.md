A guide through the tasks that Telchar can do for an application.

Every program here is compiled with the tests of the library. Longer ones are
in the folder `crates/telchar/examples` of the repository, one for each area.

- [How a document is made](#how-a-document-is-made)
- [Text](#text)
- [Drawing and images](#drawing-and-images)
- [Shadows and glow](#shadows-and-glow)
- [Barcodes](#barcodes)
- [Title, language and other metadata](#title-language-and-other-metadata)
- [Accessible files](#accessible-files)
- [Reading files](#reading-files)
- [Merging, splitting and reordering](#merging-splitting-and-reordering)
- [Smaller files](#smaller-files)
- [Comparing files](#comparing-files)
- [Forms](#forms)
- [Encryption](#encryption)
- [Signatures](#signatures)
- [Pictures of pages](#pictures-of-pages)
- [Checking files](#checking-files)
- [Errors](#errors)
- [Files from strangers](#files-from-strangers)
- [Speed, threads and browsers](#speed-threads-and-browsers)

# How a document is made

A [`DocumentBuilder`](crate::document::DocumentBuilder) holds what belongs to
the whole document, such as fonts and images. A
[`PageBuilder`](crate::document::PageBuilder) holds one page. Pages are added
in their order, and `finish` returns the bytes of the file. Telchar never
opens files itself.

Positions and lengths are points: 1/72 inch, counted from the **lower left**
corner of the page, so `y` grows upwards. [`mm`](crate::document::mm) converts
millimetres.

```
use telchar::document::{DocumentBuilder, FillRule, PageBuilder, Rect, mm};

let mut doc = DocumentBuilder::new();
for shade in [0.2, 0.5, 0.8] {
    let mut page = PageBuilder::new(Rect::a4());
    page.content().fill_rgb(shade, 0.3, 0.3).rect(mm(20.0), mm(20.0), mm(50.0), mm(30.0)).fill(FillRule::NonZero);
    doc.add_page(page)?;
}
let pdf: Vec<u8> = doc.finish()?;
# assert_eq!(telchar::document::Document::open(&pdf)?.pages()?.len(), 3);
# Ok::<(), telchar::Error>(())
```

The same calls give the same bytes, which helps tests. Only encrypted files
contain random numbers.

# Text

Fonts are added as the bytes of a TrueType or OpenType file. The PDF file
contains only the glyphs that it shows. Check that the licence of a font
permits embedding; a font that forbids it in its own data is an error.

`draw_text` writes one line with its baseline at the position, and returns how
wide it is. `measure` gives the width beforehand, for example to align text
on the right:

```no_run
use telchar::document::{DocumentBuilder, PageBuilder, Rect};

# fn main() -> telchar::Result<()> {
let mut doc = DocumentBuilder::new();
let font = doc.add_font(std::fs::read("font.ttf")?)?;
let mut page = PageBuilder::new(Rect::a4());

page.content().fill_rgb(0.1, 0.1, 0.1);
page.draw_text(&mut doc, font, 12.0, 70.0, 700.0, "Grüße aus Franken")?;

let price = "1.234,56 €";
let width = doc.measure(font, price, 12.0)?;
page.draw_text(&mut doc, font, 12.0, 525.0 - width, 700.0, price)?;
# doc.add_page(page)?;
# Ok(())
# }
```

Breaking text into lines and pages is the work of the application, or of a
layout library on top of Telchar. For simple paragraphs a few lines are enough:

```no_run
use telchar::document::{DocumentBuilder, FontId};

/// Breaks text between words, so that no line is wider than `width`.
fn break_lines(
    doc: &DocumentBuilder,
    font: FontId,
    size: f64,
    width: f64,
    text: &str,
) -> telchar::Result<Vec<String>> {
    let (mut lines, mut line) = (Vec::new(), String::new());
    for word in text.split_whitespace() {
        let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if !line.is_empty() && doc.measure(font, &longer, size)? > width {
            lines.push(std::mem::replace(&mut line, word.to_owned()));
        } else {
            line = longer;
        }
    }
    lines.push(line);
    Ok(lines)
}
```

The example `letter.rs` also justifies lines, hyphenates words and continues a
table on further pages. Scripts with rules of their own, such as Arabic,
Devanagari and Khmer, and letters with accents that the font has to place are
shown correctly by `draw_text`, too. Ligatures, small capitals and other features
need [`shape_with`](crate::document::DocumentBuilder::shape_with), which also
tells the places of the glyphs. For an editor that has to know which glyph belongs
to which part of the text, there is
[`ShapedRun::left_to_right`](crate::fonts::ShapedRun::left_to_right):

```rust
use telchar::document::{DocumentBuilder, PageBuilder, Rect};
use telchar::fonts::Shaping;

# fn main() -> telchar::Result<()> {
# let program = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
let mut doc = DocumentBuilder::new();
let font = doc.add_font(&program[..])?;
let mut page = PageBuilder::new(Rect::a4());
// The font has no letter q with a dot below, but it says where the dot belongs.
let text = doc.shape_with(font, "q\u{323}", &Shaping::default())?;
page.draw_shaped_text(&mut doc, font, 24.0, 72.0, 700.0, &text)?;
# Ok(())
# }
```

# Emoji

With a font that has them, emoji are drawn in colour. The other letters of the
text have the colour that is set:

```rust
use telchar::document::{DocumentBuilder, PageBuilder, Rect};

# fn main() -> telchar::Result<()> {
# let program = include_bytes!("../../../tests/fixtures/fonts/TelcharTestColor.ttf");
let mut doc = DocumentBuilder::new();
let font = doc.add_font(&program[..])?;
let mut page = PageBuilder::new(Rect::a4());
page.draw_text(&mut doc, font, 24.0, 72.0, 700.0, "a \u{1F600}")?;
// In the colour of the text, if the font has outlines for that.
doc.set_color_glyphs(font, false)?;
page.draw_text(&mut doc, font, 24.0, 72.0, 650.0, "a \u{1F600}")?;
# Ok(())
# }
```

Each emoji is in the file once, however often it is shown. A font that is made
of pictures or of many gradients can still make a file large;
[`Document::optimize`](crate::document::Document::optimize) reduces it.

In form fields, emoji have colours if they are among the characters that are
given to [`add_field_font_with`](crate::document::DocumentBuilder::add_field_font_with).
Other programs that fill in the form show their outlines.

# Text of both directions

Text with Arabic or Hebrew and also Latin letters or numbers consists of runs.
Their order depends on the whole paragraph, so `draw_text` refuses such text, and
[`bidi`](crate::fonts::bidi) tells the order for each line. Form fields do this
themselves:

```
use telchar::fonts::bidi::{Directions, runs};

let line = "PDF, אבג 123";
let order: Vec<&str> = runs(line, &Directions::new(line).levels()).into_iter().map(|run| &line[run.text]).collect();
// From left to right: shape each run with `shape_with`, and draw it after the
// one before.
assert_eq!(order, ["PDF, ", "123", "אבג "]);
```

# Drawing and images

[`PageBuilder::content`](crate::document::PageBuilder::content) gives the
operators of PDF for paths, colours and the graphics state. `save` and
`restore` limit how far a change reaches.

PNG, JPEG, JPEG 2000, JBIG2, WebP, TIFF, GIF and BMP files are read by
[`ImageSource`](crate::document::ImageSource). An image is added once and can
then be drawn any number of times:

```no_run
use telchar::document::{DocumentBuilder, ImageSource, PageBuilder, Rect};

# fn main() -> telchar::Result<()> {
let mut doc = DocumentBuilder::new();
let image = doc.add_image(&ImageSource::from_bytes(&std::fs::read("logo.png")?)?)?;
let mut page = PageBuilder::new(Rect::a4());
// Position, width and height in points.
page.draw_image(image, 70.0, 750.0, 120.0, 40.0);
# doc.add_page(page)?;
# Ok(())
# }
```

TIFF files can have many pages and say how large they are:

```no_run
use telchar::document::{DocumentBuilder, ImageSource, PageBuilder, Rect, TiffFile};

# fn main() -> telchar::Result<()> {
let mut doc = DocumentBuilder::new();
let data = std::fs::read("scan.tif")?;
let file = TiffFile::parse(&data)?;
for number in 0..file.page_count() {
    let image = ImageSource::tiff_page(&file, number)?;
    let (x, y) = file.resolution(number).unwrap_or((300.0, 300.0));
    let (width, height) = (f64::from(image.size().0) * 72.0 / x, f64::from(image.size().1) * 72.0 / y);
    let image = doc.add_image(&image)?;
    let mut page = PageBuilder::new(Rect::from_size(width, height));
    page.draw_image(image, 0.0, 0.0, width, height);
    doc.add_page(page)?;
}
std::fs::write("scan.pdf", doc.finish()?)?;
# Ok(())
# }
```

SVG images stay paths and text. Give them fonts if they have text
(`SvgImage::font` and `default_font`):

```
use telchar::document::{DocumentBuilder, PageBuilder, Rect, SvgImage};

let logo = SvgImage::parse(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 20">
    <circle cx="10" cy="10" r="9" fill="teal"/>
</svg>"#)?;
let mut doc = DocumentBuilder::new();
let id = doc.add_svg(&logo)?;
let mut page = PageBuilder::new(Rect::a4());
let (width, height) = logo.size();
page.draw_image(id, 72.0, 700.0, 200.0, 200.0 * height / width);
# doc.add_page(page)?;
# Ok::<(), telchar::Error>(())
```

# Shadows and glow

PDF has no soft shadows. Telchar calculates them as pictures, and draws what
throws them as text or paths. The shadow comes first:

```
use telchar::document::{DeviceColor, DocumentBuilder, FillRule, PageBuilder, Rect, Shadow, Silhouette};

let mut doc = DocumentBuilder::new();
let mut page = PageBuilder::new(Rect::a4());
let mut card = Silhouette::new();
card.rectangle(Rect::new(72.0, 600.0, 272.0, 700.0));
// 2 points to the right, 3 down, and 8 points soft.
let shadow = doc.add_shadow(&card, &Shadow::new((2.0, -3.0), 8.0).with_opacity(0.4))?;
page.draw_soft_image(shadow.as_ref());
page.content().fill_rgb(1.0, 1.0, 1.0).rect(72.0, 600.0, 200.0, 100.0).fill(FillRule::NonZero);
// Light on all sides.
let glow = doc.add_shadow(&card, &Shadow::glow(DeviceColor::Rgb(1.0, 0.8, 0.2), 10.0))?;
# let _ = glow;
# doc.add_page(page)?;
# Ok::<(), telchar::Error>(())
```

The example `shadows.rs` has shadows of text and pictures, inner shadows and
soft edges.

# Effects of text and pictures

Text with an outline, filled with a gradient or a picture, along a curve, or
invisible stays text that can be selected and searched:

```
use telchar::document::{
    CurvedPath, DeviceColor, DocumentBuilder, PageBuilder, Rect, TextLook, TextOutline, TextPaint,
};

# let program = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
let mut doc = DocumentBuilder::new();
let font = doc.add_font(&program[..])?;
let mut page = PageBuilder::new(Rect::a4());
let title = doc.shape(font, "Hollow")?;
let look = TextLook::outlined(TextOutline::new(1.0, DeviceColor::Rgb(0.6, 0.1, 0.1)));
page.draw_text_with_look(&mut doc, font, 40.0, 72.0, 760.0, &title, &look)?;
// A picture fills the glyphs: it is repeated from this area on.
# let picture = telchar::document::ImageSource::Raw(telchar::images::Image::new(1, 1, telchar::images::ColorSpace::Gray, 8, vec![90])?);
let picture = doc.add_image(&picture)?;
let pattern = doc.add_picture_pattern(picture, Rect::new(72.0, 680.0, 172.0, 780.0))?;
let look = TextLook::filled(TextPaint::Pattern(pattern));
page.draw_text_with_look(&mut doc, font, 40.0, 72.0, 700.0, &title, &look)?;
let arc = CurvedPath::new((72.0, 500.0)).curve_to((150.0, 600.0), (350.0, 600.0), (430.0, 500.0));
let text = doc.shape(font, "Along a curve")?;
page.draw_text_on_path(&mut doc, font, 20.0, &arc, 30.0, &text)?;
# doc.add_page(page)?;
# Ok::<(), telchar::Error>(())
```

- A gradient is a pattern from `add_shading_pattern`. Patterns lie in the space
  of the page, not of the text: place them where the text is.
- `TextLook::invisible` is for the text that recognition of characters puts over
  a scanned page.
- [`add_bevel`](crate::document::DocumentBuilder::add_bevel) makes light and
  shade along the edges inside shapes, text and pictures, which look raised. Draw
  them after the shapes.
- [`ImageSource::grayscale`](crate::document::ImageSource::grayscale),
  `duotone` and `adjusted` give pictures in grey, in two colours, or with other
  brightness, contrast and saturation, as the filters of CSS.

The example `effects.rs` has all of them.

Spot colours, ICC profiles, gradients, patterns and transparency are in the
examples `color.rs` and `graphics.rs`, printing with CMYK in `pdfx4.rs`.

# Barcodes

QR codes, Data Matrix, PDF417 and Aztec codes and bars are drawn as areas, sharp in any size, in
the current fill colour:

```
use telchar::barcodes::{Barcode, QrOptions};
use telchar::document::{DocumentBuilder, PageBuilder, Rect, mm};

let mut doc = DocumentBuilder::new();
let mut page = PageBuilder::new(Rect::a4());
let code = Barcode::qr_code("https://example.org/", &QrOptions::default())?;
page.content().draw_barcode(&code, mm(20.0), mm(20.0), mm(25.0), mm(25.0));
// 31.35 mm is the usual width of an EAN-13 code. The check digit is added.
let code = Barcode::ean_13("400638133393")?;
page.content().draw_barcode(&code, mm(60.0), mm(20.0), mm(31.35), mm(22.85));
assert_eq!(code.text(), "4006381333931");
# doc.add_page(page)?;
# Ok::<(), telchar::Error>(())
```

- Leave the quiet zone around a code empty
  ([`Barcode::quiet_zone`](crate::barcodes::Barcode::quiet_zone), in modules),
  or readers may not find it. Dark on light is what all readers can read.
- The level of a QR code says how much may be damaged. A logo in the middle
  covers some of it: set `logo_percent` (20 to 25, with `QrLevel::High`), draw
  the code, then the logo into the middle of it.
  [`Barcode::logo_space`](crate::barcodes::Barcode::logo_space) is the side of
  the free square in modules. Telchar keeps half of the correction as a reserve.
- Any dark colour on a light background works, also a pattern with a gradient.
  Light codes on a dark background, and yellow, orange or pastel colours are not
  read by all programs; red bars are invisible to scanners with red light.
  [`Barcode::split_finders`](crate::barcodes::Barcode::split_finders) is for
  corners in another colour. Try designs with several phones.
- A module of a QR code should be about 0.4 mm or more on paper. Longer texts and
  higher levels of error correction need more modules.
- The text below the bars is yours to draw: `text` has it, with its check digit.
- In accessible files, a code is a `Figure` with an alternative text that says
  what is in it.
- Micro QR codes are for little space and short texts. GS1 data goes into
  `gs1_qr_code`, `gs1_data_matrix`, `gs1_128` and `gs1_databar_expanded`, and
  [`gs1_digital_link`](crate::barcodes::gs1_digital_link) makes a web address of
  it for an ordinary QR code, which phones open. GS1 DataBar is the small code on
  fruit and coupons.
- For SEPA transfers (GiroCode), use
  [`CreditTransfer`](crate::barcodes::CreditTransfer), for Swiss QR-bills
  [`SwissPayment`](crate::barcodes::SwissPayment) with
  [`draw_swiss_payment`](crate::document::PageBuilder::draw_swiss_payment). They check
  account numbers, references and amounts. Other contents, such as those for
  parcels, are yours, and nobody checks them.

The example `barcodes.rs` has all kinds, among them a bank transfer and QR codes
in colours with a logo, and `swiss_bill.rs` a Swiss QR-bill.

# Title, language and other metadata

```
use telchar::document::{Document, DocumentBuilder, Metadata, PageBuilder, Rect};

let mut doc = DocumentBuilder::new();
doc.set_metadata(&Metadata {
    title: Some("Annual report".into()),
    authors: vec!["Example GmbH".into()],
    language: Some("en-GB".into()),
    ..Metadata::default()
})?;
doc.add_page(PageBuilder::new(Rect::a4()))?;
let pdf = doc.finish()?;

assert!(Document::open(&pdf)?.metadata_xml()?.is_some());
# Ok::<(), telchar::Error>(())
```

Telchar adds no dates of its own: set `created` and `modified` if the file
shall have them.

# Accessible files

A tagged file says what its content is: headings, paragraphs, tables and the
order of reading. Screen readers need that, and so do PDF/UA and many laws.
Make an element, then draw its content with `with_tag`:

```no_run
use telchar::document::{DocumentBuilder, PageBuilder, Rect, StandardType};

# fn main() -> telchar::Result<()> {
# let mut doc = DocumentBuilder::new();
# let font = doc.add_font(std::fs::read("font.ttf")?)?;
# let mut page = PageBuilder::new(Rect::a4());
let root = doc.add_element(None, StandardType::Document)?;
let heading = doc.add_element(Some(root), StandardType::Heading(1))?;
page.with_tag(&mut doc, heading, |page, doc| page.draw_text(doc, font, 18.0, 70.0, 750.0, "Results"))?;
# doc.add_page(page)?;
# Ok(())
# }
```

The example `tagged.rs` has lists, tables, figures and footnotes.

Start with `DocumentBuilder::pdf_ua1` or `pdf_ua2` if the file shall follow
PDF/UA. Part 1 is the one that most laws and checking programs name; part 2 is
for PDF 2.0. `finish` then returns an error if a rule is broken that a program
can check. For an archive, start with `pdf_a` and add `follow_pdf_ua1` (PDF/A-3)
or `follow_pdf_ua2` (PDF/A-4), as the example `archive.rs` does.

# Reading files

[`Document`](crate::document::Document) borrows the bytes of the file. Objects
are read when they are needed.

```no_run
use telchar::document::Document;

# fn main() -> telchar::Result<()> {
let bytes = std::fs::read("file.pdf")?;
let doc = Document::open(&bytes)?;
for (number, page) in doc.pages()?.iter().enumerate() {
    let text = doc.page_text(page)?;
    println!("page {}: {}", number + 1, text.text());
}
for (name, _file) in doc.attachments()? {
    println!("attached: {name}");
}
# Ok(())
# }
```

[`PageText`](crate::document::PageText) also has words with their positions and
a search. For many pages, use one
[`text_reader`](crate::document::Document::text_reader): it keeps the fonts.

# Merging, splitting and reordering

Pages are counted from 0 here.

```
use telchar::document::{Document, DocumentAssembly, PageSelection};
# use telchar::document::{DocumentBuilder, PageBuilder, Rect};
# fn file(pages: usize) -> telchar::Result<Vec<u8>> {
#     let mut doc = DocumentBuilder::new();
#     for _ in 0..pages { doc.add_page(PageBuilder::new(Rect::a4()))?; }
#     doc.finish()
# }
# let (first, second) = (file(3)?, file(2)?);

let mut assembly = DocumentAssembly::new();
assembly.append(&Document::open(&first)?, &PageSelection::pages([2, 0]))?;
assembly.append(&Document::open(&second)?, &PageSelection::all())?;
let merged = assembly.finish()?;

assert_eq!(Document::open(&merged.pdf)?.pages()?.len(), 4);
# Ok::<(), telchar::Error>(())
```

Links, outlines, forms and tags come along as far as their pages do.

# Page numbers, headers and watermarks

[`DocumentEditor::stamp_page`](crate::document::DocumentEditor::stamp_page)
draws a form on a page of an existing file, in front of the content or behind
it, upright also on rotated pages. On the command line:

```text
telchar stamp in.pdf --output out.pdf --font Inter.ttf --at bottom-right --text "{page} / {pages}"
```

# Smaller files

[`optimize`](crate::document::Document::optimize) merges equal fonts and images,
compresses better and leaves out what is not in use, also glyphs of embedded
fonts. Merged files often become much smaller. Nothing looks different, unless
images may lose pixels. If the text is still to be edited, add `keep_fonts`:

```no_run
use telchar::document::{Document, OptimizeOptions};

# fn main() -> telchar::Result<()> {
let bytes = std::fs::read("large.pdf")?;
// 150 pixels per inch are enough for screens.
let options = OptimizeOptions::new().max_resolution(150.0);
let result = Document::open(&bytes)?.optimize(&options)?;
println!("{} bytes instead of {}", result.pdf.len(), bytes.len());
std::fs::write("small.pdf", &result.pdf)?;
# Ok(())
# }
```

# Archiving files

[`convert_to_pdfa`](crate::document::Document::convert_to_pdfa) makes a file for
an archive. It repairs what has one certain meaning and removes what PDF/A
forbids, such as scripts. `changes` lists both. There is only a new file if it
follows all the rules that Telchar can check; otherwise `problems` says what has
to be solved, often fonts that are not embedded. Give font files for them (TrueType,
OpenType, Type 1, WOFF or WOFF2) with
[`font` and `font_for`](crate::document::PdfaOptions::font_for):

```no_run
use telchar::document::{Document, PdfaLevel, PdfaOptions};
use telchar::fonts::Font;

# fn main() -> telchar::Result<()> {
let bytes = std::fs::read("report.pdf")?;
let font = Font::parse(std::fs::read("LiberationSans-Regular.ttf")?)?;
let options = PdfaOptions::new().font_for("Helvetica", font);
let result = Document::open(&bytes)?.convert_to_pdfa(PdfaLevel::A3b, &options)?;
for change in result.changes.iter().filter(|change| change.is_loss) {
    println!("lost: {change}");
}
match result.pdf {
    Some(pdf) => std::fs::write("archive.pdf", pdf)?,
    None => result.problems.iter().for_each(|problem| println!("{problem}")),
}
# Ok(())
# }
```

# Comparing files

[`compare_documents`](crate::render::compare_documents) finds changed words, also if
the text moved to another page, and pages that were added, removed or look
different. Metadata, links and other things that nobody sees on the page are not
compared.

```no_run
use telchar::document::Document;
use telchar::render::{CompareOptions, compare_documents, draw_comparison};

# fn main() -> telchar::Result<()> {
let (old, new) = (std::fs::read("contract.pdf")?, std::fs::read("contract-2.pdf")?);
let (old, new) = (Document::open(&old)?, Document::open(&new)?);
let options = CompareOptions::default();
let result = compare_documents(&old, &new, &options)?;
for change in &result.text {
    println!("{:?} is now {:?}", change.old_text(), change.new_text());
}
for (i, pair) in result.pages.iter().enumerate().filter(|(_, pair)| pair.has_changed()) {
    println!("page {:?} is now {:?}", pair.old, pair.new);
    let both = draw_comparison(&old, &new, &result, i, &options)?;
    std::fs::write(format!("change-{i}.png"), both.to_png()?)?;
}
// Pages that cannot be drawn say nothing about differences.
assert_eq!(result.not_compared, 0, "{:?}", result.faults);
# Ok(())
# }
```

# Forms

```no_run
use telchar::document::Document;

# fn main() -> telchar::Result<()> {
let bytes = std::fs::read("form.pdf")?;
let doc = Document::open(&bytes)?;
let mut form = doc.fill_form()?;
form.set_text("Name", "Mia Muster")?.set_checked("Newsletter", false)?;
std::fs::write("filled.pdf", form.finish()?)?;
# Ok(())
# }
```

The new file begins with the bytes of the old one, so that its signatures can
still be checked. The same holds for
[`annotate`](crate::document::Document::annotate) and
[`edit`](crate::document::Document::edit). New forms: example `forms.rs`.

Values and comments can travel without the document, as FDF or XFDF (XML) file,
for example between reviewers or into a database:

```no_run
use telchar::document::{Document, Fdf, FieldSelection};

# fn main() -> telchar::Result<()> {
let bytes = std::fs::read("filled.pdf")?;
let doc = Document::open(&bytes)?;
let mut data = doc.export_fields(&FieldSelection::All)?;
doc.export_annotations(&mut data, |_page, _annotation| true)?;
let file = data.write_xfdf()?;
// What XFDF cannot have; data.write() makes an FDF file, which has it all.
for what in &file.left_out {
    println!("left out: {what}");
}

let empty = std::fs::read("form.pdf")?;
let doc = Document::open(&empty)?;
let data = Fdf::parse_xfdf(&file.bytes)?;
let mut form = doc.fill_form()?;
form.import(&data)?;
let filled = form.finish()?;

let doc = Document::open(&filled)?;
let mut comments = doc.annotate()?;
// XFDF files have no appearances, so text boxes are drawn with this font.
let font = comments.builder().add_font(std::fs::read("font.ttf")?)?;
comments.set_text_font(font);
comments.import(&data)?;
std::fs::write("commented.pdf", comments.finish()?)?;
# Ok(())
# }
```

# Encryption

```
use telchar::document::{Document, DocumentBuilder, PageBuilder, Rect};
use telchar::file::Encryption;

let mut doc = DocumentBuilder::new();
// The first password opens the file, the second one also permits changes.
doc.set_encryption(Encryption::new("reader", "owner"))?;
doc.add_page(PageBuilder::new(Rect::a4()))?;
let pdf = doc.finish()?;

assert!(Document::open(&pdf).is_err());
assert_eq!(Document::open_with_password(&pdf, "reader")?.pages()?.len(), 1);
# Ok::<(), telchar::Error>(())
```

New files use AES-256. Permissions, such as that a file must not be printed,
are only requests to the program that shows it.

# Signatures

`Document::sign` signs with a key that implements
[`Signer`](crate::pki::cms::Signer): one from a file, or one that never leaves
a smart card or a service. `Document::verify_signatures` says whether a
signature is valid, whether its certificate is trusted, and what was changed
afterwards. Telchar never opens network connections: the application fetches
time-stamps and revocation lists. The example `signatures.rs` shows all of it.
On the command line, `telchar sign` does the same with a key from a file; with
`--long-term`, it fetches the answers of the authorities about the certificates and
stores them in the file, so that the signature can be checked in years.
This is the only use of the network, apart from time-stamps.

# Pictures of pages

```
use telchar::document::Document;
use telchar::render::{RenderOptions, Size, render_page};
# use telchar::document::{DocumentBuilder, PageBuilder, Rect};
# let mut doc = DocumentBuilder::new();
# doc.add_page(PageBuilder::new(Rect::from_size(72.0, 36.0)))?;
# let bytes = doc.finish()?;

let doc = Document::open(&bytes)?;
let options = RenderOptions { size: Size::Dpi(150.0), ..RenderOptions::default() };
let picture = render_page(&doc, &doc.pages()?[0], &options)?;
assert_eq!((picture.width, picture.height), (150, 75));
let png: Vec<u8> = picture.to_png()?;
# Ok::<(), telchar::Error>(())
```

`picture.warnings` names what the picture does not show exactly, for example a
font that is not embedded.

Programs that draw many pages should use one
[`Preview`](crate::render::Preview) for all of them. It keeps the pictures of
glyphs, which the next page mostly needs again. Pages of text can take half of
the time then; pages with large images gain little:

```
use telchar::document::Document;
use telchar::render::{Preview, RenderOptions};
# use telchar::document::{DocumentBuilder, PageBuilder, Rect};
# let mut doc = DocumentBuilder::new();
# doc.add_page(PageBuilder::new(Rect::from_size(72.0, 36.0)))?;
# doc.add_page(PageBuilder::new(Rect::from_size(72.0, 36.0)))?;
# let bytes = doc.finish()?;

let doc = Document::open(&bytes)?;
let mut preview = Preview::new(RenderOptions::default());
for page in &doc.pages()? {
    preview.draw_page(&doc, page)?;
    let png: Vec<u8> = preview.picture().to_png()?;
}
# Ok::<(), telchar::Error>(())
```

Open the document once, too: it keeps the fonts that it has read. To draw
several pages at the same time, each thread opens the document itself and has
its own `Preview`. For a page that changes, `Preview` paints only what is
different.

# Checking files

`Document::check` compares a file with the rules of PDF 2.0. `check_pdfa`,
`check_pdfua`, `check_wtpdf`, `check_pdfx` and `check_invoice` do so for the
standards built on it. Each message names the clause or the subject. Telchar finds what a
program can find; whether a description fits its picture needs a human.

# Errors

Functions that can fail return [`telchar::Result`](crate::Result). An
[`Error`](crate::Error) has a [`kind`](crate::ErrorKind), which can name the
clause of the standard, and the position in the file if there is one.
`ErrorKind::Unsupported` means that the file may be right but Telchar cannot
do it. `telchar::pki` has an error type of its own.

```
use telchar::{ErrorKind, document::Document};

let error = Document::open(b"not a PDF file").map(|_| ()).unwrap_err();
assert_eq!(error.kind, ErrorKind::InvalidHeader);
```

# Files from strangers

Telchar contains no `unsafe` code. Nesting, decoded sizes, pixels and painting
have limits against small files that use up the memory. The decoded data of one
stream can still have 512 MiB; the limits of pictures can be changed in
[`RenderOptions`](crate::render::RenderOptions). There is no time limit: a
server should set one for time and memory of its own.

Telchar never runs scripts of a file and never opens what it refers to. All
limits are in `docs/security.md` of the repository.

# Speed, threads and browsers

- Compile with `--release`; without optimization Telchar is 5 to 20 times slower.
- `Document::optimize` and `compare_documents` use all processors. Where
  there are no threads, such as in browsers, they work on one.
- To use several threads for one file yourself, give each a
  `Document::for_thread` copy and let it make its own `Document` with
  `DocumentForThread::document`. This needs no password again.
- Telchar compiles for `wasm32-unknown-unknown`. There it has neither random
  numbers nor a clock: pass random numbers to `Encryption::with_random` and
  `SignatureOptions::random`, and the time to `SignatureOptions::time` and
  `VerificationOptions`.
