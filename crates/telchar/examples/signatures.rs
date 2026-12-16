//! Generates signed files with the test keys in `tests/fixtures/pki`:
//!
//! - `examples/output/signed.pdf`: an author certifies a contract and allows
//!   others to sign, a second person signs a prepared field; then validation
//!   data and a document time-stamp are added for long-term validation;
//! - `examples/output/signed-encrypted.pdf`: an Ed25519 signature in an
//!   encrypted file with integrity protection (ISO/TS 32004); the user
//!   password is "user", the owner password "owner".
//! - `examples/output/signed-rules.pdf`: an application form whose signature
//!   field has seed values; the signature follows them, and afterwards a page
//!   is made from a template and validation data is added.
//!
//! `tools/verify_signatures.py` and `tools/verify_signing_rules.py` check them with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    AllowedChanges, Annotation, AuthenticationMethod, CertificateSeed, Document, DocumentBuilder, Encryption, FillRule,
    FormBuilder, NoteIcon, PageBuilder, Rect, ResourceKind, Seed, SeedPurpose, SeedValues, SignatureFormat,
    SignatureOptions, VerificationOptions,
};
use telchar::file::{Hash, Random};
use telchar::pki::chain::Store;
use telchar::pki::cms::{KeySigner, SignaturePolicy};
use telchar::pki::revocation::RevocationList;
use telchar::pki::tsp::LocalAuthority;
use telchar::pki::{Certificate, Time};
use telchar::syntax::ObjectId;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
const FIELD: (f64, f64) = (200.0, 60.0);

fn pki(name: &str) -> Vec<u8> {
    std::fs::read(format!("{ROOT}tests/fixtures/pki/{name}")).unwrap()
}

fn certificate(name: &str) -> Result<Certificate> {
    Ok(Certificate::from_pem(&String::from_utf8(pki(name))?)?.remove(0))
}

// Fixed seeds and times keep the files in the repository reproducible. Real
// applications use `Random::from_system` and the current time.
fn signer(name: &str) -> Result<KeySigner> {
    let (key, own) = (String::from_utf8(pki(&format!("{name}.key")))?, String::from_utf8(pki(&format!("{name}.pem")))?);
    Ok(KeySigner::from_pem(&key, &own, Random::from_seed(name.as_bytes()))?.with_chain(vec![certificate("ca.pem")?]))
}

fn time(hour: u32) -> Time {
    Time::from_utc([2026, 12, 1, hour, 0, 0]).unwrap()
}

/// A local time-stamp authority. Real ones are asked over HTTP by the
/// application; a closure that sends the request is enough.
fn authority(hour: u32) -> Result<LocalAuthority<KeySigner>> {
    Ok(LocalAuthority::new(signer("tsa")?, "1.3.6.1.4.1.99999.1", u64::from(hour), move || time(hour))?)
}

fn font(doc: &mut DocumentBuilder) -> Result<telchar::document::FontId> {
    Ok(doc.add_font(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)?)
}

/// What a signature field shows.
fn appearance(lines: &[&str]) -> Result<(DocumentBuilder, ObjectId)> {
    let mut doc = DocumentBuilder::new();
    let inter = font(&mut doc)?;
    let mut form = FormBuilder::new(Rect::from_size(FIELD.0, FIELD.1));
    let name = form.resources().add(ResourceKind::Font, doc.font_object(inter)?);
    form.content().fill_rgb(0.9, 0.95, 1.0).rect(0.0, 0.0, FIELD.0, FIELD.1).fill(FillRule::NonZero).fill_gray(0.0);
    for (i, line) in lines.iter().enumerate() {
        let text = doc.shape(inter, line)?;
        let y = FIELD.1 - 18.0 - 14.0 * i as f64;
        form.content().begin_text().font(&name, 10.0).move_text(8.0, y).show(&text).end_text();
    }
    let form = doc.add_form(form)?;
    Ok((doc, form))
}

fn contract() -> Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let inter = font(&mut doc)?;
    let mut page = PageBuilder::new(Rect::from_size(500.0, 300.0));
    page.draw_text(&mut doc, inter, 24.0, 30.0, 240.0, "Vertrag")?;
    page.draw_text(&mut doc, inter, 11.0, 30.0, 200.0, "Both parties sign this contract digitally.")?;
    page.add_signature_field(&mut doc, "Author", Rect::new(30.0, 60.0, 30.0 + FIELD.0, 60.0 + FIELD.1), None)?;
    page.add_signature_field(&mut doc, "Partner", Rect::new(260.0, 60.0, 260.0 + FIELD.0, 60.0 + FIELD.1), None)?;
    doc.add_page(page)?;
    Ok(doc.finish()?)
}

fn signed() -> Result<Vec<u8>> {
    let contract = contract()?;
    let (content, form) = appearance(&["Signed by the author", "Reason: I am the author"])?;
    let mut tsa = authority(10)?;
    let options = SignatureOptions::new()
        .field("Author")
        .appearance(content, form)
        .certify(AllowedChanges::FillForms)
        .reason("I am the author")
        .location("Köln")
        .time(time(10))
        .time_stamp(&mut tsa)
        .random(Random::from_seed(b"example author"));
    let certified = Document::open(&contract)?.sign(&mut signer("rsa")?, options)?;

    let (content, form) = appearance(&["Signed by the partner"])?;
    let mut tsa = authority(11)?;
    let options = SignatureOptions::new()
        .field("Partner")
        .appearance(content, form)
        .time(time(11))
        .time_stamp(&mut tsa)
        .random(Random::from_seed(b"example partner"));
    let both = Document::open(&certified)?.sign(&mut signer("p384")?, options)?;

    // The application obtains revocation data from the addresses in the
    // certificates. Here it is read from files.
    let lists = [pki("ca.crl"), pki("root.crl")];
    let lists = lists.iter().map(|l| RevocationList::from_der(l)).collect::<std::result::Result<Vec<_>, _>>()?;
    let store = Store { trusted: vec![certificate("root.pem")?], lists, ..Store::default() };
    let random = |seed: &[u8]| Some(Random::from_seed(seed));
    let data = Document::open(&both)?.add_validation_data(&store, time(12), random(b"example data"))?;
    Ok(Document::open(&data)?.add_document_time_stamp(&mut authority(13)?, random(b"example stamp"))?)
}

fn encrypted() -> Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    doc.set_encryption(Encryption::new("user", "owner").with_mac().with_random(Random::from_seed(b"example mac")))?;
    let inter = font(&mut doc)?;
    let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
    page.draw_text(&mut doc, inter, 20.0, 30.0, 140.0, "Streng geheim")?;
    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let options = SignatureOptions::new().reason("secret").time(time(10)).random(Random::from_seed(b"example ed"));
    Ok(Document::open_with_password(&bytes, "owner")?.sign(&mut signer("ed25519")?, options)?)
}

/// What the author demands of the signature: the object identifier of the
/// rules is one for tests.
fn seeds() -> Result<SeedValues> {
    let text = |text: &str| text.to_owned();
    Ok(SeedValues {
        formats: Some(Seed::required(vec![text("adbe.pkcs7.detached")])),
        digests: Some(Seed::required(vec![Hash::Sha256, Hash::Sha384, Hash::Sha512])),
        version: Some(Seed::required(3)),
        certificate: Some(CertificateSeed {
            issuers: Some(Seed::required(vec![certificate("root.pem")?])),
            names: Some(Seed::required(vec![(text("O"), text("Telchar Test"))])),
            key_usages: Some(Seed::required(vec![text("1")])),
            url: Some(Seed::suggested(text("https://example.org/certificates"))),
            signature_policy: Some(policy()),
            ..CertificateSeed::default()
        }),
        reasons: Some(Seed::required(vec![text("Ich beantrage die Aufnahme"), text("I apply for membership")])),
        purpose: Some(SeedPurpose::Certification(AllowedChanges::FillForms)),
        time_stamp: Some(Seed::required(text("https://example.org/tsa"))),
        attestations: Some(Seed::suggested(vec![text("The note does not change the application.")])),
        revocation_data: Some(Seed::required(true)),
        ..SeedValues::default()
    })
}

fn policy() -> SignaturePolicy {
    let digest = Hash::Sha256.digest(b"The rules of the example");
    SignaturePolicy { id: "1.3.6.1.4.1.99999.2".into(), digest: Some((Hash::Sha256, digest)) }
}

fn rules() -> Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let inter = font(&mut doc)?;
    let mut page = PageBuilder::new(Rect::from_size(500.0, 300.0));
    page.draw_text(&mut doc, inter, 24.0, 30.0, 240.0, "Aufnahmeantrag")?;
    page.draw_text(&mut doc, inter, 11.0, 30.0, 200.0, "The field below says what the signature shall be like.")?;
    page.add_annotation(&mut doc, Annotation::note(440.0, 260.0, NoteIcon::Help).with_contents("Sign below"))?;
    page.add_signature_field(&mut doc, "Applicant", Rect::new(30.0, 60.0, 30.0 + FIELD.0, 60.0 + FIELD.1), None)?;
    doc.set_seed_values("Applicant", &seeds()?)?;
    doc.add_page(page)?;
    let mut sheet = PageBuilder::new(Rect::from_size(500.0, 300.0));
    sheet.draw_text(&mut doc, inter, 24.0, 30.0, 240.0, "Anlage")?;
    doc.add_template("Anlage", sheet)?;
    let form = doc.finish()?;

    let lists = [pki("ca.crl"), pki("root.crl")];
    let lists = lists.iter().map(|l| RevocationList::from_der(l)).collect::<std::result::Result<Vec<_>, _>>()?;
    let store = Store { trusted: vec![certificate("root.pem")?], lists, ..Store::default() };
    let (content, appearance) = appearance(&["Signed by the applicant"])?;
    let mut tsa = authority(10)?;
    let options = SignatureOptions::new()
        .field("Applicant")
        .appearance(content, appearance)
        .format(SignatureFormat::Pkcs7)
        .certify(AllowedChanges::FillForms)
        .attestation("The note does not change the application.")
        .reason("I apply for membership")
        .policy(policy())
        .revocation_data(&store)
        .application("Telchar-Beispiel", "1.0")
        .authenticated(AuthenticationMethod::Pin, 5)
        .time(time(10))
        .time_stamp(&mut tsa)
        .random(Random::from_seed(b"example applicant"));
    let signed = Document::open(&form)?.sign(&mut signer("rsa")?, options)?;
    let random = Some(Random::from_seed(b"example record"));
    let stored = Document::open(&signed)?.add_stamped_validation_data(&store, time(11), &mut authority(11)?, random)?;
    Ok(Document::open(&stored)?.instantiate_template("Anlage", 1)?)
}

fn main() -> Result<()> {
    let store = Store { trusted: vec![certificate("root.pem")?], ..Store::default() };
    for (name, bytes) in
        [("signed.pdf", signed()?), ("signed-encrypted.pdf", encrypted()?), ("signed-rules.pdf", rules()?)]
    {
        let path = format!("{ROOT}examples/output/{name}");
        std::fs::write(&path, &bytes)?;
        println!("wrote {path} ({} bytes)", bytes.len());
        let document = Document::open_with_password(&bytes, "owner")?;
        for report in document.verify_signatures(&store, &VerificationOptions { time: Some(time(14)) })? {
            println!("  {}: valid {}, trusted {}", report.signature.field, report.is_valid(), report.is_trusted());
        }
    }
    Ok(())
}
