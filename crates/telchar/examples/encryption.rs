//! Generates two encrypted files with the user password "user" and the owner
//! password "owner":
//!
//! - `examples/output/encrypted.pdf`: AES-256-CBC with object streams and
//!   readable metadata; printing and copying are permitted;
//! - `examples/output/encrypted-gcm.pdf`: AES-256-GCM (ISO/TS 32003).
//!
//! `tools/verify_encryption.py` checks them with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{DocumentBuilder, FillRule, Metadata, OutlineItem, PageBuilder, Rect, Target, XrefMode};
use telchar::file::{Encryption, EncryptionAlgorithm, Permissions, Random};

fn document(encryption: Encryption, mode: XrefMode) -> telchar::Result<Vec<u8>> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let mut doc = DocumentBuilder::new();
    doc.set_xref_mode(mode)?;
    doc.set_encryption(encryption)?;
    let inter = doc.add_font(std::fs::read(font_path)?)?;
    let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
    page.content().fill_rgb(0.1, 0.4, 0.3).rect(0.0, 0.0, 300.0, 60.0).fill(FillRule::NonZero).fill_gray(0.0);
    page.draw_text(&mut doc, inter, 20.0, 30.0, 140.0, "Streng geheim")?;
    let width = page.draw_text(&mut doc, inter, 10.0, 30.0, 100.0, "https://example.com/geheim")?;
    let uri = Target::Uri("https://example.com/geheim".into());
    page.add_link(Rect::new(30.0, 96.0, 30.0 + width, 112.0), uri);
    let first = doc.add_page(page)?;
    let top = Target::Destination(telchar::document::Destination::page_top(first, 200.0));
    doc.set_outline(vec![OutlineItem::new("Geheimes Kapitel", top)]);
    doc.set_metadata(&Metadata { title: Some("Encrypted example".into()), ..Metadata::default() })?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    // Fixed seeds keep the files in the repository reproducible. Real
    // applications shall leave `with_random` out, so that keys come from the
    // operating system.
    let encryption = |seed: &[u8]| Encryption::new("user", "owner").with_random(Random::from_seed(seed));
    let permissions = Permissions { print: true, print_high_quality: true, copy: true, ..Permissions::NONE };
    let cbc = encryption(b"example 1").with_permissions(permissions).with_plain_metadata();
    let gcm = encryption(b"example 2").with_algorithm(EncryptionAlgorithm::Aes256Gcm);
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output");
    for (name, encryption, mode) in
        [("encrypted.pdf", cbc, XrefMode::ObjectStreams), ("encrypted-gcm.pdf", gcm, XrefMode::Table)]
    {
        let bytes = document(encryption, mode)?;
        std::fs::write(out.join(name), &bytes)?;
        println!("wrote {} ({} bytes)", out.join(name).display(), bytes.len());
    }
    Ok(())
}
