//! Generates `examples/output/collection.pdf`, the documents of a project as
//! a collection (portfolio) with fields, folders and thumbnails, and
//! `examples/output/wrapper.pdf`, an unencrypted document that tells readers
//! how to open the encrypted one inside of it.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    AttachedFile, Collection, CollectionColors, CollectionField, CollectionFieldKind, CollectionItem, CollectionLayout,
    CollectionSplit, CollectionView, DocumentBuilder, EncryptedPayload, Folder, ImageSource, Metadata, PageBuilder,
    Rect,
};
use telchar::file::{Encryption, Random};
use telchar::images::{ColorSpace, Image};
use telchar::syntax::PdfDate;

const FONT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");

/// A document with one page of text.
fn page(title: &str, lines: &[&str]) -> telchar::Result<DocumentBuilder> {
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(FONT)?)?;
    doc.set_metadata(&Metadata { title: Some(title.into()), ..Metadata::default() })?;
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_text(&mut doc, inter, 20.0, 45.0, 520.0, title)?;
    for (index, line) in lines.iter().enumerate() {
        page.draw_text(&mut doc, inter, 11.0, 45.0, 490.0 - 18.0 * index as f64, line)?;
    }
    doc.add_page(page)?;
    Ok(doc)
}

fn collection() -> telchar::Result<Vec<u8>> {
    let day = |day| PdfDate::utc(2026, 7, day, 9, 0, 0);
    let mut doc = page(
        "Documents of the project",
        &["This file is a collection of documents with folders.", "Open the list of attachments to see them."],
    )?;
    let mut thumbnail = |color: [u8; 3]| -> telchar::Result<_> {
        let data: Vec<u8> = (0..32 * 45).flat_map(|_| color).collect();
        doc.add_image(&ImageSource::Raw(Image::new(32, 45, ColorSpace::Rgb, 8, data)?))
    };
    let (blue, green) = (thumbnail([60, 110, 200])?, thumbnail([70, 160, 90])?);

    let root = doc.add_folder(None, Folder::new("Project"))?;
    let plans = Folder::new("Plans").with_description("Drawings and dates").with_item("state", "open");
    let plans = doc.add_folder(Some(root), plans.with_created(day(1)?).with_thumbnail(blue))?;
    let mails = doc.add_folder(Some(root), Folder::new("Mails"))?;
    let old = doc.add_folder(Some(mails), Folder::new("2025"))?;

    let schedule = page("Schedule", &["Everything will be ready in time."])?.finish()?;
    let files = [
        (
            plans,
            AttachedFile::embedded("Schedule.pdf", schedule)
                .with_media_type("application/pdf")
                .with_description("When things happen")
                .with_thumbnail(green)
                .with_item("state", "approved")
                .with_item("version", 3),
            3,
        ),
        (
            mails,
            AttachedFile::embedded("Lunch.txt", "Let's have lunch on Friday!")
                .with_media_type("text/plain")
                .with_item("state", CollectionItem::from("answered").with_prefix("\u{2713} "))
                .with_item("received", day(5)?),
            5,
        ),
        (old, AttachedFile::embedded("Grüße.txt", "Frohes Fest!").with_media_type("text/plain"), 2),
        (root, AttachedFile::embedded("Costs.csv", "item,cost\nlunch,12\n").with_media_type("text/csv"), 8),
    ];
    let mut initial = None;
    for (folder, file, modified) in files {
        let file = doc.add_file(&file.with_modified(day(modified)?))?;
        doc.attach_file_in(folder, file)?;
        initial.get_or_insert(file);
    }
    let field = CollectionField::new;
    let collection = Collection::new()
        .with_field("name", field(CollectionFieldKind::FileName, "Name"))
        .with_field("state", field(CollectionFieldKind::Text, "State").editable())
        .with_field("version", field(CollectionFieldKind::Number, "Version"))
        .with_field("received", field(CollectionFieldKind::Date, "Received"))
        .with_field("modified", field(CollectionFieldKind::Modified, "Modified"))
        .with_field("size", field(CollectionFieldKind::Size, "Size").hidden())
        .with_view(CollectionView::Navigator(vec![CollectionLayout::Tree, CollectionLayout::Details]))
        .with_initial_file(initial.unwrap())
        .with_split(CollectionSplit::Vertical(Some(35.0)))
        .with_colors(CollectionColors { background: Some([0.95, 0.96, 1.0]), ..CollectionColors::default() })
        .sorted_by("modified", false)
        .sorted_by("name", true);
    doc.set_collection(collection)?;
    doc.finish()
}

fn wrapper() -> telchar::Result<Vec<u8>> {
    let mut secret = page("Secret", &["This page was encrypted."])?;
    // Real applications use random numbers of the system, the default.
    secret.set_encryption(Encryption::new("secret", "owner").with_random(Random::from_seed(b"example wrapper")))?;
    let mut doc = page(
        "This document is protected",
        &[
            "Your program shows this page because it cannot open the",
            "encrypted document in this file. It needs support for",
            "AES-256 encryption with a password (ISO 32000-2).",
        ],
    )?;
    let payload = EncryptedPayload::new(secret.finish()?, "Standard", PdfDate::utc(2026, 7, 1, 9, 0, 0)?);
    doc.set_encrypted_payload(&payload)?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output");
    std::fs::create_dir_all(dir)?;
    for (name, bytes) in [("collection.pdf", collection()?), ("wrapper.pdf", wrapper()?)] {
        std::fs::write(format!("{dir}/{name}"), &bytes)?;
        println!("wrote {name} ({} bytes)", bytes.len());
    }
    Ok(())
}
