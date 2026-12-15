#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Encrypted documents through the document API (7.6).

use telchar_document::{
    Access, Document, DocumentBuilder, Encryption, EncryptionAlgorithm, FillRule, Metadata, OutlineItem, PageBuilder,
    Permissions, Rect, Target, XrefMode, parse_content,
};
use telchar_syntax::ErrorKind;

fn build(encryption: Option<Encryption>, mode: XrefMode) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    doc.set_xref_mode(mode).unwrap();
    if let Some(encryption) = encryption {
        doc.set_encryption(encryption).unwrap();
    }
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    page.content().fill_rgb(1.0, 0.0, 0.0).rect(0.0, 0.0, 50.0, 50.0).fill(FillRule::NonZero);
    page.add_link(Rect::new(0.0, 0.0, 50.0, 50.0), Target::Uri("https://example.com/".into()));
    doc.add_page(page).unwrap();
    doc.set_outline(vec![OutlineItem::new("Überschrift", Target::Uri("https://example.com/".into()))]);
    doc.set_metadata(&Metadata { title: Some("Title".into()), ..Metadata::default() }).unwrap();
    doc.finish().unwrap()
}

#[test]
fn encrypted_documents_read_like_plain_ones() {
    for mode in [XrefMode::Table, XrefMode::ObjectStreams] {
        let plain = build(None, mode);
        let plain = Document::open(&plain).unwrap();
        assert!(plain.file().encryption().is_none());
        for algorithm in [EncryptionAlgorithm::Aes256Cbc, EncryptionAlgorithm::Aes256Gcm] {
            for plain_metadata in [false, true] {
                let mut encryption =
                    Encryption::new("user", "owner").with_algorithm(algorithm).with_permissions(Permissions::NONE);
                if plain_metadata {
                    encryption = encryption.with_plain_metadata();
                }
                let bytes = build(Some(encryption), mode);
                assert_eq!(Document::open(&bytes).unwrap_err().kind, ErrorKind::InvalidPassword);
                let doc = Document::open_with_password(&bytes, "user").unwrap();
                assert_eq!(doc.check(), vec![]);
                let info = doc.file().encryption().unwrap();
                assert_eq!((info.access, info.allowed()), (Access::User, Permissions::NONE));
                assert_eq!(doc.outline().unwrap(), plain.outline().unwrap());
                let (page, plain_page) = (&doc.pages().unwrap()[0], &plain.pages().unwrap()[0]);
                let content = doc.page_content(page).unwrap();
                assert_eq!(content, plain.page_content(plain_page).unwrap());
                assert_eq!(parse_content(&content).unwrap().len(), 3);
                assert_eq!(doc.metadata_xml().unwrap(), plain.metadata_xml().unwrap());
            }
        }
    }
}
