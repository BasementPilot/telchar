//! Signing documents and checking them, including changes that an attacker
//! could make after signing (ISO 32000-2 12.7.5.5, 12.8).
#![allow(clippy::unwrap_used, clippy::panic)]

use telchar_document::{
    AllowedChanges, Annotation, Document, DocumentBuilder, Encryption, Fdf, Field, FieldLock, FillRule, FormBuilder,
    LockedFields, NoteIcon, PageBuilder, Rect, SignatureFormat, SignatureKind, SignatureOptions, SignatureProblem,
    SignatureReport, TextField, TextStyle, TimeSource, VerificationOptions, Widget, XrefMode,
};
use telchar_file::pki::chain::Store;
use telchar_file::pki::cms::{Invalid, KeySigner};
use telchar_file::pki::revocation::RevocationList;
use telchar_file::pki::tsp::LocalAuthority;
use telchar_file::pki::{Certificate, Time};
use telchar_file::{IncrementalUpdate, Random};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, PdfString, Stream};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/pki/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn text(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap()
}

fn certificate(name: &str) -> Certificate {
    Certificate::from_pem(&text(&format!("{name}.pem"))).unwrap().remove(0)
}

fn signer(name: &str) -> KeySigner {
    let random = Random::from_seed(name.as_bytes());
    let key = if matches!(name, "expired" | "revoked") { "p256" } else { name };
    KeySigner::from_pem(&text(&format!("{key}.key")), &text(&format!("{name}.pem")), random)
        .unwrap()
        .with_chain(vec![certificate("ca")])
}

fn date(year: u32, month: u32) -> Time {
    Time::from_utc([year, month, 15, 12, 0, 0]).unwrap()
}

fn authority(time: Time) -> LocalAuthority<KeySigner> {
    LocalAuthority::new(signer("tsa"), "1.3.6.1.4.1.99999.1", 7, move || time).unwrap()
}

fn store() -> Store {
    Store { trusted: vec![certificate("root")], ..Store::default() }
}

fn options<'t>() -> SignatureOptions<'t> {
    SignatureOptions::new().time(date(2026, 5)).random(Random::from_seed(b"options"))
}

fn page() -> PageBuilder {
    let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
    page.content().fill_gray(0.5).rect(10.0, 10.0, 50.0, 50.0).fill(FillRule::NonZero);
    page
}

fn plain(mode: XrefMode) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    doc.set_xref_mode(mode).unwrap();
    doc.add_page(page()).unwrap();
    doc.add_page(page()).unwrap();
    doc.finish().unwrap()
}

/// A document with two text fields `a` and `b`, a text annotation, and
/// prepared signature fields.
fn with_form(lock: Option<&FieldLock>) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    first.add_signature_field(&mut doc, "author", Rect::new(10.0, 100.0, 100.0, 140.0), lock).unwrap();
    first.add_signature_field(&mut doc, "reader", Rect::new(110.0, 100.0, 200.0, 140.0), None).unwrap();
    let font = doc.add_font(INTER).unwrap();
    let font = doc.add_field_font(font).unwrap();
    for name in ["a", "b"] {
        let field = doc.add_field(Field::text(name, TextField::new(TextStyle::new(font, 10.0)))).unwrap();
        first.add_widget(&mut doc, field, Widget::new(Rect::new(10.0, 150.0, 100.0, 170.0))).unwrap();
    }
    let note = Annotation::note(200.0, 170.0, NoteIcon::Note).with_contents("note");
    first.add_annotation(&mut doc, note).unwrap();
    doc.add_page(first).unwrap();
    doc.finish().unwrap()
}

/// Appends an incremental update, as an attacker or another program would.
fn update(bytes: &[u8], change: impl FnOnce(&Document<'_>, &mut IncrementalUpdate<'_, '_>)) -> Vec<u8> {
    let document = Document::open(bytes).unwrap();
    let mut update = IncrementalUpdate::new(document.file());
    change(&document, &mut update);
    update.write().unwrap()
}

fn change_object(bytes: &[u8], id: ObjectId, change: impl FnOnce(&mut Dictionary)) -> Vec<u8> {
    update(bytes, |document, update| {
        let mut dict = document.file().get_dictionary(id).unwrap();
        change(&mut dict);
        update.set(id, dict).unwrap();
    })
}

fn field(bytes: &[u8], name: &str) -> ObjectId {
    Document::open(bytes).unwrap().form_fields().unwrap().iter().find(|f| f.name == name).unwrap().id
}

fn fill(bytes: &[u8], name: &str, value: &'static str) -> Vec<u8> {
    change_object(bytes, field(bytes, name), |d| d.set("V", PdfString::literal(value)))
}

fn sign(bytes: &[u8], name: &str, options: SignatureOptions<'_>) -> Vec<u8> {
    Document::open(bytes).unwrap().sign(&mut signer(name), options).unwrap()
}

fn verify_at(bytes: &[u8], store: &Store, time: Time) -> Vec<SignatureReport> {
    let document = Document::open(bytes).unwrap();
    document.verify_signatures(store, &VerificationOptions { time: Some(time) }).unwrap()
}

fn verify(bytes: &[u8]) -> Vec<SignatureReport> {
    verify_at(bytes, &store(), date(2026, 6))
}

/// The forbidden changes that the report of the first signature lists.
fn forbidden(bytes: &[u8]) -> Vec<String> {
    match &verify(bytes)[0].problems[..] {
        [] => Vec::new(),
        [SignatureProblem::ForbiddenChanges(changes)] => changes.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn all_keys_and_modes() {
    let names = ["rsa", "p256", "p384", "p521", "bp256", "bp384", "bp512", "ed25519", "ed448"];
    for (i, name) in names.into_iter().enumerate() {
        let mode = [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams][i % 3];
        let format = [SignatureFormat::Cades, SignatureFormat::Pkcs7][i % 2];
        let original = plain(mode);
        let signed = sign(&original, name, options().format(format).reason("Geprüft").location("Köln"));
        assert!(signed.starts_with(&original));
        let document = Document::open(&signed).unwrap();
        assert_eq!(document.check(), [], "{name}");
        let reports = verify(&signed);
        let [report] = &reports[..] else { panic!("{name}") };
        assert!(report.is_trusted() && report.covers_file, "{name}: {report:?}");
        let info = &report.signature;
        assert_eq!((info.field.as_str(), info.kind), ("Signature1", SignatureKind::Approval));
        assert_eq!((info.reason.as_deref(), info.location.as_deref()), (Some("Geprüft"), Some("Köln")));
        assert_eq!(info.claimed_time_utc(), Some(date(2026, 5)));
        assert_eq!(report.certificate.as_ref(), Some(&certificate(name)));
        assert_eq!((report.time, report.time_source), (date(2026, 6), TimeSource::Verification));
        // Nobody is trusted without the application's consent.
        let unknown = &verify_at(&signed, &Store::default(), date(2026, 6))[0];
        assert!(unknown.is_valid() && !unknown.is_trusted());
    }
}

/// The signature is an incremental update: the file is an ordinary one
/// afterwards, and the signed version is still linearized.
#[test]
fn linearized_documents() {
    for mode in [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams] {
        let mut doc = DocumentBuilder::new();
        doc.set_linearized(true);
        doc.set_xref_mode(mode).unwrap();
        let mut first = page();
        first.add_signature_field(&mut doc, "author", Rect::new(10.0, 100.0, 100.0, 140.0), None).unwrap();
        doc.add_page(first).unwrap();
        doc.add_page(page()).unwrap();
        let original = doc.finish().unwrap();
        assert!(Document::open(&original).unwrap().file().is_linearized());
        let signed = sign(&original, "p256", options().field("author"));
        assert!(signed.starts_with(&original));
        let document = Document::open(&signed).unwrap();
        assert!(!document.file().is_linearized());
        assert_eq!(document.check(), vec![]);
        assert!(verify(&signed)[0].is_trusted());
    }
}

#[test]
fn changed_bytes() {
    let original = plain(XrefMode::Table);
    let signed = sign(&original, "p256", options());
    let range = verify(&signed)[0].signature.range.clone().unwrap();
    let mut checked = 0;
    for i in (0..signed.len()).step_by(13) {
        if (range.gap_start..range.gap_end).contains(&i) {
            continue;
        }
        let mut changed = signed.clone();
        changed[i] ^= 1;
        let Ok(document) = Document::open(&changed) else { continue };
        let Ok(reports) = document.verify_signatures(&store(), &VerificationOptions { time: Some(date(2026, 6)) })
        else {
            continue;
        };
        assert!(reports.iter().all(|r| !r.is_valid()), "byte {i}");
        checked += 1;
    }
    assert!(checked > 50, "{checked}");
}

#[test]
fn several_signatures_with_long_term_validation() {
    let bytes = plain(XrefMode::ObjectStreams);
    let first = sign(&bytes, "rsa", options().time_stamp(&mut authority(date(2026, 5))));
    let second = sign(&first, "p256", options());
    let mut evidence = store();
    evidence.lists = ["ca.crl", "root.crl"].map(|n| RevocationList::from_der(&fixture(n)).unwrap()).to_vec();
    let random = || Some(Random::from_seed(b"ltv"));
    let data = Document::open(&second).unwrap().add_validation_data(&evidence, date(2026, 6), random()).unwrap();
    let last = Document::open(&data).unwrap().add_document_time_stamp(&mut authority(date(2026, 7)), random()).unwrap();

    assert_eq!(Document::open(&last).unwrap().check(), []);
    // Long after the revocation lists have ended, without any own data.
    let reports = verify_at(&last, &store(), date(2031, 1));
    let names: Vec<&str> = reports.iter().map(|r| r.signature.field.as_str()).collect();
    assert_eq!(names, ["Signature1", "Signature2", "TimeStamp1"]);
    for report in &reports {
        assert!(report.is_trusted(), "{report:?}");
    }
    assert_eq!((reports[0].time, reports[0].time_source), (date(2026, 5), TimeSource::SignatureTimeStamp));
    assert_eq!((reports[1].time, reports[1].time_source), (date(2026, 7), TimeSource::DocumentTimeStamp));
    assert_eq!(reports[2].stamped_time, Some(date(2026, 7)));
    for report in &reports[..2] {
        assert_eq!(report.validation.as_ref().unwrap().unknown_revocation, [] as [String; 0]);
    }
    // The records are named after the signature values.
    let document = Document::open(&last).unwrap();
    let dss = document.file().get_dictionary(document.catalog().get_reference("DSS").unwrap()).unwrap();
    assert_eq!(dss.get_dictionary("VRI").unwrap().len(), 2);
    assert_eq!(dss.get_array("CRLs").unwrap().len(), 2);
    assert!(!dss.contains_key("OCSPs"));
    // Nothing is left to add for the signatures; the new time-stamp has no
    // certificates that are not stored yet either.
    let again = document.add_validation_data(&evidence, date(2026, 8), random());
    assert!(again.is_err());
}

#[test]
fn time_stamps_that_prove_nothing() {
    let bytes = plain(XrefMode::Table);
    let signed = sign(&bytes, "p256", options().time_stamp(&mut authority(date(2026, 5))));
    // The authority is unknown, but the signer is trusted directly.
    let own = Store { trusted: vec![certificate("p256")], ..Store::default() };
    let report = &verify_at(&signed, &own, date(2026, 6))[0];
    assert!(report.is_trusted());
    assert_eq!(report.time_source, TimeSource::Verification);
    assert!(report.time_stamp_problem.is_some());
    // A time-stamp from the future.
    let report = &verify_at(&signed, &store(), date(2026, 4))[0];
    assert_eq!((report.time, report.time_source), (date(2026, 4), TimeSource::Verification));
    // A certificate of a signer that is not allowed to issue time-stamps.
    let mut wrong = LocalAuthority::new(signer("rsa"), "1.2.3", 1, || date(2026, 5)).unwrap();
    let signed = sign(&bytes, "p256", options().time_stamp(&mut wrong));
    assert!(verify(&signed)[0].time_stamp_problem.is_some());
}

#[test]
fn untrusted_signers() {
    let bytes = plain(XrefMode::Table);
    let expired = sign(&bytes, "expired", options());
    let report = &verify(&expired)[0];
    assert!(report.is_valid() && !report.is_trusted());
    let mut evidence = store();
    evidence.lists = vec![RevocationList::from_der(&fixture("ca.crl")).unwrap()];
    let revoked = sign(&bytes, "revoked", options());
    assert!(verify(&revoked)[0].is_trusted(), "unknown to the verifier");
    assert!(!verify_at(&revoked, &evidence, date(2026, 6))[0].is_trusted());
}

#[test]
fn prepared_fields_and_appearance() {
    let bytes = with_form(None);
    let mut content = DocumentBuilder::new();
    let font = content.add_font(INTER).unwrap();
    let shaped = content.shape(font, "Unterschrift").unwrap();
    let mut form = FormBuilder::new(Rect::from_size(90.0, 40.0));
    let name = form.resources().add(telchar_document::ResourceKind::Font, content.font_object(font).unwrap());
    form.content().begin_text().font(&name, 10.0).move_text(5.0, 15.0).show(&shaped).end_text();
    let form = content.add_form(form).unwrap();

    let signed = sign(&bytes, "p256", options().field("author").appearance(content, form));
    let document = Document::open(&signed).unwrap();
    assert_eq!(document.check(), []);
    assert!(verify(&signed)[0].is_trusted());
    let widget = document.file().get_dictionary(field(&signed, "author")).unwrap();
    let appearance = widget.get_dictionary("AP").unwrap().get_reference("N").unwrap();
    let Some(IndirectBody::Stream(stream)) = document.file().get(appearance).unwrap() else { panic!() };
    let font = stream.dict.get_dictionary("Resources").unwrap().get_dictionary("Font").unwrap();
    let font = font.iter().next().unwrap().1.as_reference().unwrap();
    assert!(document.file().get_dictionary(font).unwrap().has_type("Font"));

    let again = document.sign(&mut signer("rsa"), options().field("author"));
    assert!(again.is_err(), "signed already");
    assert!(document.sign(&mut signer("rsa"), options().field("a")).is_err(), "no signature field");
    assert!(document.sign(&mut signer("rsa"), options().field("x.y")).is_err(), "a period");
    let both = document.sign(&mut signer("rsa"), options().field("reader")).unwrap();
    assert!(verify(&both).iter().all(SignatureReport::is_trusted));

    // A new field with a position.
    let visible = sign(&both, "p384", options().visible(0, Rect::new(10.0, 10.0, 60.0, 30.0)));
    let reports = verify(&visible);
    assert_eq!(reports.len(), 3);
    assert!(reports.iter().all(SignatureReport::is_trusted), "{reports:?}");
}

#[test]
fn builder_rejects_unusable_fields() {
    let mut doc = DocumentBuilder::new();
    let mut p = page();
    let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
    p.add_signature_field(&mut doc, "one", rect, None).unwrap();
    assert!(p.add_signature_field(&mut doc, "one", rect, None).is_err());
    assert!(p.add_signature_field(&mut doc, "", rect, None).is_err());
    assert!(p.add_signature_field(&mut doc, "one.b", rect, None).is_err(), "below a terminal field");
    p.add_signature_field(&mut doc, "a.b", rect, None).unwrap();
    assert!(p.add_signature_field(&mut doc, "nan", Rect::new(f64::INFINITY, 0.0, 1.0, 1.0), None).is_err());
}

#[test]
fn changes_after_an_approval_signature() {
    let signed = sign(&with_form(None), "p256", options().field("author"));
    let first_page = Document::open(&signed).unwrap().pages().unwrap()[0].clone();
    // Filling in, signing and annotating are permitted.
    let filled = fill(&signed, "a", "value");
    assert_eq!(forbidden(&filled), [] as [String; 0]);
    assert!(!verify(&filled)[0].covers_file);
    let annotated = update(&signed, |_, update| {
        let mut page = first_page.dict.clone();
        let mut annotations = page.get_array("Annots").unwrap().to_vec();
        annotations.pop();
        let square = Dictionary::new().with("Subtype", Object::name("Square"));
        annotations.push(update.add(square).into());
        page.set("Annots", Object::Array(annotations));
        update.set(first_page.id, page).unwrap();
    });
    assert_eq!(forbidden(&annotated), [] as [String; 0]);

    // Everything else is not.
    let contents = first_page.dict.get_reference("Contents").unwrap();
    let repainted =
        update(&signed, |_, update| update.set(contents, Stream::new(Dictionary::new(), b"n".to_vec())).unwrap());
    assert!(!forbidden(&repainted).is_empty(), "page content");
    let rotated = change_object(&signed, first_page.id, |d| d.set("Rotate", 90));
    assert_eq!(forbidden(&rotated), ["page 1 changed"]);
    let moved =
        change_object(&signed, field(&signed, "a"), |d| d.set("Rect", Rect::new(0.0, 0.0, 9.0, 9.0).to_object()));
    assert_eq!(forbidden(&moved), ["the form field a changed"]);
    let script = change_object(&signed, field(&signed, "a"), |d| {
        d.set("A", Dictionary::new().with("S", Object::name("JavaScript")).with("JS", PdfString::literal("x")));
    });
    assert_eq!(forbidden(&script), ["the form field a changed"]);
    let catalog = Document::open(&signed).unwrap().catalog_id();
    let action = change_object(&signed, catalog, |d| {
        d.set("OpenAction", Dictionary::new().with("S", Object::name("URI")));
    });
    assert_eq!(forbidden(&action), ["the catalog entry OpenAction changed"]);
    let deleted = update(&signed, |_, update| update.delete(contents).unwrap());
    assert!(!forbidden(&deleted).is_empty(), "page content deleted");
    let widget = change_object(&signed, first_page.id, |d| {
        d.set("Annots", Object::Array(d.get_array("Annots").unwrap()[1..].to_vec()));
    });
    assert!(!forbidden(&widget).is_empty(), "the signature is no longer shown");
    let unsigned_field = update(&signed, |document, update| {
        let field = Dictionary::new().with("FT", Object::name("Tx")).with("T", PdfString::literal("new"));
        let id = update.add(field);
        let form_id = document.catalog().get_reference("AcroForm").unwrap();
        let mut form = document.file().get_dictionary(form_id).unwrap();
        let fields = [form.get_array("Fields").unwrap(), &[id.into()]].concat();
        form.set("Fields", Object::Array(fields));
        update.set(form_id, form).unwrap();
    });
    assert!(forbidden(&unsigned_field).contains(&"the form field new was added".to_owned()));
}

#[test]
fn replaced_catalog_and_pages() {
    let signed = sign(&plain(XrefMode::Table), "p256", options());
    // A new catalog with another page tree, but the same form.
    let replaced = update(&signed, |document, update| {
        let mut page = document.pages().unwrap()[0].dict.clone();
        let contents = update.add(Stream::new(Dictionary::new(), b"n".to_vec()));
        let (tree, id) = (update.allocate(), update.allocate());
        page.set("Contents", contents);
        page.set("Parent", tree);
        update.set(id, page).unwrap();
        let pages = Dictionary::new()
            .with("Type", Object::name("Pages"))
            .with("Kids", Object::Array(vec![id.into()]))
            .with("Count", 1);
        update.set(tree, pages).unwrap();
        let root = update.add(document.catalog().clone().with("Pages", tree));
        update.set_trailer_entry("Root", root).unwrap();
    });
    assert!(!forbidden(&replaced).is_empty());
    // Exchanging two pages.
    let swapped = update(&signed, |document, update| {
        let root = document.catalog().get_reference("Pages").unwrap();
        let mut tree = document.file().get_dictionary(root).unwrap();
        let mut kids = tree.get_array("Kids").unwrap().to_vec();
        kids.reverse();
        tree.set("Kids", Object::Array(kids));
        update.set(root, tree).unwrap();
    });
    assert!(!forbidden(&swapped).is_empty());
}

#[test]
fn signatures_cannot_be_moved_or_removed() {
    let first = sign(&with_form(None), "p256", options().field("author"));
    let both = sign(&first, "rsa", options().field("reader"));
    // Without its value the first signature disappears, which the second one
    // reports.
    let removed = change_object(&both, field(&both, "author"), |d| {
        d.remove(b"V");
    });
    let reports = verify(&removed);
    assert_eq!(reports.len(), 1);
    assert!(matches!(&reports[0].problems[..], [SignatureProblem::ForbiddenChanges(_)]));
    // A signature copied to a document with other contents.
    let signature = Document::open(&first).unwrap().signatures().unwrap().remove(0);
    let copied = update(&with_form(None), |document, update| {
        let id = update.add(signature.dict.clone());
        let target = document.form_fields().unwrap().iter().find(|f| f.name == "author").unwrap().clone();
        update.set(target.id, target.dict.with("V", id)).unwrap();
    });
    assert!(verify(&copied).iter().all(|r| !r.is_valid()));
    // The same value in a second field that was not signed.
    let duplicated = update(&first, |document, update| {
        let value = document.file().get_dictionary(field(&first, "author")).unwrap().get("V").unwrap().clone();
        let target = document.form_fields().unwrap().iter().find(|f| f.name == "reader").unwrap().clone();
        let mut dict = target.dict.clone();
        dict.set("V", value);
        update.set(target.id, dict).unwrap();
    });
    let reports = verify(&duplicated);
    assert!(reports.iter().any(|r| r.signature.field == "reader" && !r.is_valid()), "{reports:?}");
}

#[test]
fn new_signature_with_an_action() {
    let first = sign(&plain(XrefMode::Table), "p256", options());
    let both = sign(&first, "rsa", options());
    assert_eq!(forbidden(&both), [] as [String; 0]);
    let script = Dictionary::new().with("S", Object::name("JavaScript")).with("JS", PdfString::literal("x"));
    let active = change_object(&both, field(&both, "Signature2"), |d| {
        d.set("AA", Dictionary::new().with("PO", script));
    });
    assert!(forbidden(&active).contains(&"the form field Signature2 was added".to_owned()));
}

#[test]
fn certification() {
    let bytes = with_form(None);
    let certify = |allowed| sign(&bytes, "p256", options().field("author").certify(allowed));

    let last = certify(AllowedChanges::None);
    let document = Document::open(&last).unwrap();
    assert_eq!(document.check(), []);
    let report = &verify(&last)[0];
    assert_eq!(report.signature.kind, SignatureKind::Certification);
    assert!(report.is_trusted());
    assert_eq!(document.allowed_changes().unwrap(), AllowedChanges::None);
    assert!(document.sign(&mut signer("rsa"), options()).is_err());
    assert_eq!(forbidden(&fill(&last, "a", "x")), ["the form field a changed"]);
    // Data for long-term validation and time-stamps are always permitted.
    let data = document.add_validation_data(&store(), date(2026, 6), None).unwrap();
    let stamped = Document::open(&data).unwrap().add_document_time_stamp(&mut authority(date(2026, 6)), None).unwrap();
    assert!(verify_at(&stamped, &store(), date(2026, 7)).iter().all(SignatureReport::is_trusted));

    let form = certify(AllowedChanges::FillForms);
    assert_eq!(forbidden(&fill(&form, "a", "x")), [] as [String; 0]);
    let more = sign(&fill(&form, "a", "x"), "rsa", options());
    assert!(verify(&more).iter().all(SignatureReport::is_trusted));
    let page = Document::open(&form).unwrap().pages().unwrap()[0].clone();
    let without_note = |bytes: &[u8]| {
        change_object(bytes, page.id, |d| {
            let annotations = d.get_array("Annots").unwrap();
            d.set("Annots", Object::Array(annotations[..annotations.len() - 1].to_vec()));
        })
    };
    assert_eq!(forbidden(&without_note(&form)), ["the annotations of page 1 changed"]);
    let annotate = certify(AllowedChanges::Annotate);
    assert_eq!(forbidden(&without_note(&annotate)), [] as [String; 0]);

    // Only the first signature can be a certification.
    let approved = sign(&bytes, "p256", options());
    let second =
        Document::open(&approved).unwrap().sign(&mut signer("rsa"), options().certify(AllowedChanges::FillForms));
    assert!(second.is_err());
    // A document time-stamp may come before.
    let stamped = Document::open(&bytes).unwrap().add_document_time_stamp(&mut authority(date(2026, 4)), None).unwrap();
    let certified = sign(&stamped, "p256", options().certify(AllowedChanges::FillForms));
    let reports = verify(&certified);
    assert!(reports.iter().all(SignatureReport::is_trusted), "{reports:?}");
}

#[test]
fn filling_in_signed_forms() {
    // Filling in keeps signatures valid, also with another font.
    let signed = sign(&with_form(None), "p256", options().field("author").certify(AllowedChanges::FillForms));
    let document = Document::open(&signed).unwrap();
    let mut form = document.fill_form().unwrap();
    form.set_fallback_font(INTER).unwrap().set_text("a", "Text").unwrap().set_text("b", "Жук").unwrap();
    let filled = form.finish().unwrap();
    assert_eq!(forbidden(&filled), [] as [String; 0]);
    assert!(verify(&filled)[0].is_trusted());
    assert_eq!(Document::open(&filled).unwrap().check(), []);
    let mut form = document.fill_form().unwrap();
    assert!(form.set_text("author", "x").is_err(), "a signature field");
    // Unless the signature forbids it.
    let signed = sign(&with_form(None), "p256", options().certify(AllowedChanges::None));
    assert!(Document::open(&signed).unwrap().fill_form().is_err());
    let lock = FieldLock { fields: LockedFields::Only(vec!["a".into()]), allowed: None };
    let signed = sign(&with_form(Some(&lock)), "p256", options().field("author"));
    let document = Document::open(&signed).unwrap();
    let mut form = document.fill_form().unwrap();
    assert!(form.set_text("a", "x").unwrap_err().to_string().contains("locks"));
    form.set_text("b", "x").unwrap();
    assert_eq!(forbidden(&form.finish().unwrap()), [] as [String; 0]);

    // Form data can have a locked field with the value that it has already.
    let mut form = document.fill_form().unwrap();
    assert!(form.import(&Fdf::new().with_field("a", "x").with_field("b", "x")).is_err());
    form.import(&Fdf::new().with_field("a", "").with_field("b", "x")).unwrap();
    let mut flags = Fdf::new().with_field("b", "y");
    flags.fields[0].flags.set = 1;
    assert!(form.import(&flags).unwrap_err().to_string().contains("signed"));
    assert_eq!(forbidden(&form.finish().unwrap()), [] as [String; 0]);
}

#[test]
fn annotating_signed_documents() {
    let note = || Annotation::caret(Rect::new(10.0, 10.0, 30.0, 30.0)).with_contents("Note");
    // Only the third level of certification permits annotations.
    for changes in [AllowedChanges::None, AllowedChanges::FillForms] {
        let signed = sign(&with_form(None), "p256", options().certify(changes));
        assert!(Document::open(&signed).unwrap().annotate().is_err(), "{changes:?}");
    }
    let signed = sign(&with_form(None), "p256", options().certify(AllowedChanges::Annotate));
    let document = Document::open(&signed).unwrap();
    let mut annotator = document.annotate().unwrap();
    annotator.add(0, note()).unwrap();
    let font = annotator.builder().add_font(INTER).unwrap();
    let font = annotator.builder().add_field_font(font).unwrap();
    let rect = Rect::new(100.0, 10.0, 200.0, 50.0);
    annotator.add(0, Annotation::free_text(rect, TextStyle::new(font, 10.0), "Text")).unwrap();
    let annotated = annotator.finish().unwrap();
    assert_eq!(forbidden(&annotated), [] as [String; 0]);
    assert!(verify(&annotated)[0].is_trusted());

    // And removing them.
    let document = Document::open(&annotated).unwrap();
    let page = document.pages().unwrap().remove(0);
    let caret = document.annotations(&page).unwrap().into_iter().find(|a| a.subtype == "Caret").unwrap();
    let mut annotator = document.annotate().unwrap();
    annotator.remove(caret.id.unwrap()).unwrap();
    let removed = annotator.finish().unwrap();
    assert_eq!(forbidden(&removed), [] as [String; 0]);
}

#[test]
fn locked_fields() {
    let lock = FieldLock { fields: LockedFields::Only(vec!["a".into()]), allowed: None };
    let signed = sign(&with_form(Some(&lock)), "p256", options().field("author"));
    assert_eq!(Document::open(&signed).unwrap().check(), []);
    let info = verify(&signed)[0].signature.clone();
    assert_eq!(info.lock, Some(lock));
    assert_eq!(forbidden(&fill(&signed, "a", "x")), ["the form field a changed"]);
    assert_eq!(forbidden(&fill(&signed, "b", "x")), [] as [String; 0]);
    // Programs mark locked fields as read-only.
    let read_only = change_object(&signed, field(&signed, "a"), |d| d.set("Ff", 1));
    assert_eq!(forbidden(&read_only), [] as [String; 0]);

    // The lock can also end all changes.
    let lock = FieldLock { fields: LockedFields::All, allowed: Some(AllowedChanges::None) };
    let signed = sign(&with_form(None), "p256", options().lock(lock));
    let document = Document::open(&signed).unwrap();
    assert_eq!(document.allowed_changes().unwrap(), AllowedChanges::None);
    assert!(document.sign(&mut signer("rsa"), options()).is_err());
    let lock = FieldLock { fields: LockedFields::AllExcept(vec!["b".into()]), allowed: None };
    let signed = sign(&with_form(None), "p256", options().lock(lock));
    let document = Document::open(&signed).unwrap();
    assert!(document.sign(&mut signer("rsa"), options().field("reader")).is_err(), "locked");
}

#[test]
fn encrypted_documents() {
    for mac in [false, true] {
        let mut encryption = Encryption::new("", "owner").with_random(Random::from_seed(b"file"));
        if mac {
            encryption = encryption.with_mac();
        }
        let mut doc = DocumentBuilder::new();
        doc.set_encryption(encryption).unwrap();
        doc.add_page(page()).unwrap();
        let bytes = doc.finish().unwrap();
        let document = Document::open_with_password(&bytes, "owner").unwrap();
        let signed = document.sign(&mut signer("p256"), options().reason("secret")).unwrap();
        assert!(!signed.windows(6).any(|w| w == b"secret"));
        let document = Document::open_with_password(&signed, "owner").unwrap();
        assert_eq!(document.check(), [], "mac: {mac}");
        assert_eq!(document.file().verify_mac(), mac.then_some(Ok(())));
        let stamped = document.add_document_time_stamp(&mut authority(date(2026, 6)), None).unwrap();
        let document = Document::open_with_password(&stamped, "owner").unwrap();
        assert_eq!(document.check(), [], "mac: {mac}");
        let reports = document.verify_signatures(&store(), &VerificationOptions { time: Some(date(2026, 7)) }).unwrap();
        assert_eq!(reports.len(), 2);
        assert!(reports.iter().all(SignatureReport::is_trusted), "{reports:?}");
        assert_eq!(reports[0].signature.reason.as_deref(), Some("secret"));
    }
}

#[test]
fn too_little_space() {
    let bytes = plain(XrefMode::Table);
    let error = Document::open(&bytes).unwrap().sign(&mut signer("p256"), options().reserve(100)).unwrap_err();
    assert!(error.to_string().contains("reserved"), "{error}");
}

#[test]
fn broken_signature_values() {
    let signed = sign(&plain(XrefMode::Table), "p256", options());
    let range = verify(&signed)[0].signature.range.clone().unwrap();
    // Damage in the value itself is always found, except in the padding.
    let mut damaged = signed.clone();
    damaged[range.gap_start + 5] = b'f';
    assert!(!verify(&damaged)[0].is_valid());
    let mut kinds = [0; 2];
    let used = telchar_file::pki::cms::SignedData::from_der(&verify(&signed)[0].signature.contents).unwrap().length();
    for i in (0..used).step_by(7) {
        let at = range.gap_start + 1 + 2 * i;
        let mut changed = signed.clone();
        changed[at] = if changed[at] == b'0' { b'1' } else { b'0' };
        let report = &verify(&changed)[0];
        match &report.problems[..] {
            // CMS does not protect the list of digest algorithms, for example,
            // but what was signed and by whom stays the same.
            [] => assert_eq!(report.certificate.as_ref(), Some(&certificate("p256")), "byte {i}"),
            [SignatureProblem::Invalid(Invalid::Signature | Invalid::Digest), ..] => kinds[0] += 1,
            _ => kinds[1] += 1,
        }
    }
    assert!(kinds[0] > 3 && kinds[1] > 3, "{kinds:?}");
}

/// Files that a Python program signed with OpenSSL
/// (`tools/make_signed_fixtures.py`).
#[test]
fn files_of_another_program() {
    for (name, format) in [
        ("detached", "adbe.pkcs7.detached"),
        ("cades", "ETSI.CAdES.detached"),
        ("sha1", "adbe.pkcs7.sha1"),
        ("pkcs1", "adbe.x509.rsa_sha1"),
        ("timestamp", "ETSI.RFC3161"),
    ] {
        let bytes = fixture(&format!("signed-{name}.pdf"));
        assert_eq!(Document::open(&bytes).unwrap().check(), [], "{name}");
        let reports = verify_at(&bytes, &store(), date(2027, 1));
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].signature.format, format);
        assert!(reports[0].is_trusted() && reports[0].covers_file, "{name}: {:?}", reports[0]);
        // A change of the page.
        let mut changed = bytes.clone();
        let at = changed.windows(9).position(|w| w == b"/MediaBox").unwrap();
        changed[at + 11] = b'1';
        let reports = verify_at(&changed, &store(), date(2027, 1));
        assert_eq!(reports[0].problems, [SignatureProblem::Invalid(Invalid::Digest)], "{name}");
    }
}

/// A document whose objects have two roles was prepared for a later change:
/// what is painted is not subject to the rules for annotations, fields and
/// pages.
#[test]
fn objects_with_two_roles() {
    let paint = |bytes: &[u8], id: ObjectId, content: &str| {
        let form = Dictionary::new()
            .with("Type", Object::name("XObject"))
            .with("Subtype", Object::name("Form"))
            .with("BBox", Rect::from_size(9.0, 9.0).to_object());
        update(bytes, |_, update| update.set(id, Stream::new(form, content.as_bytes().to_vec())).unwrap())
    };
    let prepared = with_form(None);
    let first = Document::open(&prepared).unwrap().pages().unwrap()[0].clone();
    let page = |change: &dyn Fn(&mut Dictionary)| change_object(&prepared, first.id, change);
    let signed = |bytes: &[u8]| sign(bytes, "p256", options().field("author"));

    // A form XObject that is also in the list of annotations.
    let mut xobject = first.id;
    let with_id = update(&prepared, |_, update| xobject = update.add(Dictionary::new()));
    let bytes = change_object(&paint(&with_id, xobject, "n"), first.id, |d| {
        let mut annotations = d.get_array("Annots").unwrap().to_vec();
        annotations.push(xobject.into());
        d.set("Annots", Object::Array(annotations));
        d.set("Resources", Dictionary::new().with("XObject", Dictionary::new().with("X", xobject)));
    });
    let bytes = signed(&bytes);
    assert_eq!(forbidden(&bytes), [] as [String; 0]);
    assert!(!forbidden(&paint(&bytes, xobject, "0 0 9 9 re f")).is_empty(), "annotation");

    // A field as the dictionary of the XObjects: `/V Do`.
    let id = field(&prepared, "a");
    let bytes = signed(&page(&|d| d.set("Resources", Dictionary::new().with("XObject", id))));
    let filled = change_object(&bytes, id, |d| d.set("V", xobject));
    assert!(!forbidden(&filled).is_empty(), "field");
    let bytes = signed(&page(&|d| d.set("Rotate", 0)));
    let filled = change_object(&bytes, id, |d| d.set("V", PdfString::literal("x")));
    assert_eq!(forbidden(&filled), [] as [String; 0]);

    // A field as the dictionary with the icons of another one.
    let bytes = signed(&change_object(&prepared, field(&prepared, "b"), |d| d.set("MK", id)));
    let changed = change_object(&bytes, id, |d| d.set("I", xobject));
    assert!(!forbidden(&changed).is_empty(), "icon");

    // A page as the dictionary of the graphics states: `/Annots gs`.
    let plain = plain(XrefMode::Table);
    let last = Document::open(&plain).unwrap().pages().unwrap()[1].id;
    let bytes = change_object(&plain, last, |d| d.set("Resources", Dictionary::new().with("ExtGState", last)));
    let bytes = sign(&bytes, "p256", options().certify(AllowedChanges::None));
    assert_eq!(forbidden(&bytes), [] as [String; 0]);
    let changed = change_object(&bytes, last, |d| d.set("Annots", Dictionary::new().with("ca", 0)));
    assert!(!forbidden(&changed).is_empty(), "page");
}

/// Some viewers ignore the generation numbers of references, and show an
/// object that does not exist according to the standard.
#[test]
fn changes_behind_missing_objects() {
    let plain = plain(XrefMode::Table);
    let page = Document::open(&plain).unwrap().pages().unwrap()[0].id;
    let mut hidden = page;
    let bytes = update(&plain, |_, update| {
        hidden = update.add(Stream::new(Dictionary::new(), b"n".to_vec()));
    });
    let contents = ObjectId::new(hidden.number, 5).unwrap();
    let bytes = sign(&change_object(&bytes, page, |d| d.set("Contents", contents)), "p256", options());
    assert_eq!(forbidden(&bytes), [] as [String; 0]);
    let changed = update(&bytes, |_, update| {
        update.set(hidden, Stream::new(Dictionary::new(), b"0 0 9 9 re f".to_vec())).unwrap();
    });
    assert!(!forbidden(&changed).is_empty());
}

/// The same for entries that the signed revision does not have, or whose
/// object is missing there.
#[test]
fn entries_with_missing_objects() {
    let plain = plain(XrefMode::Table);
    let last = |bytes: &[u8]| Document::open(bytes).unwrap().pages().unwrap()[1].id;
    let missing = ObjectId::new(20, 3).unwrap();
    let without = change_object(&plain, last(&plain), |d| drop(d.remove(b"Contents")));
    let dangling = change_object(&plain, last(&plain), |d| d.set("Annots", missing));
    for (bytes, key) in [(&plain, "Annots"), (&without, "Contents"), (&dangling, "Annots")] {
        let signed = sign(bytes, "p256", options().certify(AllowedChanges::FillForms));
        let link = |bytes: &[u8]| change_object(bytes, last(bytes), |d| d.set(key, missing));
        assert_eq!(forbidden(&link(&signed)), [] as [String; 0], "{key}: no object");
        let changed = update(&signed, |_, update| while update.add(Dictionary::new()).number < missing.number {});
        assert!(!forbidden(&link(&changed)).is_empty(), "{key}");
    }
}

/// References to missing objects are like null (7.3.10), so an entry with one is
/// like none (7.3.7).
#[test]
fn entries_that_lead_nowhere() {
    let plain = plain(XrefMode::Table);
    let missing = ObjectId::new(99, 0).unwrap();
    let document = Document::open(&plain).unwrap();
    let page = document.pages().unwrap()[0].id;
    let with = |id: ObjectId, key: &'static str, value: Object| change_object(&plain, id, |d| d.set(key, value));
    let files = [
        with(page, "Annots", missing.into()),
        with(document.catalog_id(), "AcroForm", missing.into()),
        with(document.catalog_id(), "AcroForm", Dictionary::new().with("Fields", missing).into()),
    ];
    for bytes in &files {
        assert!(verify(&sign(bytes, "p256", options()))[0].is_trusted());
        let document = Document::open(bytes).unwrap();
        let mut annotator = document.annotate().unwrap();
        annotator.add(0, Annotation::note(10.0, 10.0, NoteIcon::Note)).unwrap();
        let bytes = annotator.finish().unwrap();
        let document = Document::open(&bytes).unwrap();
        assert_eq!(document.annotations(&document.pages().unwrap()[0]).unwrap().len(), 1);
    }
    for key in ["CropBox", "Rotate", "Resources"] {
        let bytes = with(page, key, missing.into());
        let pages = Document::open(&bytes).unwrap().pages().unwrap();
        assert_eq!((pages[0].crop_box, pages[0].rotate), (pages[1].crop_box, 0), "{key}");
        assert!(verify(&sign(&bytes, "p256", options()))[0].is_trusted());
        // An object that only some viewers find.
        let signed = sign(&plain, "p256", options());
        let mut hidden = missing;
        let changed = update(&signed, |_, update| hidden = update.add(Object::Integer(90)));
        let changed = change_object(&changed, page, |d| d.set(key, ObjectId::new(hidden.number, 7).unwrap()));
        assert!(!forbidden(&changed).is_empty(), "{key}");
    }
}

/// The arrays of the document security store can name a stream many times.
#[test]
fn validation_data_that_is_repeated() {
    let signed = sign(&with_form(None), "p256", options().field("author"));
    let repeated = update(&signed, |document, update| {
        let list = update.add(Stream::new(Dictionary::new(), fixture("ca.crl")));
        let lists = Object::Array(vec![list.into(); 100_000]);
        let mut catalog = document.catalog().clone();
        catalog.set("DSS", Dictionary::new().with("CRLs", lists));
        update.set(document.catalog_id(), catalog).unwrap();
    });
    let start = std::time::Instant::now();
    let reports = verify(&repeated);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    let unknown = &reports[0].validation.as_ref().unwrap().unknown_revocation;
    assert_eq!(unknown[..], ["Telchar Test CA"]);
}

/// Names of nested fields can be longer than the file by far, and copies of
/// inherited values as well.
#[test]
fn long_names_and_values_of_fields() {
    let nested = |count: usize, name: &'static str| {
        update(&with_form(None), |document, update| {
            let ids: Vec<ObjectId> = (0..count).map(|_| update.add(Dictionary::new())).collect();
            for (i, id) in ids.iter().enumerate() {
                let mut field = Dictionary::new().with("T", PdfString::literal(name));
                if i > 0 {
                    field.set("Parent", ids[i - 1]);
                }
                if let Some(next) = ids.get(i + 1) {
                    field.set("Kids", Object::Array(vec![(*next).into()]));
                }
                update.set(*id, field).unwrap();
            }
            let form_id = document.catalog().get_reference("AcroForm").unwrap();
            let mut form = document.file().get_dictionary(form_id).unwrap();
            form.set("Fields", Object::Array(vec![ids[0].into()]));
            update.set(form_id, form).unwrap();
        })
    };
    let fields = |bytes: &[u8]| Document::open(bytes).unwrap().form_fields().map(|fields| fields.len());
    assert_eq!(fields(&nested(1000, "name")).unwrap(), 1000);
    let error = fields(&nested(5000, "a name with twenty-four")).unwrap_err();
    assert_eq!(error.kind, telchar_syntax::ErrorKind::LimitExceeded);
}

/// An empty value is like none, for example after a signature was cleared.
#[test]
fn signing_a_field_with_an_empty_value() {
    let bytes = with_form(None);
    let cleared = change_object(&bytes, field(&bytes, "author"), |d| d.set("V", ObjectId::new(9999, 0).unwrap()));
    let signed = sign(&cleared, "p256", options().field("author"));
    assert!(verify(&signed)[0].is_trusted());
}

/// Many fields with the same signature are checked in the time for one.
#[test]
fn fields_that_share_a_signature() {
    let signed = sign(&with_form(None), "p256", options().field("author"));
    let shared = update(&signed, |document, update| {
        let value = document.file().get_dictionary(field(&signed, "author")).unwrap().get_reference("V").unwrap();
        let form_id = document.catalog().get_reference("AcroForm").unwrap();
        let mut form = document.file().get_dictionary(form_id).unwrap();
        let mut fields = form.get_array("Fields").unwrap().to_vec();
        for i in 0..3000 {
            let name = PdfString::literal(format!("s{i}").into_bytes());
            let field = Dictionary::new().with("FT", Object::name("Sig")).with("T", name).with("V", value);
            fields.push(update.add(field).into());
        }
        form.set("Fields", Object::Array(fields));
        update.set(form_id, form).unwrap();
    });
    let start = std::time::Instant::now();
    let reports = verify(&shared);
    // It took nearly a minute.
    assert!(start.elapsed().as_secs() < 15, "{:?}", start.elapsed());
    let valid: Vec<&str> = reports.iter().filter(|r| r.is_valid()).map(|r| r.signature.field.as_str()).collect();
    assert_eq!((reports.len(), valid), (3001, vec!["author"]));
}
