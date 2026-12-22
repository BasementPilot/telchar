#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Rich text of form fields and annotations (ISO 32000-2 12.7.4.3).

use telchar_document::{
    Alignment, Annotation, AnnotationKind, DeviceColor, Document, DocumentBuilder, Fdf, Field, FieldFont, FieldValue,
    FontStretch, NoteIcon, PageBuilder, Paragraph, ParagraphAlign, Rect, RichText, Script, TabAlign, TextField,
    TextFormat, TextStyle, Underline, VerticalAlign, Widget,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, Stream, encode_text_string};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CFF: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestCFF.otf");
/// A string in the style of other programs: white space, `html`-less body,
/// the font shorthand with the name before the size.
const FOREIGN: &str = r#"<?xml version="1.0"?><body xmlns="http://www.w3.org/1999/xhtml" xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/" xfa:APIVersion="Other:1.0" xfa:spec="2.0.2" style="font: Courier,monospace 10.0pt; color:#0000FF"><p dir="ltr" style="text-align:right">
   Big   <b>bold</b> <span style="font-style:italic;text-decoration:double word line-through">and  odd</span>
</p><p>x<sub>2</sub> &lt; &#x79;<br/> end</p></body>"#;

fn format() -> TextFormat {
    TextFormat::new()
}

fn parse(body: &str) -> RichText {
    RichText::parse(&format!("<body>{body}</body>")).unwrap()
}

fn builder() -> (DocumentBuilder, FieldFont) {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let font = doc.add_field_font(font).unwrap();
    (doc, font)
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(400.0, 400.0))
}

/// A document with one rich text field of 200 x `height` points.
fn field_with(height: f64, change: impl FnOnce(&mut TextField)) -> telchar_syntax::Result<Vec<u8>> {
    let (mut doc, font) = builder();
    let mut page = page();
    let mut text =
        TextField { multiline: true, rich: Some(RichText::new()), ..TextField::new(TextStyle::new(font, 10.0)) };
    change(&mut text);
    let field = doc.add_field(Field::text("notes", text))?;
    page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 220.0, 20.0 + height)))?;
    doc.add_page(page)?;
    doc.finish()
}

fn field(text: RichText) -> Vec<u8> {
    field_with(100.0, |field| field.rich = Some(text)).unwrap()
}

fn stream(doc: &Document<'_>, dict: &Dictionary) -> (Dictionary, String) {
    let Object::Dictionary(ap) = doc.file().resolve(dict.get("AP").unwrap()).unwrap() else { panic!() };
    let Some(IndirectBody::Stream(stream)) = doc.file().get(ap.get_reference("N").unwrap()).unwrap() else { panic!() };
    let data = telchar_filters::decode_stream(&stream, &Default::default()).unwrap();
    (stream.dict, String::from_utf8_lossy(&data).into_owned())
}

/// The appearance of the field `notes`.
fn appearance(bytes: &[u8]) -> (Dictionary, String) {
    let doc = Document::open(bytes).unwrap();
    let widget = doc.form().unwrap().unwrap().field("notes").unwrap().widgets[0];
    stream(&doc, &doc.file().get_dictionary(widget).unwrap())
}

/// The positions of the pieces of text.
fn positions(content: &str) -> Vec<(f64, f64)> {
    let matrix = |line: &str| {
        let n: Vec<f64> = line.strip_suffix(" Tm")?.split(' ').map(|n| n.parse().unwrap()).collect();
        Some((n[4], n[5]))
    };
    content.lines().filter_map(matrix).collect()
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

fn no_problems(bytes: &[u8]) {
    let problems = Document::open(bytes).unwrap().check();
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn reads_strings_of_other_programs() {
    let text = RichText::parse(FOREIGN).unwrap();
    assert_eq!(text.ignored, Vec::<String>::new());
    assert_eq!(text.plain_text(), "Big bold and odd\nx2 < y\nend");
    let base = TextFormat {
        families: vec!["Courier".into(), "monospace".into()],
        size: Some(10.0),
        bold: Some(false),
        italic: Some(false),
        ..format().color(0, 0, 255)
    };
    let first = &text.paragraphs[0];
    assert_eq!(first.align, Some(ParagraphAlign::Right));
    let runs: Vec<(&str, &TextFormat)> = first.runs.iter().map(|r| (r.text.as_str(), &r.format)).collect();
    let odd = base.clone().italic().underlined(Underline::DoubleWords).struck_out();
    assert_eq!(runs, [("Big ", &base), ("bold", &base.clone().bold()), (" ", &base), ("and odd", &odd)]);
    let second = &text.paragraphs[1];
    assert_eq!(second.align, None);
    assert_eq!(second.runs[1].format.script, Some(Script::Sub));
}

#[test]
fn properties() {
    let text = parse(
        "<p style=\"margin:1pt 2mm 0.5in; text-indent:1cm;line-height:14pt;tab-interval:20pt;text-align:justify-all\">\
         <span style=\"font:italic bold 12pt/15pt 'A; B', C;vertical-align:-3pt\">a</span>\
         <span style=\"xfa-tab-count:2\"/><span style=\"color:rgb(1, 2,3);font-weight:300\">b</span></p>",
    );
    let p = &text.paragraphs[0];
    assert!(same(p.above, 1.0) && same(p.below, 36.0) && same(p.indent, 28.35));
    assert!(same(p.left, 5.67) && same(p.right, 5.67));
    assert_eq!((p.line_height, p.tab_interval), (Some(14.0), Some(20.0)));
    assert_eq!(p.align, Some(ParagraphAlign::JustifyAll));
    let a = &p.runs[0].format;
    assert_eq!(a.families, ["A; B", "C"]);
    assert_eq!((a.size, a.bold, a.italic, a.rise), (Some(12.0), Some(true), Some(true), -3.0));
    assert_eq!(p.runs[1].text, "\t\t");
    assert_eq!((p.runs[2].format.color, p.runs[2].format.bold), (Some([1, 2, 3]), Some(false)));

    // Inner formats win.
    let text = parse("<p style=\"color:#FF0000;font-weight:bold\">a<span style=\"font-weight:normal\">b</span></p>");
    assert_eq!(text.paragraphs[0].runs[1].format.color, Some([255, 0, 0]));
    assert_eq!(text.paragraphs[0].runs[1].format.bold, Some(false));
}

#[test]
fn white_space() {
    assert_eq!(parse("<p> a \n b <b> c </b> </p> <p/>").plain_text(), "a b c\n");
    assert_eq!(parse("text <i>outside</i> of <p>one</p>").plain_text(), "text outside of\none");
    assert_eq!(parse("<p>a <br/> b<br/></p>").plain_text(), "a\nb\n");
    let spaces = parse("<p>a<span style=\"xfa-spacerun:yes\">&#160;&#160;</span>b&nbsp;c</p>");
    assert_eq!(spaces.plain_text(), "a  b\u{A0}c");
    assert_eq!(parse("").paragraphs.len(), 0);
    assert_eq!(parse("<p><![CDATA[1 < 2 & 3]]><!-- no --></p>").plain_text(), "1 < 2 & 3");
}

#[test]
fn unknown_markup_is_listed() {
    let text = parse("<p style=\"font-size:7furlongs;color:red;tab-stops:left\">a<u>b<b>c</b></u><u/>d</p>");
    assert_eq!(text.plain_text(), "ad");
    assert_eq!(text.ignored, ["font-size:7furlongs", "color:red", "tab-stops:left", "u"]);
}

#[test]
fn broken_strings_are_errors() {
    for xml in [
        "",
        "text",
        "<body>",
        "<body></p>",
        "<body><p></body></p>",
        "<body/><body/>",
        "<body a=b/>",
        "<body a/>",
        "<body a=\"<\"/>",
        "<body>&unknown;</body>",
        "<body>& b</body>",
        "<body>&#0;</body>",
        "<body>&#xD800;</body>",
        "<body><!-- </body>",
        "<body>< p></body>",
        "<!DOCTYPE body [<!ENTITY a \"b\">]><body>&a;</body>",
    ] {
        let error = RichText::parse(xml).unwrap_err();
        assert!(error.to_string().contains("rich text"), "{xml}: {error}");
    }
    // Nothing that is cut off makes the parser fail in another way.
    for (end, _) in FOREIGN.char_indices() {
        assert!(RichText::parse(&FOREIGN[..end]).is_err());
    }
    let deep = format!("{}{}", "<b>".repeat(100), "</b>".repeat(100));
    assert_eq!(RichText::parse(&deep).unwrap_err().kind, ErrorKind::LimitExceeded);
}

#[test]
fn round_trip() {
    let mut paragraph = Paragraph::new()
        .aligned(ParagraphAlign::Justify)
        .text("  two  spaces, <&>\"' ")
        .styled(" x\ty \n z\u{A0}", format().family("Times New Roman").family("serif").size(9.5).bold())
        .styled("2", format().superscript().color(1, 2, 255))
        .styled(
            "3",
            TextFormat { rise: -1.5, italic: Some(false), ..format().subscript().underlined(Underline::Words) },
        )
        .styled("\n", format().underlined(Underline::Double).struck_out())
        .styled("💡", format().underlined(Underline::Single));
    (paragraph.left, paragraph.right, paragraph.above, paragraph.below) = (1.0, 2.0, 3.0, 4.0);
    (paragraph.indent, paragraph.line_height, paragraph.tab_interval) = (-5.0, Some(12.0), Some(30.0));
    let text = RichText::new().with(paragraph).with(Paragraph::new()).with(Paragraph::new().text("end"));
    let read = RichText::parse(&text.to_xml().unwrap()).unwrap();
    assert_eq!(read.plain_text(), text.plain_text());
    // Only the format of line breaks is lost.
    let characters = |text: &RichText| -> Vec<(char, TextFormat)> {
        let runs = text.paragraphs[0].runs.iter();
        runs.flat_map(|run| run.text.chars().map(|c| (c, run.format.clone()))).filter(|(c, _)| *c != '\n').collect()
    };
    assert_eq!(characters(&read), characters(&text));
    let mut settings = read.paragraphs[0].clone();
    settings.runs.clone_from(&text.paragraphs[0].runs);
    assert_eq!(settings, text.paragraphs[0]);
    assert_eq!(read.paragraphs[1..], text.paragraphs[1..]);
    assert_eq!(RichText::from("a\r\n\rb").plain_text(), "a\n\nb");
}

#[test]
fn values_that_cannot_be_written() {
    let one = |format: TextFormat| RichText::new().with(Paragraph::new().styled("a", format)).to_xml();
    assert!(one(format().size(0.0)).is_err());
    assert!(one(format().size(f64::NAN)).is_err());
    assert!(one(format().family("a'b")).is_err());
    assert!(one(TextFormat { rise: f64::INFINITY, ..format() }).is_err());
    let paragraph = |p: Paragraph| RichText::new().with(p).to_xml();
    assert!(paragraph(Paragraph::new().text("\u{1}")).is_err());
    assert!(paragraph(Paragraph { left: f64::NAN, ..Paragraph::new() }).is_err());
    assert!(paragraph(Paragraph { line_height: Some(-1.0), ..Paragraph::new() }).is_err());
}

#[test]
fn field_has_both_values() {
    let text = RichText::new()
        .with(Paragraph::new().text("Plain ").styled("bold", format().bold()))
        .with(Paragraph::new().styled("red", format().color(255, 0, 0).size(20.0)));
    let bytes = field(text.clone());
    no_problems(&bytes);
    let doc = Document::open(&bytes).unwrap();
    let form = doc.form().unwrap().unwrap();
    let info = form.field("notes").unwrap();
    assert_eq!(info.value, FieldValue::Text("Plain bold\nred".into()));
    assert_eq!(info.rich, Some(text));
    let dict = doc.file().get_dictionary(info.id).unwrap();
    assert_eq!(dict.get("Ff").and_then(Object::as_integer), Some(1 << 25 | 1 << 12));
    let Some(Object::String(style)) = dict.get("DS") else { panic!() };
    assert_eq!(style.as_bytes(), b"font-family:'InterVariable';font-size:10pt;color:#000000;text-align:left");

    let (resources, content) = appearance(&bytes);
    assert!(resources.get("Resources").is_some());
    // There is no bold font: the outlines are stroked as well.
    assert!(content.contains("0.3 w\n2 Tr"), "{content}");
    assert!(content.contains("1 0 0 rg"), "{content}");
    assert!(content.contains("0 Tr"), "{content}");
    assert!(content.contains(" 20 Tf"), "{content}");
    assert!(content.contains("/Tx BMC\nq"), "{content}");
    let places = positions(&content);
    assert_eq!(places.len(), 3, "{content}");
    assert!(same(places[0].0, 3.0) && same(places[0].1, places[1].1) && places[2].1 < places[0].1 - 20.0);
}

#[test]
fn alignment_and_tabs() {
    let line = |align| Paragraph::new().aligned(align).text("a b");
    let text = RichText::new()
        .with(line(ParagraphAlign::Left))
        .with(line(ParagraphAlign::Center))
        .with(line(ParagraphAlign::Right))
        .with(line(ParagraphAlign::Justify))
        .with(line(ParagraphAlign::JustifyAll))
        .with(Paragraph::new().text("a\tb\t\tc"))
        .with(Paragraph { left: 10.0, indent: 5.0, ..Paragraph::new().text("a\nb") });
    let places = positions(&appearance(&field(text)).1);
    let pairs: Vec<(f64, f64)> = places[..10].as_chunks::<2>().0.iter().map(|[a, b]| (a.0, b.0)).collect();
    let (start, word) = (pairs[0].0, pairs[0].1 - pairs[0].0);
    assert!(same(start, 3.0));
    // Centred text has the same space at both sides of the 194 points.
    assert!(same(pairs[1].0 - 3.0, (pairs[2].0 - 3.0) / 2.0), "{pairs:?}");
    assert!(same(pairs[3].0, start) && same(pairs[3].1 - pairs[3].0, word));
    assert!(same(pairs[4].0, start) && same(pairs[4].1 - pairs[2].1, 0.0));
    let tabs: Vec<f64> = places[10..13].iter().map(|p| p.0).collect();
    assert!(same(tabs[0], 3.0) && same(tabs[1], 39.0) && same(tabs[2], 111.0), "{tabs:?}");
    assert!(same(places[13].0, 18.0) && same(places[14].0, 13.0));
}

/// The place of the piece after a tab, for a paragraph with these stops.
fn after_tab(change: impl FnOnce(Paragraph) -> Paragraph, text: &str) -> f64 {
    let bytes = field(RichText::new().with(change(Paragraph::new().text("a\t").text(text))));
    no_problems(&bytes);
    positions(&appearance(&bytes).1).last().unwrap().0
}

#[test]
fn tab_stops() {
    // The field has 200 points and a margin.
    let start = after_tab(|p| p.tab_stop(TabAlign::Left, 0.1).tab_stop(TabAlign::Left, 50.0), "12.5") - 50.0;
    let width = start + 100.0 - after_tab(|p| p.tab_stop(TabAlign::Right, 100.0), "12.5");
    assert!(width > 15.0 && width < 30.0, "{width}");
    let center = after_tab(|p| p.tab_stop(TabAlign::Center, 100.0), "12.5");
    assert!(same(center, start + 100.0 - width / 2.0));
    let before = start + 100.0 - after_tab(|p| p.tab_stop(TabAlign::Right, 100.0), "12");
    let decimal = after_tab(|p| p.tab_stop(TabAlign::Decimal, 100.0), "12.5");
    assert!(same(decimal, start + 100.0 - before));
    // Without a sign, the text ends there.
    assert!(same(after_tab(|p| p.tab_stop(TabAlign::Decimal, 100.0), "12"), decimal));
    // After the last stop, the interval counts.
    let next = |mut p: Paragraph| {
        p.tab_interval = Some(40.0);
        p.tab_stop(TabAlign::Left, 3.0)
    };
    assert!(same(after_tab(next, "b"), start + 40.0));
}

#[test]
fn stretched_and_vertically_aligned_text() {
    let y = |vertical: Option<VerticalAlign>| {
        let mut paragraph = Paragraph::new().text("one");
        paragraph.vertical = vertical;
        let bytes = field(RichText::new().with(paragraph).with(Paragraph::new().text("two")));
        no_problems(&bytes);
        positions(&appearance(&bytes).1).iter().map(|p| p.1).collect::<Vec<_>>()
    };
    let [top, middle, bottom] = [None, Some(VerticalAlign::Middle), Some(VerticalAlign::Bottom)].map(&y);
    assert_eq!(top, y(Some(VerticalAlign::Top)));
    assert!(same(top[0] - middle[0], middle[0] - bottom[0]) && middle[0] < top[0] - 20.0);
    assert!(same(top[0] - top[1], bottom[0] - bottom[1]));

    let mut paragraph = Paragraph::new().styled("wide", format().stretched(FontStretch::Expanded));
    paragraph = paragraph.text("next");
    let bytes = field(RichText::new().with(paragraph.vertically(VerticalAlign::Middle)));
    let (_, content) = appearance(&bytes);
    let first = content.lines().find(|l| l.ends_with(" Tm")).unwrap();
    assert!(first.starts_with("1.25 0 0 1 "), "{first}");
    // The value survives.
    let doc = Document::open(&bytes).unwrap();
    let rich = doc.form().unwrap().unwrap().field("notes").unwrap().rich.clone().unwrap();
    assert_eq!(rich.ignored, Vec::<String>::new());
    assert_eq!(rich.paragraphs[0].vertical, Some(VerticalAlign::Middle));
    assert_eq!(rich.paragraphs[0].runs[0].format.stretch, Some(FontStretch::Expanded));
}

#[test]
fn lines_are_broken_at_spaces() {
    let words = "word ".repeat(30);
    let text = RichText::new().with(Paragraph::new().aligned(ParagraphAlign::Justify).text(words.trim_end()));
    let places = positions(&appearance(&field(text)).1);
    assert_eq!(places.len(), 30);
    let mut lines: Vec<Vec<f64>> = Vec::new();
    let mut last = f64::NAN;
    for (x, y) in places {
        if y != last {
            lines.push(Vec::new());
            last = y;
        }
        lines.last_mut().unwrap().push(x);
    }
    assert!(lines.len() > 2);
    // Justified lines end at the same place, the last one does not.
    let (first, second) = (lines[0].last().unwrap(), lines[1].last().unwrap());
    assert!(same(*first, *second) && lines.iter().all(|line| same(line[0], 3.0)), "{lines:?}");

    // A word that is wider than the field is broken anywhere.
    let long = RichText::from("m".repeat(60).as_str());
    let places = positions(&appearance(&field(long)).1);
    assert!(places.len() > 1);
}

#[test]
fn line_height_and_space() {
    let p = || Paragraph { line_height: Some(15.0), above: 4.0, below: 3.0, ..Paragraph::new().text("a\nb") };
    let places = positions(&appearance(&field(RichText::new().with(p()).with(p()))).1);
    let y: Vec<f64> = places.iter().map(|p| p.1).collect();
    assert!(same(y[0] - y[1], 15.0) && same(y[1] - y[2], 22.0) && same(y[2] - y[3], 15.0), "{y:?}");
}

#[test]
fn scripts_and_decorations() {
    let text = RichText::new().with(
        Paragraph::new()
            .text("x")
            .styled("2", format().superscript())
            .styled("3", format().subscript())
            .styled("a b", format().underlined(Underline::Single))
            .styled("a b", format().underlined(Underline::DoubleWords))
            .styled("a", format().struck_out().italic()),
    );
    let content = appearance(&field(text)).1;
    let places = positions(&content);
    assert!(same(places[1].1 - places[0].1, 3.1) && same(places[2].1 - places[0].1, -1.5), "{content}");
    assert!(content.contains(" 6.6 Tf"), "{content}");
    // One line below the first up to the first word of the second, whose
    // other word and lower lines follow, and one through the last.
    assert_eq!(content.matches(" re\nf").count(), 5, "{content}");
    assert!(content.contains("1 0 0.21 1 "), "{content}");
}

#[test]
fn automatic_size_and_one_line() {
    let long = RichText::from("This text is too long for the field.\nIt has several paragraphs.\nThree of them.");
    let style = |field: &mut TextField| field.style.size = 0.0;
    let bytes = field_with(30.0, |field| {
        style(field);
        field.rich = Some(long.clone());
    })
    .unwrap();
    let content = appearance(&bytes).1;
    let size = |content: &str| -> f64 {
        let line = content.lines().find_map(|line| line.strip_suffix(" Tf")).unwrap();
        line.rsplit(' ').next().unwrap().parse().unwrap()
    };
    assert!(size(&content) < 12.0 && size(&content) >= 4.0, "{content}");

    // Without several lines, the text is in the middle.
    let bytes = field_with(40.0, |field| {
        style(field);
        field.multiline = false;
        field.rich = Some(RichText::new().with(Paragraph::new().styled("Ab", format().bold())));
    })
    .unwrap();
    let content = appearance(&bytes).1;
    let [(_, y)] = positions(&content)[..] else { panic!("{content}") };
    assert!((14.0..18.0).contains(&y) && size(&content) == 12.0, "{content}");
}

#[test]
fn fonts_are_chosen_by_name() {
    let (mut doc, inter) = builder();
    let other = doc.add_font(CFF).unwrap();
    doc.add_field_font(other).unwrap();
    let mut page = page();
    let text = RichText::new().with(
        Paragraph::new().text("A").styled("A", format().family("No Such Font").family("Telchar Test CFF")).text("B"),
    );
    let text = TextField { rich: Some(text), ..TextField::new(TextStyle::new(inter, 10.0)) };
    let field = doc.add_field(Field::text("notes", text)).unwrap();
    page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 220.0, 40.0))).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    no_problems(&bytes);
    let (dict, content) = appearance(&bytes);
    let fonts = dict.get("Resources").unwrap().as_dictionary().unwrap().get("Font").unwrap().as_dictionary().unwrap();
    assert_eq!(fonts.len(), 2);
    assert_eq!(content.matches(" Tf").count(), 3, "{content}");
}

#[test]
fn fields_that_cannot_be_rich() {
    let bold = || RichText::new().with(Paragraph::new().styled("ab", format().bold()));
    let fails = |change: fn(&mut TextField)| {
        field_with(50.0, |field| {
            field.rich = Some(bold());
            change(field);
        })
        .unwrap_err()
        .to_string()
    };
    assert!(fails(|f| f.password = true).contains("password"));
    assert!(fails(|f| (f.multiline, f.comb, f.max_length) = (false, true, Some(3))).contains("comb"));
    assert!(fails(|f| f.value = "other".into()).contains("shall be its text"));
    assert!(fails(|f| f.max_length = Some(1)).contains("MaxLen"));
    assert!(fails(|f| f.rich = Some(RichText::from("漢"))).contains("U+6F22"));
    assert!(field_with(50.0, |f| f.value = String::new()).is_ok());
}

#[test]
fn fills_in_rich_text() {
    let bytes = field(RichText::from("old"));
    let text = RichText::new().with(Paragraph::new().text("new ").styled("text", format().bold().color(0, 128, 0)));
    let filled = {
        let doc = Document::open(&bytes).unwrap();
        let mut form = doc.fill_form().unwrap();
        form.set_rich_text("notes", &text).unwrap();
        form.finish().unwrap()
    };
    no_problems(&filled);
    let read = |bytes: &[u8]| {
        let form = Document::open(bytes).unwrap().form().unwrap().unwrap();
        let field = form.field("notes").unwrap().clone();
        (field.value, field.rich)
    };
    assert_eq!(read(&filled), (FieldValue::Text("new text".into()), Some(text)));
    let content = appearance(&filled).1;
    assert!(content.contains("2 Tr") && content.contains("0.501961 0 rg"), "{content}");

    // Plain text of such a field, and no text at all.
    let set = |text: &str| {
        let doc = Document::open(&filled).unwrap();
        let mut form = doc.fill_form().unwrap();
        form.set_text("notes", text).unwrap();
        form.finish().unwrap()
    };
    let plain = set("one\ntwo");
    no_problems(&plain);
    assert_eq!(read(&plain), (FieldValue::Text("one\ntwo".into()), Some(RichText::from("one\ntwo"))));
    assert_eq!(positions(&appearance(&plain).1).len(), 2);
    let empty = set("");
    no_problems(&empty);
    assert_eq!(read(&empty), (FieldValue::None, None));
    assert!(!appearance(&empty).1.contains("Tj"));
}

#[test]
fn fallback_font_for_rich_text() {
    let bytes = {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_font(CFF).unwrap();
        let font = doc.add_field_font(font).unwrap();
        let mut page = page();
        let text = TextField { rich: Some(RichText::from("A")), ..TextField::new(TextStyle::new(font, 10.0)) };
        let field = doc.add_field(Field::text("notes", text)).unwrap();
        page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 220.0, 40.0))).unwrap();
        doc.add_page(page).unwrap();
        doc.finish().unwrap()
    };
    let text = RichText::new().with(Paragraph::new().text("A").styled("Ω", format().bold()));
    let doc = Document::open(&bytes).unwrap();
    let mut form = doc.fill_form().unwrap();
    let error = form.set_rich_text("notes", &text).unwrap_err();
    assert!(error.to_string().contains("fallback font"), "{error}");
    form.set_fallback_font(INTER).unwrap();
    assert!(form.set_rich_text("notes", &RichText::from("漢")).is_err());
    form.set_rich_text("notes", &text).unwrap();
    let filled = form.finish().unwrap();
    no_problems(&filled);
    let content = appearance(&filled).1;
    assert_eq!(content.matches(" Tf").count(), 2, "{content}");
}

#[test]
fn only_rich_text_fields_accept_it() {
    let bytes = field_with(50.0, |field| field.rich = None).unwrap();
    let doc = Document::open(&bytes).unwrap();
    let mut form = doc.fill_form().unwrap();
    let error = form.set_rich_text("notes", &RichText::from("a")).unwrap_err();
    assert!(error.to_string().contains("RichText"), "{error}");
    assert!(form.set_rich_text("other", &RichText::from("a")).is_err());
}

/// Changes the entries of the field `notes`.
fn altered(bytes: &[u8], change: impl FnOnce(&mut IncrementalUpdate<'_, '_>, &mut Dictionary)) -> Vec<u8> {
    let file = PdfFile::parse(bytes).unwrap();
    let id = Document::open(bytes).unwrap().form().unwrap().unwrap().field("notes").unwrap().id;
    let mut dict = file.get_dictionary(id).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    change(&mut update, &mut dict);
    update.set(id, dict).unwrap();
    update.write().unwrap()
}

#[test]
fn reads_streams_and_reports_broken_text() {
    let bytes = field(RichText::from("old"));
    let in_stream = altered(&bytes, |update, dict| {
        let id = update.add(Stream::new(Dictionary::new(), FOREIGN.as_bytes().to_vec()));
        dict.set("RV", id);
        dict.set("V", encode_text_string("Big bold and odd\nx2 < y\nend"));
    });
    no_problems(&in_stream);
    let form = Document::open(&in_stream).unwrap().form().unwrap().unwrap();
    assert_eq!(form.field("notes").unwrap().rich, Some(RichText::parse(FOREIGN).unwrap()));

    for (value, clause) in [
        (Some(encode_text_string("<p>").into()), "12.7.4.3"),
        (Some(Object::Integer(1)), "12.7.4.3"),
        (None, "12.7.5.3"),
    ] {
        let broken = altered(&bytes, |_, dict| match value {
            Some(value) => dict.set("RV", value),
            None => {
                dict.remove(b"RV");
            }
        });
        let doc = Document::open(&broken).unwrap();
        assert_eq!(doc.form().unwrap().unwrap().field("notes").unwrap().rich, None);
        let problems = doc.check();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].clause, clause);
    }
}

#[test]
fn default_style_of_the_field_counts() {
    let bytes = altered(&field(RichText::from("old")), |_, dict| {
        dict.set("DS", encode_text_string("font: bold 14pt Inter; color:#00FF00; text-align:right"));
    });
    let doc = Document::open(&bytes).unwrap();
    let mut form = doc.fill_form().unwrap();
    form.set_text("notes", "new").unwrap();
    let content = appearance(&form.finish().unwrap()).1;
    assert!(content.contains("0 1 0 rg") && content.contains(" 14 Tf") && content.contains("2 Tr"), "{content}");
    assert!(positions(&content)[0].0 > 150.0);
}

fn annotated(annotation: Annotation) -> telchar_syntax::Result<Vec<u8>> {
    let (mut doc, _) = builder();
    let mut page = page();
    page.add_annotation(&mut doc, annotation)?;
    doc.add_page(page)?;
    doc.finish()
}

#[test]
fn annotations_with_rich_text() {
    let text = RichText::new().with(Paragraph::new().text("Is ").styled("this", format().italic()).text(" right?"));
    let (mut doc, font) = builder();
    let mut page = page();
    let style =
        TextStyle { alignment: Alignment::Right, color: DeviceColor::Rgb(0.0, 0.0, 1.0), ..TextStyle::new(font, 12.0) };
    let note = Annotation::note(20.0, 300.0, NoteIcon::Comment).with_rich_contents(text.clone());
    page.add_annotation(&mut doc, note).unwrap();
    let free = Annotation::free_text(Rect::new(100.0, 300.0, 300.0, 340.0), style, "").with_rich_contents(text.clone());
    page.add_annotation(&mut doc, Annotation { geographic: true, ..free }).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    no_problems(&bytes);
    let doc = Document::open(&bytes).unwrap();
    let annotations = doc.annotations(&doc.pages().unwrap()[0]).unwrap();
    for annotation in &annotations {
        assert_eq!(annotation.contents.as_deref(), Some("Is this right?"));
        assert_eq!(annotation.rich.as_ref(), Some(&text));
    }
    let free = &annotations[1].dict;
    let Some(Object::String(style)) = free.get("DS") else { panic!() };
    assert!(style.as_bytes().ends_with(b"color:#0000FF;text-align:right"));
    let data = free.get("ExData").unwrap().as_dictionary().unwrap();
    assert!(data.get_name("Type").is_some_and(|n| *n == "ExData"));
    assert!(data.get_name("Subtype").is_some_and(|n| *n == "MarkupGeo"));
    let content = stream(&doc, free).1;
    assert!(content.contains("1 0 0.21 1 ") && content.contains("0 0 1 rg"), "{content}");
}

#[test]
fn annotations_that_cannot_have_rich_text() {
    let text = RichText::from("text");
    let note = || Annotation::note(20.0, 300.0, NoteIcon::Comment).with_rich_contents(text.clone());
    let error = annotated(note().with_contents("other")).unwrap_err();
    assert!(error.to_string().contains("same as its rich text"), "{error}");
    assert!(annotated(note()).is_ok());

    let (mut doc, font) = builder();
    let small = Annotation::free_text(Rect::new(0.0, 0.0, 60.0, 14.0), TextStyle::new(font, 12.0), "");
    let error = page().add_annotation(&mut doc, small.with_rich_contents("a\nb".into())).unwrap_err();
    assert!(error.to_string().contains("does not fit"), "{error}");

    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    let error = page().add_annotation(&mut doc, Annotation { geographic: true, ..note() }).unwrap_err();
    assert!(error.to_string().contains("2.0"), "{error}");
    assert!(matches!(note().kind, AnnotationKind::Note { .. }));
}

#[test]
fn rich_text_in_fdf() {
    let text = RichText::new().with(Paragraph::new().styled("new", format().bold()));
    let source = field(text.clone());
    let data = Document::open(&source).unwrap().export_fields(&telchar_document::FieldSelection::All).unwrap();
    assert_eq!(data.fields[0].rich, Some(text.clone()));
    let data = Fdf::parse(&data.write().unwrap()).unwrap();
    assert_eq!(data.fields[0].rich, Some(text.clone()));
    assert!(data.fields[0].ignored.is_empty());

    let import = |target: &[u8], data: &Fdf| {
        let doc = Document::open(target).unwrap();
        let mut form = doc.fill_form().unwrap();
        let report = form.import(data).unwrap();
        let bytes = form.finish().unwrap();
        no_problems(&bytes);
        let form = Document::open(&bytes).unwrap().form().unwrap().unwrap();
        let field = form.field("notes").unwrap().clone();
        (report.ignored, field.value, field.rich)
    };
    let new = || FieldValue::Text("new".into());
    let empty = field(RichText::new());
    assert_eq!(import(&empty, &data), (Vec::new(), new(), Some(text)));
    // A field without rich text gets the plain text.
    let plain = field_with(50.0, |field| field.rich = None).unwrap();
    let ignored = vec![("notes".to_owned(), "RV".to_owned())];
    assert_eq!(import(&plain, &data), (ignored.clone(), new(), None));
    // V counts if both differ.
    let mut other = data.clone();
    other.fields[0].rich = Some(RichText::from("other"));
    assert_eq!(import(&empty, &other), (ignored, new(), Some(RichText::from("new"))));
}

/// Every element inherits the fonts and tab stops, so their number is limited.
#[test]
fn long_lists_of_fonts() {
    let body = format!("<p>{}</p>", "<b>x</b>y".repeat(1000));
    let text = RichText::parse(&format!("<body style=\"font-family:{}b\">{body}</body>", "a,".repeat(50_000))).unwrap();
    assert!(text.paragraphs[0].runs.iter().all(|run| run.format.families.len() == 32));
    let name = "n".repeat(100_000);
    let text = RichText::parse(&format!("<body style=\"font-family:{name},Arial\">{body}</body>")).unwrap();
    assert!(text.paragraphs[0].runs.iter().all(|run| run.format.families == ["Arial"]));
    let stops = "left 1pt ".repeat(1000);
    assert_eq!(
        RichText::parse(&format!("<body><p style=\"tab-stops:{stops}\">x</p></body>")).unwrap().ignored.len(),
        1
    );
}
