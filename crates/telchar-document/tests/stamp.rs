//! Stamps on pages of existing documents: page numbers, headers, watermarks.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use telchar_document::{
    Artifact, ArtifactSubtype, Document, DocumentBuilder, DocumentEditor, Element, Encryption, FillRule, FormBuilder,
    Metadata, PageBuilder, Rect, StampOptions, StandardType,
};
use telchar_file::IncrementalUpdate;
use telchar_syntax::{IndirectBody, Object, ObjectId, Stream};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn pages(boxes: &[(Rect, Option<Rect>, i64)]) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    for (media, crop, turn) in boxes {
        let mut page = PageBuilder::new(*media);
        if let Some(crop) = crop {
            page.set_crop_box(*crop);
        }
        page.set_rotate(*turn);
        doc.add_page(page).unwrap();
    }
    doc.finish().unwrap()
}

/// A form with the text at (x, y), on the page as it is shown.
fn text_form(editor: &mut DocumentEditor<'_, '_>, page: usize, text: &str, x: f64, y: f64) -> ObjectId {
    let font = editor.builder().add_font(INTER).unwrap();
    let (width, height) = editor.page_size(page).unwrap();
    let mut form = FormBuilder::new(Rect::from_size(width, height));
    form.draw_text(editor.builder(), font, 10.0, x, y, text).unwrap();
    editor.builder().add_form(form).unwrap()
}

/// Where the first glyph of a text begins, in default user space.
fn start_of(doc: &Document<'_>, page: usize, text: &str) -> (f64, f64) {
    let info = &doc.pages().unwrap()[page];
    let found = doc.page_text(info).unwrap();
    let glyph = found.glyphs.iter().find(|g| g.text.as_deref() == Some(text)).unwrap_or_else(|| panic!("{text}"));
    assert!(glyph.is_artifact);
    ((glyph.from.0 * 100.0).round() / 100.0, (glyph.from.1 * 100.0).round() / 100.0)
}

#[test]
fn turned_and_cropped_pages() {
    let media = Rect::from_size(200.0, 100.0);
    let crop = Rect::new(20.0, 10.0, 180.0, 90.0);
    let bytes =
        pages(&[(media, None, 0), (media, None, 90), (media, None, 180), (media, None, 270), (media, Some(crop), -90)]);
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    assert_eq!(editor.page_size(0).unwrap(), (200.0, 100.0));
    assert_eq!(editor.page_size(1).unwrap(), (100.0, 200.0));
    assert_eq!(editor.page_size(4).unwrap(), (80.0, 160.0));
    for page in 0..5 {
        let form = text_form(&mut editor, page, "X", 10.0, 10.0);
        editor.stamp_page(page, form, &StampOptions::new()).unwrap();
    }
    let out = editor.finish().unwrap();
    let doc = Document::open(&out).unwrap();
    assert!(doc.check().is_empty(), "{:?}", doc.check());
    // 10 points from the left and from the bottom as the page is shown.
    assert_eq!(start_of(&doc, 0, "X"), (10.0, 10.0));
    assert_eq!(start_of(&doc, 1, "X"), (190.0, 10.0));
    assert_eq!(start_of(&doc, 2, "X"), (190.0, 90.0));
    assert_eq!(start_of(&doc, 3, "X"), (10.0, 90.0));
    assert_eq!(start_of(&doc, 4, "X"), (30.0, 80.0));
}

#[test]
fn above_and_below() {
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    page.content().fill_rgb(1.0, 0.0, 0.0).rect(0.0, 0.0, 50.0, 50.0).fill(FillRule::NonZero);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    let mut form = FormBuilder::new(Rect::from_size(100.0, 100.0));
    form.content().rect(0.0, 0.0, 100.0, 100.0).fill(FillRule::NonZero);
    let form = editor.builder().add_form(form).unwrap();
    // The same form twice, above and below.
    editor.stamp_page(0, form, &StampOptions::new().below().artifact(None)).unwrap();
    let watermark = StampOptions::new().artifact(Some(Artifact::pagination(ArtifactSubtype::Watermark)));
    editor.stamp_page(0, form, &watermark).unwrap();
    let out = editor.finish().unwrap();
    let doc = Document::open(&out).unwrap();
    let page = &doc.pages().unwrap()[0];
    let content = String::from_utf8(doc.page_content(page).unwrap()).unwrap();
    let words: Vec<&str> = content.split_whitespace().collect();
    let first = words.iter().position(|w| *w == "Do").unwrap();
    let red = words.iter().position(|w| *w == "rg").unwrap();
    let last = words.iter().rposition(|w| *w == "Do").unwrap();
    assert!(first < red && red < last, "{content}");
    assert!(content.contains("/Artifact <</Type /Pagination /Subtype /Watermark>> BDC"), "{content}");
    // One name for one form.
    assert_eq!(content.matches("/TS1 Do").count(), 2, "{content}");
    assert!(!content.contains("/TS2"));
}

/// Replaces the content of the first page.
fn with_content(data: &[u8]) -> Vec<u8> {
    let bytes = pages(&[(Rect::from_size(100.0, 100.0), None, 0)]);
    let doc = Document::open(&bytes).unwrap();
    let page = doc.pages().unwrap()[0].id;
    let mut update = IncrementalUpdate::new(doc.file());
    let contents = update.add(Stream::new(telchar_syntax::Dictionary::new(), data.to_vec()));
    let mut dict = doc.file().get_dictionary(page).unwrap();
    dict.set("Contents", contents);
    update.set(page, IndirectBody::Object(dict.into())).unwrap();
    update.write().unwrap()
}

#[test]
fn content_that_stays_open() {
    // Scaled twice, in a text object and in marked content.
    let bytes = with_content(b"q 2 0 0 2 0 0 cm /P <<>> BDC BT");
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "X", 10.0, 10.0);
    editor.stamp_page(0, form, &StampOptions::new()).unwrap();
    let out = editor.finish().unwrap();
    let doc = Document::open(&out).unwrap();
    assert_eq!(start_of(&doc, 0, "X"), (10.0, 10.0));
    let content = doc.page_content(&doc.pages().unwrap()[0]).unwrap();
    assert!(String::from_utf8_lossy(&content).contains("ET\nEMC\nQ\nQ\n"));
}

#[test]
fn many_pages_share_a_form() {
    let bytes = pages(&[(Rect::a4(), None, 0); 3]);
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "Draft", 200.0, 400.0);
    for page in 0..3 {
        editor.stamp_page(page, form, &StampOptions::new().below()).unwrap();
    }
    let out = editor.finish().unwrap();
    let doc = Document::open(&out).unwrap();
    let forms: Vec<Object> = doc
        .pages()
        .unwrap()
        .iter()
        .map(|p| p.resources.get("XObject").unwrap().as_dictionary().unwrap().get("TS1").unwrap().clone())
        .collect();
    assert!(forms.iter().all(|f| *f == forms[0]));
    assert_eq!(start_of(&doc, 2, "D"), (200.0, 400.0));
}

#[test]
fn tagged_documents_stay_accessible() {
    let metadata = Metadata { title: Some("Tagged".into()), language: Some("en".into()), ..Metadata::default() };
    let mut doc = DocumentBuilder::pdf_ua2(&metadata).unwrap();
    let font = doc.add_font(INTER).unwrap();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let paragraph = doc.add_element(Some(root), Element::new(StandardType::P)).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    page.begin_tag(&mut doc, paragraph).unwrap();
    page.draw_text(&mut doc, font, 12.0, 20.0, 100.0, "Real content").unwrap();
    page.end_tag();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check_pdfua(), []);
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "7", 100.0, 10.0);
    let artifact = Artifact::pagination(ArtifactSubtype::PageNum);
    editor.stamp_page(0, form, &StampOptions::new().artifact(Some(artifact))).unwrap();
    let out = editor.finish().unwrap();
    let doc = Document::open(&out).unwrap();
    assert_eq!(doc.check_pdfua(), []);
    assert_eq!(start_of(&doc, 0, "7"), (100.0, 10.0));
}

#[test]
fn encrypted_documents() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    doc.set_encryption(Encryption::new("user", "owner")).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open_with_password(&bytes, "owner").unwrap();
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "Secret", 20.0, 20.0);
    editor.stamp_page(0, form, &StampOptions::new()).unwrap();
    let out = editor.finish().unwrap();
    assert!(!out.windows(6).any(|w| w == b"TS1 Do"));
    let doc = Document::open_with_password(&out, "user").unwrap();
    assert!(doc.check().is_empty(), "{:?}", doc.check());
    assert_eq!(start_of(&doc, 0, "S"), (20.0, 20.0));
}

#[test]
fn errors() {
    let bytes = pages(&[(Rect::a5(), None, 0)]);
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "X", 1.0, 1.0);
    assert!(editor.stamp_page(1, form, &StampOptions::new()).unwrap_err().message.contains("no page 1"));
    assert!(editor.page_size(1).is_err());
    let other = editor.builder().add_object(Object::Integer(1));
    assert!(editor.stamp_page(0, other, &StampOptions::new()).unwrap_err().message.contains("no form"));
    // Unreadable content is not guessed at.
    let bytes = with_content(b"1 0 0 RG (unclosed");
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "X", 1.0, 1.0);
    editor.stamp_page(0, form, &StampOptions::new()).unwrap();
    assert!(editor.finish().unwrap_err().message.contains("content of page 1 cannot be read"));
}

#[test]
fn content_that_closes_too_much() {
    // The second operator Q has no q. It shall not restore the state for the
    // stamp before the page is scaled.
    let bytes = with_content(b"q Q Q 2 0 0 2 0 0 cm");
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "X", 10.0, 10.0);
    editor.stamp_page(0, form, &StampOptions::new()).unwrap();
    let out = editor.finish().unwrap();
    assert_eq!(start_of(&Document::open(&out).unwrap(), 0, "X"), (10.0, 10.0));
}

#[test]
fn contents_in_an_array_of_its_own() {
    let bytes = with_content(b"0 0 7 7 re f");
    let doc = Document::open(&bytes).unwrap();
    let page = doc.pages().unwrap()[0].id;
    let mut dict = doc.file().get_dictionary(page).unwrap();
    let mut update = IncrementalUpdate::new(doc.file());
    let list = update.add(Object::Array(vec![dict.get("Contents").unwrap().clone()]));
    dict.set("Contents", list);
    update.set(page, IndirectBody::Object(dict.into())).unwrap();
    let bytes = update.write().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    let form = text_form(&mut editor, 0, "X", 10.0, 10.0);
    editor.stamp_page(0, form, &StampOptions::new()).unwrap();
    let out = editor.finish().unwrap();
    let doc = Document::open(&out).unwrap();
    assert_eq!(doc.check(), []);
    let page = &doc.pages().unwrap()[0];
    assert!(String::from_utf8_lossy(&doc.page_content(page).unwrap()).contains("0 0 7 7 re f"));
    let Some(Object::Array(items)) = page.dict.get("Contents") else { panic!("{:?}", page.dict) };
    for item in items {
        assert!(matches!(doc.file().get(item.as_reference().unwrap()).unwrap(), Some(IndirectBody::Stream(_))));
    }
}
