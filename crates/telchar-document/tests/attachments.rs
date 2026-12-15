#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Embedded files, associated files and file attachment annotations in
//! complete documents (ISO 32000-2 7.11, 14.13, 12.5.6.15).

use telchar_document::{
    Access, AttachedFile, AttachmentIcon, Document, DocumentBuilder, Element, Encryption, EncryptionAlgorithm,
    FileAttachment, FillRule, FormBuilder, ImageSource, PageBuilder, Rect, Relationship, StandardType, XrefMode,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Dictionary, ErrorKind, Object, ObjectId, PdfDate, PdfString};

fn date() -> PdfDate {
    PdfDate::utc(2026, 12, 15, 8, 30, 0).unwrap()
}

fn csv() -> AttachedFile {
    AttachedFile::embedded("data.csv", "a,b\n1,2\n").with_media_type("text/csv").with_modified(date())
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(100.0, 100.0))
}

#[test]
fn attachments_round_trip() {
    let mut doc = DocumentBuilder::new();
    let long = vec![b'x'; 100_000];
    let file = csv().with_description("Zahlen für 2026").with_created(date()).with_relationship(Relationship::Data);
    let file = doc.add_file(&file).unwrap();
    doc.attach_file("zahlen-ü.csv", file).unwrap();
    let unknown = doc.add_file(&AttachedFile::embedded("größe/1.bin", long.clone())).unwrap();
    doc.attach_file("a", unknown).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert!(bytes.len() < 10_000, "embedded files are compressed");

    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let files = doc.attachments().unwrap();
    assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["a", "zahlen-ü.csv"]);
    let (_, first) = &files[0];
    assert_eq!((first.name.as_str(), first.media_type.as_deref()), ("größe\\/1.bin", Some("application/octet-stream")));
    assert_eq!(first.relationship, Relationship::Unspecified);
    assert_eq!(doc.file_data(first).unwrap().unwrap(), long);
    let (_, second) = &files[1];
    assert_eq!(second.description.as_deref(), Some("Zahlen für 2026"));
    assert_eq!((second.created, second.modified, second.size), (Some(date()), Some(date()), Some(8)));
    assert_eq!((second.media_type.as_deref(), &second.relationship), (Some("text/csv"), &Relationship::Data));
}

#[test]
fn many_attachments_need_a_tree() {
    let mut doc = DocumentBuilder::new();
    for i in (0..200).rev() {
        let file = doc.add_file(&AttachedFile::embedded(format!("{i}.txt"), i.to_string())).unwrap();
        doc.attach_file(&format!("{i:03}"), file).unwrap();
    }
    doc.add_named_destination("start", telchar_document::Destination::page_top(0, 100.0));
    let script = Dictionary::new().with("Names", Object::Array(vec![]));
    doc.set_catalog_entry("Names", Dictionary::new().with("JavaScript", script)).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let files = doc.attachments().unwrap();
    assert_eq!(files.len(), 200);
    assert_eq!((files[42].0.as_str(), files[42].1.name.as_str()), ("042", "42.txt"));
    assert_eq!(doc.named_destinations().unwrap().len(), 1, "other name trees are kept");
    assert!(doc.catalog().get_dictionary("Names").unwrap().contains_key("JavaScript"));
}

#[test]
fn associations_with_every_kind_of_object() {
    let mut doc = DocumentBuilder::new();
    let file = doc.add_file(&csv().with_relationship(Relationship::Source)).unwrap();
    let reference = doc.add_file(&AttachedFile::external("../data/a.csv")).unwrap();
    doc.associate_file(file).unwrap();
    let pixel = ImageSource::Raw(Image::new(1, 1, ColorSpace::Gray, 8, vec![0]).unwrap());
    let image = doc.add_image(&pixel).unwrap();
    doc.associate_file_with(image, file).unwrap();
    doc.associate_file_with(image, reference).unwrap();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let figure = Element::new(StandardType::Figure).with_alt("Chart").with_file(file);
    let figure = doc.add_element(Some(root), figure).unwrap();
    let annotation = doc.add_element(Some(root), StandardType::Annot).unwrap();
    let mut page = page();
    page.associate_file(file).associate_file(reference);
    page.begin_tag(&mut doc, figure).unwrap();
    page.begin_associated_files(&doc, &[file]).unwrap().draw_image(image, 0.0, 0.0, 50.0, 50.0);
    page.end_associated_files().end_tag();
    let icon = FileAttachment::new(Rect::from_size(20.0, 20.0), file).with_contents("The data");
    page.add_tagged_file_attachment(&mut doc, annotation, icon).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();

    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let names =
        |d: &Dictionary| -> Vec<String> { doc.associated_files(d).unwrap().into_iter().map(|f| f.name).collect() };
    assert_eq!(names(doc.catalog()), ["data.csv"]);
    let page = &doc.pages().unwrap()[0];
    assert_eq!(names(&page.dict), ["data.csv", "../data/a.csv"]);
    assert_eq!(doc.file_annotations(page).unwrap()[0].1.name, "data.csv");
    let dictionaries: Vec<Dictionary> =
        doc.file().object_ids().filter_map(|id| doc.file().get(id).unwrap()?.dictionary().cloned()).collect();
    let find = |key: &str, value: &str| {
        dictionaries.iter().find(|d| d.get_name(key).is_some_and(|n| *n == value) && d.contains_key("AF")).unwrap()
    };
    assert_eq!(names(find("S", "Figure")), ["data.csv"]);
    assert_eq!(names(find("Subtype", "Image")), ["data.csv", "../data/a.csv"]);
    let content = String::from_utf8(doc.page_content(page).unwrap()).unwrap();
    assert!(content.contains("/AF /MC1 BDC"), "{content}");
    let lists = page.resources.get_dictionary("Properties").unwrap();
    assert_eq!(lists.get_array("MC1").unwrap().len(), 1, "an array of file specifications");
}

/// A refused name does not replace the attachment that has it.
#[test]
fn names_are_not_replaced() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(page()).unwrap();
    for (index, data) in ["first", "second"].into_iter().enumerate() {
        let file = doc.add_file(&AttachedFile::embedded("a.txt", data)).unwrap();
        assert_eq!(doc.attach_file("a", file).is_err(), index == 1);
    }
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    let files = read.attachments().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(read.file_data(&files[0].1).unwrap().unwrap(), b"first");
}

#[test]
fn requirements_for_writing() {
    let mut doc = DocumentBuilder::new();
    let undated = doc.add_file(&AttachedFile::embedded("a", "")).unwrap();
    assert!(doc.associate_file(undated).unwrap_err().message.contains("modification date"));
    let image = doc.add_object(Dictionary::new());
    assert!(doc.associate_file_with(image, undated).is_err());
    let external = doc.add_file(&AttachedFile::url("https://example.com/a.csv")).unwrap();
    assert!(doc.attach_file("x", external).is_err(), "not embedded");
    let number = doc.add_object(Object::from(1));
    assert!(doc.associate_file_with(number, external).is_err());
    doc.attach_file("a", undated).unwrap();
    let other = doc.add_file(&AttachedFile::embedded("other.txt", "other")).unwrap();
    assert!(doc.attach_file("a", other).is_err(), "names are unique");
    for wrong in ["text", "", "text/", "text/plain; charset=utf-8", "text/a b", "text/ä"] {
        assert!(doc.add_file(&AttachedFile::embedded("a", "").with_media_type(wrong)).is_err(), "{wrong}");
    }
    assert!(doc.add_file(&AttachedFile::external("a").with_media_type("text/plain")).is_err());
    let payload = AttachedFile::embedded("a", "").with_relationship(Relationship::EncryptedPayload);
    assert!(doc.add_file(&payload).unwrap_err().message.contains("set_encrypted_payload"));

    // Associations that only show up when the page or document is finished.
    let mut page = page();
    page.associate_file(undated);
    assert!(doc.add_page(page).is_err());
    let root = doc.add_element(None, StandardType::Document).unwrap();
    doc.element_mut(root).unwrap().files.push(undated);
    assert!(doc.finish().is_err());

    let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
    let file = old.add_file(&csv()).unwrap();
    old.attach_file("a", file).unwrap();
    assert!(old.associate_file(file).is_err(), "PDF 2.0");
    old.add_page(PageBuilder::new(Rect::from_size(10.0, 10.0))).unwrap();
    let bytes = old.finish().unwrap();
    assert_eq!(Document::open(&bytes).unwrap().check(), vec![]);

    let mut doc = DocumentBuilder::new();
    let id = doc.add_file(&csv()).unwrap();
    doc.attach_file("a", id).unwrap();
    doc.set_catalog_entry("Names", Dictionary::new().with("EmbeddedFiles", Dictionary::new())).unwrap();
    assert!(doc.finish().is_err(), "two sources of the name tree");
}

#[test]
fn icons() {
    let mut doc = DocumentBuilder::new();
    let file = doc.add_file(&csv()).unwrap();
    let mut p = page();
    for icon in [AttachmentIcon::Graph, AttachmentIcon::PushPin, AttachmentIcon::Paperclip, AttachmentIcon::Tag] {
        p.add_file_attachment(FileAttachment::new(Rect::from_size(20.0, 20.0), file).with_icon(icon));
        p.add_file_attachment(FileAttachment::new(Rect::from_size(10.0, 10.0), file).with_icon(icon));
    }
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), vec![]);
    assert_eq!(read.file_annotations(&read.pages().unwrap()[0]).unwrap().len(), 8);
    let forms = read.file().object_ids().filter(|id| {
        let dict = read.file().get(*id).unwrap().unwrap().dictionary().cloned();
        dict.is_some_and(|d| d.get_name("Subtype").is_some_and(|s| *s == "Form"))
    });
    assert_eq!(forms.count(), 4, "appearances are shared");

    let mut doc = DocumentBuilder::new();
    let file = doc.add_file(&csv()).unwrap();
    let mut p = page();
    p.add_file_attachment(FileAttachment::new(Rect::from_size(0.0, 20.0), file));
    doc.add_page(p).unwrap();
    assert!(doc.finish().is_err(), "empty rectangle");
}

type Edit<'e> = &'e dyn Fn(&mut IncrementalUpdate<'_, '_>, &mut Dictionary);

/// Files that Telchar would not write.
#[test]
fn diagnostics() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(page()).unwrap();
    let base = doc.finish().unwrap();
    let one = |text: &str, change: Edit<'_>| {
        let file = PdfFile::parse(&base).unwrap();
        let root = file.root().unwrap();
        let mut catalog = file.get_dictionary(root).unwrap();
        let mut update = IncrementalUpdate::new(&file);
        change(&mut update, &mut catalog);
        update.set(root, catalog).unwrap();
        let bytes = update.write().unwrap();
        let found: Vec<String> = Document::open(&bytes).unwrap().check().iter().map(ToString::to_string).collect();
        assert!(found.iter().any(|m| m.contains(text)), "{text}: {found:?}");
    };
    let spec = |stream: ObjectId| {
        Dictionary::new()
            .with("Type", Object::name("Filespec"))
            .with("UF", PdfString::literal("a"))
            .with("EF", Dictionary::new().with("F", stream))
    };
    let stream = |params: Dictionary| {
        let dict = Dictionary::new().with("Type", Object::name("EmbeddedFile")).with("Params", params);
        telchar_syntax::Stream::new(dict, b"abc".to_vec())
    };
    one("not the stated Size", &|u, _| {
        let s = u.add(stream(Dictionary::new().with("Size", 4)));
        u.add(spec(s));
    });
    one("CheckSum", &|u, _| {
        let s = u.add(stream(Dictionary::new().with("CheckSum", PdfString::hex([0; 16]))));
        u.add(spec(s));
    });
    for text in ["shall have a Subtype", "shall have a ModDate"] {
        one(text, &|u, c| {
            let s = u.add(stream(Dictionary::new()));
            let file = u.add(spec(s));
            c.set("AF", Object::Array(vec![file.into()]));
        });
    }
    one("AF of object", &|_, c| c.set("AF", 7));
    one("file specification dictionaries only", &|_, c| {
        c.set("AF", Object::Array(vec![PdfString::literal("a").into()]));
    });
    one("neither UF nor F", &|u, _| {
        let s = u.add(stream(Dictionary::new()));
        let mut d = spec(s);
        d.remove(b"UF");
        u.add(d);
    });
    one("not a stream", &|u, _| {
        let s = u.add(Dictionary::new());
        u.add(spec(s));
    });
    one("EP entry", &|u, _| {
        let s = u.add(stream(Dictionary::new()));
        u.add(spec(s).with("AFRelationship", Object::name("EncryptedPayload")));
    });
    one("file specification shall be a string", &|_, c| {
        let tree = Dictionary::new().with("Names", Object::Array(vec![PdfString::literal("a").into(), 1.into()]));
        c.set("Names", Dictionary::new().with("EmbeddedFiles", tree));
    });
}

#[test]
fn encryption_of_attachments_only() {
    for algorithm in [EncryptionAlgorithm::Aes256Cbc, EncryptionAlgorithm::Aes256Gcm] {
        for mode in [XrefMode::Table, XrefMode::ObjectStreams] {
            let mut doc = DocumentBuilder::new();
            doc.set_compress(false);
            doc.set_xref_mode(mode).unwrap();
            let encryption = Encryption::new("user", "owner").with_algorithm(algorithm).with_only_embedded_files();
            doc.set_encryption(encryption).unwrap();
            doc.set_metadata(&telchar_document::Metadata { title: Some("Plain".into()), ..Default::default() })
                .unwrap();
            let file = doc.add_file(&csv()).unwrap();
            doc.attach_file("data", file).unwrap();
            let mut p = page();
            p.content().rect(12.0, 34.0, 5.0, 6.0).fill(FillRule::NonZero);
            doc.add_page(p).unwrap();
            let bytes = doc.finish().unwrap();
            let contains = |text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
            assert!(contains("12 34 5 6 re"), "the page is readable");
            assert!(contains("<dc:title>"), "the metadata is readable");
            assert!(!contains("a,b\n1,2"), "the file is not");

            assert_eq!(Document::open(&bytes).unwrap_err().kind, ErrorKind::InvalidPassword);
            for password in ["user", "owner"] {
                let doc = Document::open_with_password(&bytes, password).unwrap();
                assert_eq!(doc.check(), vec![]);
                let files = doc.attachments().unwrap();
                assert_eq!(doc.file_data(&files[0].1).unwrap().unwrap(), b"a,b\n1,2\n");
            }

            // Other writers let readers open the document without password.
            let open = ask_for_files_only(&bytes);
            let doc = Document::open(&open).unwrap();
            assert_eq!(doc.file().encryption().unwrap().access, Access::Locked);
            assert_eq!(doc.check(), vec![]);
            let files = doc.attachments().unwrap();
            assert_eq!((files[0].1.name.as_str(), files[0].1.size), ("data.csv", Some(8)));
            assert_eq!(doc.file_data(&files[0].1).unwrap_err().kind, ErrorKind::InvalidPassword);
            let wrong = Document::open_with_password(&open, "wrong").unwrap_err();
            assert_eq!(wrong.kind, ErrorKind::InvalidPassword);
            let doc = Document::open_with_password(&open, "user").unwrap();
            assert_eq!(doc.file_data(&files[0].1).unwrap().unwrap(), b"a,b\n1,2\n");
        }
    }
}

/// Replaces the `AuthEvent` of the crypt filter.
fn ask_for_files_only(bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let at = out.windows(8).position(|w| w == b"/DocOpen").unwrap();
    out[at..at + 8].copy_from_slice(b"/EFOpen ");
    out
}

#[test]
fn updates_of_locked_files() {
    let mut doc = DocumentBuilder::new();
    doc.set_encryption(Encryption::new("user", "owner").with_only_embedded_files()).unwrap();
    let file = doc.add_file(&csv()).unwrap();
    doc.attach_file("data", file).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = ask_for_files_only(&doc.finish().unwrap());
    let parsed = PdfFile::parse(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(&parsed);
    update.add(Dictionary::new().with("Title", PdfString::literal("plain")));
    assert!(PdfFile::parse(&update.write().unwrap()).is_ok(), "nothing to encrypt");
    let dict = Dictionary::new().with("Type", Object::name("EmbeddedFile"));
    update.add(telchar_syntax::Stream::new(dict, vec![1]));
    assert_eq!(update.write().unwrap_err().kind, ErrorKind::InvalidPassword);
}

#[test]
fn files_in_updates_and_forms() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(page()).unwrap();
    let base = doc.finish().unwrap();
    let parsed = PdfFile::parse(&base).unwrap();
    let mut update = IncrementalUpdate::new(&parsed);
    let mut source = DocumentBuilder::new();
    let file = source.add_file(&csv()).unwrap();
    let form = source.add_form(FormBuilder::new(Rect::from_size(1.0, 1.0))).unwrap();
    source.associate_file_with(form, file).unwrap();
    let form = source.copy_to_update(form, &mut update).unwrap();
    let bytes = update.write().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let dict = doc.file().get_dictionary(form).unwrap();
    let files = doc.associated_files(&dict).unwrap();
    assert_eq!(doc.file_data(&files[0]).unwrap().unwrap(), b"a,b\n1,2\n");
}
