//! Generates `examples/output/structure.pdf`: a tagged PDF with classes of
//! attributes, user properties, pronunciation, continued lists, a formula in
//! MathML, a chart that is a form XObject with content items of its own,
//! files associated with content, and comments that are added to the finished
//! file along with their structure elements.
//!
//! With an output path as argument, the example writes a variant that
//! declares conformance with WTPDF there, as input for veraPDF.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::metadata::{WTPDF_ACCESSIBILITY, WTPDF_REUSE};
use telchar::document::standard::NAMESPACE_MATHML;
use telchar::document::{
    Annotation, AttachedFile, Attributes, Document, DocumentBuilder, EdgeStyle, Edges, Element, ElementId, FillRule,
    FontId, FormBuilder, Layout, ListNumbering, Metadata, NoteIcon, PageBuilder, PhoneticAlphabet, Placement, Rect,
    Relationship, ResourceKind, Scope, StandardType as T, TextMarkup, UserProperty, WtpdfLevel,
};
use telchar::syntax::{PdfDate, encode_text_string};

const LEFT: f64 = 60.0;

/// The position of the next line, and what is needed to write it.
struct Writer {
    doc: DocumentBuilder,
    page: PageBuilder,
    font: FontId,
    y: f64,
}

impl Writer {
    /// Writes text as a content item of an element; returns its width.
    fn text(&mut self, element: ElementId, size: f64, x: f64, text: &str) -> telchar::Result<f64> {
        self.page.begin_tag(&mut self.doc, element)?;
        let width = self.page.draw_text(&mut self.doc, self.font, size, x, self.y, text)?;
        self.page.end_tag();
        Ok(width)
    }

    /// A list whose items are numbered from `first`.
    fn list(
        &mut self,
        parent: ElementId,
        first: usize,
        items: &[&str],
        from: Option<ElementId>,
    ) -> telchar::Result<ElementId> {
        let attributes = Attributes::List { numbering: Some(ListNumbering::Decimal), continued_from: from };
        let list = self.doc.add_element(Some(parent), Element::new(T::L).with_attributes(attributes))?;
        for (i, item) in items.iter().enumerate() {
            let li = self.doc.add_element(Some(list), T::Li)?;
            let label = self.doc.add_element(Some(li), T::Lbl)?;
            let body = self.doc.add_element(Some(li), T::LBody)?;
            self.text(label, 11.0, LEFT, &format!("{}.", first + i))?;
            self.text(body, 11.0, LEFT + 18.0, item)?;
            self.y -= 16.0;
        }
        self.y -= 8.0;
        Ok(list)
    }
}

fn main() -> telchar::Result<()> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let declared = std::env::args().nth(1);
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(std::fs::read(font_path)?)?;
    doc.set_metadata(&Metadata {
        title: Some("Structure in detail".into()),
        language: Some("en-GB".into()),
        declarations: if declared.is_some() {
            vec![WTPDF_REUSE.into(), WTPDF_ACCESSIBILITY.into()]
        } else {
            Vec::new()
        },
        ..Metadata::default()
    })?;
    doc.set_display_doc_title();

    // A class: attributes that many elements share (14.7.6.2).
    let body = Layout {
        space_after: Some(8.0),
        line_height: Some(telchar::document::LineHeight::Height(16.0)),
        color: Some([0.0; 3]),
        ..Layout::default()
    };
    doc.add_attribute_class("body", vec![body.into()])?;

    // How to say the words of the document (14.9.6).
    let date = PdfDate::utc(2026, 12, 15, 12, 0, 0)?;
    let lexicon = concat!(
        r#"<lexicon version="1.0" xmlns="http://www.w3.org/2005/01/pronunciation-lexicon" "#,
        r#"alphabet="ipa" xml:lang="de"><lexeme><grapheme>Telchar</grapheme>"#,
        "<phoneme>ˈdyːɐ̯vɛʁk</phoneme></lexeme></lexicon>"
    );
    let lexicon = AttachedFile::embedded("names.pls", lexicon)
        .with_media_type("application/pls+xml")
        .with_relationship(Relationship::Supplement)
        .with_modified(date);
    let lexicon = doc.add_file(&lexicon)?;
    doc.add_pronunciation_lexicon(lexicon);

    let root = doc.add_element(None, T::Document)?;
    let mut w = Writer { doc, page: PageBuilder::new(Rect::a4()), font, y: 770.0 };

    let h1 = w.doc.add_element(Some(root), T::Heading(1))?;
    w.text(h1, 22.0, LEFT, "Structure in detail")?;
    w.y -= 34.0;

    let p = w.doc.add_element(Some(root), Element::new(T::P).with_class("body"))?;
    let word = Element::new(T::Span).with_language("de").with_phoneme("ˈdyːɐ̯vɛʁk", PhoneticAlphabet::Ipa);
    let word = w.doc.add_element(Some(p), word)?;
    let x = LEFT + w.text(word, 11.0, LEFT, "Telchar")?;
    w.text(p, 11.0, x, " is a word with a pronunciation.")?;
    w.y -= 24.0;

    let properties = vec![
        UserProperty::new("Part number", encode_text_string("X-4711")),
        UserProperty::new("Weight", 2.5).with_text("2.5 kg"),
        UserProperty { hidden: true, ..UserProperty::new("Checked", true) },
    ];
    let p2 = Element::new(T::P).with_class("body").with_attributes(Attributes::UserProperties(properties));
    let p2 = w.doc.add_element(Some(root), p2)?;
    w.text(p2, 11.0, LEFT, "This paragraph has user properties: a part number and a weight.")?;
    w.y -= 28.0;

    // A list that continues after a paragraph (14.8.5.5).
    let first = w.list(root, 1, &["Write the content", "Give it a structure"], None)?;
    let between = w.doc.add_element(Some(root), Element::new(T::P).with_class("body"))?;
    w.text(between, 11.0, LEFT, "Some text between the two parts of the list.")?;
    w.y -= 24.0;
    let second = w.list(root, 3, &["Check the file"], Some(first))?;
    w.doc.element_mut(first)?.refs.push(second);
    w.doc.element_mut(second)?.refs.push(first);

    // A formula: MathML as elements (14.8.6.3) and as associated file.
    let mathml = "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mi>y</mi><mo>=</mo><mn>2</mn><mi>x</mi></math>";
    let mathml = AttachedFile::embedded("formula.mml", mathml)
        .with_media_type("application/mathml+xml")
        .with_relationship(Relationship::Supplement)
        .with_modified(date);
    let mathml = w.doc.add_file(&mathml)?;
    let line = w.doc.add_element(Some(root), T::P)?;
    let formula = Element::new(T::Formula).with_alt("y equals two x").with_file(mathml);
    let formula = w.doc.add_element(Some(line), formula)?;
    let ns = w.doc.add_namespace(NAMESPACE_MATHML);
    let math = w.doc.add_element(Some(formula), Element::custom(ns, "math"))?;
    let mut x = LEFT;
    for (name, text) in [("mi", "y"), ("mo", " = "), ("mn", "2"), ("mi", "x")] {
        let part = w.doc.add_element(Some(math), Element::custom(ns, name))?;
        x += w.text(part, 14.0, x, text)?;
    }
    w.y -= 30.0;

    // A table; the header cells state what they apply to.
    let border = Layout {
        cell_border_style: Some(Edges::All(EdgeStyle::None)),
        cell_padding: Some(Edges::All(2)),
        ..Layout::default()
    };
    let table = w.doc.add_element(Some(root), Element::new(T::Table).with_attributes(border.into()))?;
    for row in [["Year", "Pages"], ["2025", "120"], ["2026", "180"]] {
        let tr = w.doc.add_element(Some(table), T::Tr)?;
        for (i, text) in row.iter().enumerate() {
            let element = match (row[0], i) {
                ("Year", _) => Element::new(T::Th).with_attributes(Attributes::scope(Scope::Column)),
                (_, 0) => Element::new(T::Th).with_attributes(Attributes::scope(Scope::Row)),
                _ => Element::new(T::Td),
            };
            let cell = w.doc.add_element(Some(tr), element)?;
            w.text(cell, 11.0, LEFT + 80.0 * i as f64, text)?;
        }
        w.y -= 16.0;
    }
    w.y -= 14.0;

    // A chart as a form XObject. Its caption is a content item in the form
    // (14.7.5.2), its bars are associated with the data they show (14.13.5).
    let data = AttachedFile::embedded("pages.csv", "year,pages\n2025,120\n2026,180\n")
        .with_media_type("text/csv")
        .with_relationship(Relationship::Data)
        .with_modified(date);
    let data = w.doc.add_file(&data)?;
    let area = Rect::new(LEFT, w.y - 130.0, LEFT + 200.0, w.y);
    let layout = Layout {
        placement: Some(Placement::Block),
        bbox: Some(area),
        width: Some(200.0.into()),
        height: Some(130.0.into()),
        ..Layout::default()
    };
    let figure = Element::new(T::Figure).with_alt("Bars: 120 pages in 2025 and 180 pages in 2026");
    let figure = w.doc.add_element(Some(root), figure.with_attributes(layout.into()))?;
    let caption = w.doc.add_element(Some(figure), T::Caption)?;
    let mut chart = FormBuilder::new(Rect::from_size(200.0, 130.0));
    chart.begin_tag(&mut w.doc, figure)?;
    chart.begin_associated_files(&w.doc, &[data])?;
    chart.content().fill_rgb(0.16, 0.38, 0.62);
    for (x, pages) in [(20.0, 120.0), (110.0, 180.0)] {
        chart.content().rect(x, 24.0, 60.0, pages / 2.0);
    }
    chart.content().fill(FillRule::NonZero);
    chart.end_associated_files();
    chart.end_tag();
    chart.begin_tag(&mut w.doc, caption)?;
    chart.content().fill_gray(0.0);
    let text = w.doc.shape(font, "Pages in 2025 and 2026")?;
    let name = chart.resources().add(ResourceKind::Font, w.doc.font_object(font)?);
    chart.content().begin_text().font(&name, 10.0).move_text(20.0, 6.0).show(&text).end_text();
    chart.end_tag();
    let chart = w.doc.add_form(chart)?;
    let name = w.page.add_xobject(chart);
    w.page.content().draw_image(&name, area.llx, area.lly, 1.0, 1.0);

    let Writer { mut doc, page, .. } = w;
    doc.add_page(page)?;
    let bytes = doc.finish()?;

    // The finished file gets comments. They become part of the structure
    // (14.7.5.3), so the file still passes all checks.
    let document = Document::open(&bytes)?;
    let tree = document.structure()?.unwrap();
    let element = |name: &str| tree.elements.iter().find(|e| e.name == name).and_then(|e| e.id).unwrap();
    let mut annotator = document.annotate()?;
    let marked = Rect::new(LEFT, 733.0, LEFT + 46.0, 746.0);
    let highlight = Annotation::markup(TextMarkup::Highlight, [marked]).with_contents("The name of the library");
    annotator.add_tagged(0, highlight, element("P"))?;
    let note = Annotation::note(400.0, 770.0, NoteIcon::Comment).with_contents("Please check the whole page");
    annotator.add_tagged(0, note, element("Document"))?;
    let bytes = annotator.finish()?;

    let document = Document::open(&bytes)?;
    let mut problems: Vec<String> = document.check().iter().map(ToString::to_string).collect();
    problems.extend(document.check_wtpdf(WtpdfLevel::Reuse).iter().map(ToString::to_string));
    problems.extend(document.check_wtpdf(WtpdfLevel::Accessibility).iter().map(ToString::to_string));
    assert!(problems.is_empty(), "{problems:#?}");

    let output = match declared {
        Some(path) => path.into(),
        None => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/structure.pdf"),
    };
    std::fs::write(&output, bytes)?;
    println!("wrote {}", output.display());
    Ok(())
}
