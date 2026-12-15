//! Generates `examples/output/document-data.pdf`: metadata of the document,
//! a page, an image and a font; private data of an application; a developer
//! extension; named pages and a template; a file specification with related
//! files; and texts in several languages.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    AttachedFile, DeveloperExtension, DocumentBuilder, FillRule, FontId, FormBuilder, ImageSource, Link, Matrix,
    Metadata, PageBuilder, PagePiece, Rect, Relationship, SpanProperties, Target, Xmp, XmpItem, XmpProperty, XmpValue,
    xmp::namespace,
};
use telchar::file::Version;
use telchar::syntax::{Dictionary, PdfDate};

/// A namespace of our own.
const OWN: &str = "https://example.org/ns/catalogue/";

fn text_page(doc: &mut DocumentBuilder, font: FontId, title: &str, text: &str) -> telchar::Result<PageBuilder> {
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_text(doc, font, 20.0, 50.0, 520.0, title)?;
    page.draw_text(doc, font, 11.0, 50.0, 490.0, text)?;
    Ok(page)
}

fn main() -> telchar::Result<()> {
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/");
    let date = PdfDate::parse("D:20261215090000Z")?;
    let mut doc = DocumentBuilder::new();

    // Properties of other namespaces: a structure, and a list with
    // qualifiers.
    let size = XmpValue::Structure(vec![
        XmpProperty::new(OWN, "Width", "148")?,
        XmpProperty::new(OWN, "Height", "210")?,
        XmpProperty::new(OWN, "Unit", "mm")?,
    ]);
    let editor = |name: &str, role: &str| -> telchar::Result<XmpItem> {
        Ok(XmpItem { value: name.into(), qualifiers: vec![XmpProperty::new(OWN, "Role", role)?] })
    };
    let editors = XmpValue::Bag(vec![editor("Jane Example", "text")?, editor("Jörg Muster", "images")?]);
    doc.set_metadata(&Metadata {
        title: Some("Catalogue <2026> & more".into()),
        authors: vec!["BasementPilot".into()],
        created: Some(date),
        modified: Some(date),
        language: Some("en-GB".into()),
        properties: vec![
            XmpProperty::new(OWN, "Size", size)?,
            XmpProperty::new(OWN, "Editors", editors)?,
            XmpProperty::new(namespace::XMP_RIGHTS, "Marked", "True")?,
        ],
        ..Metadata::default()
    })?;

    let inter = doc.add_font(std::fs::read(format!("{fixtures}fonts/Inter-Regular.ttf"))?)?;
    doc.set_font_metadata(
        inter,
        &Xmp::new().with(XmpProperty::new(
            namespace::DC,
            "rights",
            XmpValue::localized([("x-default", "SIL OFL 1.1")]),
        )?),
    )?;
    let image = ImageSource::from_bytes(&std::fs::read(format!("{fixtures}images/color_srgb.png"))?)?;
    let image = doc.add_image(&image)?;
    let titles = XmpValue::localized([("x-default", "Test chart"), ("de", "Testtafel")]);
    doc.set_object_metadata(image, &Xmp::new().with(XmpProperty::new(namespace::DC, "title", titles)?))?;

    // A page with metadata and the private data of an application, which are
    // current, as the page was not changed after them.
    let mut cover = text_page(&mut doc, inter, "Catalogue", "Metadata, names and languages")?;
    cover.draw_image(image, 50.0, 300.0, 120.0, 120.0);
    cover.content().begin_span(&SpanProperties { language: Some("fr".into()), ..SpanProperties::default() });
    cover.draw_text(&mut doc, inter, 11.0, 50.0, 250.0, "À bientôt")?;
    cover.content().end_marked_content();
    cover.set_metadata(Xmp::new().with(XmpProperty::new(
        namespace::DC,
        "description",
        XmpValue::localized([("x-default", "The cover")]),
    )?));
    cover.add_piece(PagePiece::new("ACME_Layout", date, Dictionary::new().with("Grid", vec![12.into(), 8.into()])));
    let cover = doc.add_page(cover)?;

    // A template: a page that is not shown, from which programs make pages.
    // The second page was made from it.
    let mut form = FormBuilder::new(Rect::from_size(320.0, 60.0));
    form.content().fill_rgb(0.85, 0.9, 1.0).rect(0.0, 0.0, 320.0, 60.0);
    form.content().fill(FillRule::NonZero);
    let banner = doc.add_form(form)?;
    doc.add_form_piece(banner, &PagePiece::new("ACME_Layout", date, 1))?;
    doc.name_appearance("Banner", banner)?;
    for template in [true, false] {
        let heading = if template { "Article" } else { "Article 1" };
        let mut page = text_page(&mut doc, inter, heading, "Made from a template")?;
        let name = page.add_xobject(banner);
        page.content().save().transform(Matrix::translate(50.0, 400.0)).draw_xobject(&name).restore();
        page.add_link_annotation(Link::new(Rect::new(50.0, 400.0, 370.0, 460.0), Target::Named("cover".into())));
        if template {
            doc.add_template("Article", page)?;
        } else {
            page.set_template_name("Article")?;
            let article = doc.add_page(page)?;
            doc.name_page("First article", article)?;
        }
    }
    doc.name_page("Cover", cover)?;
    doc.add_named_destination("cover", telchar::document::Destination::page_top(cover, 595.0));

    // An image in four separations: the files belong together.
    let mut plates = AttachedFile::embedded("chart.eps", "%!PS main file\n")
        .with_relationship(Relationship::Source)
        .with_modified(date);
    for plate in ["C", "M", "Y", "K"] {
        plates = plates.with_related(format!("chart.{plate}"), format!("%!PS plate {plate}\n"));
    }
    let plates = doc.add_file(&plates)?;
    doc.attach_file("chart", plates)?;

    // Private data in the file that other programs shall know about.
    doc.add_extension(&DeveloperExtension::new("ACME", Version::PDF_2_0, 3, "https://example.org/pdf-extension"))?;
    doc.add_piece(&PagePiece::new("ACME_Layout", date, Dictionary::new().with("Columns", 2)))?;

    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/document-data.pdf");
    std::fs::write(out, doc.finish()?)?;
    println!("wrote {out}");
    Ok(())
}
