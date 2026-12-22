//! Rules of the author for signatures: seed values (ISO 32000-2 12.7.5.5),
//! legal attestations (12.8.7), details of signatures (12.8.1), records of
//! the validation (12.8.4.3), and changes of pages and the structure after
//! signing (12.8.2.2).
#![allow(clippy::unwrap_used, clippy::panic)]

use telchar_document::{
    Action, AllowedChanges, Annotation, AuthenticationMethod, CertificateSeed, Document, DocumentBuilder, ExtGState,
    Field, FieldEvent, FieldLock, FillRule, LegalContent, LockDocument, LockedFields, NoteIcon, PageBuilder,
    PageTemplate, Rect, ResourceKind, Seed, SeedPurpose, SeedValues, SignatureFormat, SignatureOptions,
    SignatureProblem, SignatureReport, StandardType, Target, TextField, TextStyle, VerificationOptions, Widget,
};
use telchar_file::pki::chain::Store;
use telchar_file::pki::cms::{KeySigner, SignaturePolicy};
use telchar_file::pki::envelope::KeyRecipient;
use telchar_file::pki::revocation::RevocationList;
use telchar_file::pki::tsp::LocalAuthority;
use telchar_file::pki::{Certificate, SignatureAlgorithm, Time};
use telchar_file::{Hash, IncrementalUpdate, Random};
use telchar_syntax::{Dictionary, Name, Object, ObjectId, PdfString, Stream};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const NONE: [String; 0] = [];

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/pki/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn certificate(name: &str) -> Certificate {
    Certificate::from_pem(&String::from_utf8(fixture(&format!("{name}.pem"))).unwrap()).unwrap().remove(0)
}

fn signer(name: &str) -> KeySigner {
    let text = |suffix: &str| String::from_utf8(fixture(&format!("{name}.{suffix}"))).unwrap();
    let random = Random::from_seed(name.as_bytes());
    KeySigner::from_pem(&text("key"), &text("pem"), random).unwrap().with_chain(vec![certificate("ca")])
}

fn date(month: u32) -> Time {
    Time::from_utc([2026, month, 15, 12, 0, 0]).unwrap()
}

fn authority(month: u32) -> LocalAuthority<KeySigner> {
    LocalAuthority::new(signer("tsa"), "1.3.6.1.4.1.99999.1", 7, move || date(month)).unwrap()
}

fn store() -> Store {
    let lists = ["ca.crl", "root.crl"].map(|n| RevocationList::from_der(&fixture(n)).unwrap()).to_vec();
    Store { trusted: vec![certificate("root")], lists, ..Store::default() }
}

fn options<'t>() -> SignatureOptions<'t> {
    SignatureOptions::new().time(date(5)).random(Random::from_seed(b"options"))
}

fn on_field<'t>() -> SignatureOptions<'t> {
    options().field("author")
}

fn page() -> PageBuilder {
    let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
    page.content().fill_gray(0.5).rect(10.0, 10.0, 50.0, 50.0).fill(FillRule::NonZero);
    page
}

/// A document with a signature field `author`.
fn seeded(seeds: &SeedValues) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    first.add_signature_field(&mut doc, "author", Rect::new(10.0, 100.0, 100.0, 140.0), None).unwrap();
    doc.set_seed_values("author", seeds).unwrap();
    doc.add_page(first).unwrap();
    doc.finish().unwrap()
}

fn sign_with(bytes: &[u8], mut signer: KeySigner, options: SignatureOptions<'_>) -> Result<Vec<u8>, String> {
    Document::open(bytes).unwrap().sign(&mut signer, options).map_err(|e| e.message)
}

fn sign(bytes: &[u8], options: SignatureOptions<'_>) -> Vec<u8> {
    sign_with(bytes, signer("p256"), options).unwrap()
}

fn verify_with(bytes: &[u8], store: &Store) -> Vec<SignatureReport> {
    let options = VerificationOptions { time: Some(date(6)) };
    Document::open(bytes).unwrap().verify_signatures(store, &options).unwrap()
}

fn verify(bytes: &[u8]) -> Vec<SignatureReport> {
    verify_with(bytes, &store())
}

/// Certificates whose revocation status is unknown without own lists.
fn unknown_without_lists(bytes: &[u8]) -> Vec<String> {
    let bare = Store { trusted: vec![certificate("root")], ..Store::default() };
    verify_with(bytes, &bare).remove(0).validation.unwrap().unknown_revocation
}

fn forbidden(bytes: &[u8]) -> Vec<String> {
    match &verify(bytes)[0].problems[..] {
        [] => Vec::new(),
        [SignatureProblem::ForbiddenChanges(changes)] => changes.clone(),
        other => panic!("{other:?}"),
    }
}

fn messages(bytes: &[u8]) -> Vec<String> {
    Document::open(bytes).unwrap().check().into_iter().map(|d| d.to_string()).collect()
}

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

/// Changes the array `key` of an object.
fn change_list(bytes: &[u8], id: ObjectId, key: &'static str, change: impl FnOnce(&mut Vec<Object>)) -> Vec<u8> {
    change_object(bytes, id, |d| {
        let mut items = d.get_array(key).unwrap().to_vec();
        change(&mut items);
        d.set(key, Object::Array(items));
    })
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|&v| v.to_owned()).collect()
}

/// All values at once.
fn everything() -> SeedValues {
    let names = [("O", "Telchar Test"), ("2.5.4.6", "DE")].map(|(k, v)| (k.to_owned(), v.to_owned()));
    SeedValues {
        handler: Some(Seed::required("Adobe.PPKLite".into())),
        formats: Some(Seed::required(strings(&["adbe.pkcs7.sha1", "adbe.pkcs7.detached", "ETSI.CAdES.detached"]))),
        digests: Some(Seed::required(vec![Hash::Sha256, Hash::Sha512])),
        version: Some(Seed::required(3)),
        certificate: Some(CertificateSeed {
            subjects: Some(Seed::required(vec![certificate("rsa"), certificate("p384")])),
            issuers: Some(Seed::required(vec![certificate("root")])),
            policies: Some(Seed::suggested(strings(&["1.2.3"]))),
            names: Some(Seed::required(names.to_vec())),
            key_usages: Some(Seed::required(strings(&["0X1", "11X0"]))),
            url: Some(Seed::required("https://example.org/certificates".into())),
            url_type: None,
            signature_policy: Some(policy()),
            commitments: Some(strings(&["1.2.840.113549.1.9.16.6.1"])),
        }),
        reasons: Some(Seed::required(strings(&["Geprüft", "Approved"]))),
        purpose: Some(SeedPurpose::Certification(AllowedChanges::FillForms)),
        time_stamp: Some(Seed::required("https://example.org/tsa".into())),
        attestations: Some(Seed::required(strings(&["Fonts are embedded."]))),
        revocation_data: Some(Seed::required(true)),
        lock_document: Some(Seed::required(LockDocument::No)),
        appearance: Some(Seed::suggested("Logo".into())),
    }
}

fn policy() -> SignaturePolicy {
    SignaturePolicy { id: "1.2.3.4".into(), digest: Some((Hash::Sha256, vec![9; 32])) }
}

#[test]
fn seed_values_are_read_and_followed() {
    let seeds = everything();
    let bytes = seeded(&seeds);
    let document = Document::open(&bytes).unwrap();
    assert_eq!(document.seed_values("author").unwrap(), Some(seeds));
    assert!(document.seed_values("other").is_err());
    assert_eq!(messages(&bytes), NONE);
    // A signature that fits. The format is the first one that is supported.
    let store = store();
    let sign_as = |name: &str| {
        let mut authority = authority(5);
        let options = on_field()
            .reason("Approved")
            .certify(AllowedChanges::FillForms)
            .attestation("Fonts are embedded.")
            .revocation_data(&store)
            .policy(policy())
            .commitment("1.2.840.113549.1.9.16.6.1")
            .time_stamp(&mut authority);
        sign_with(&bytes, signer(name), options)
    };
    let signed = sign_as("rsa").unwrap();
    assert_eq!(messages(&signed), NONE);
    let report = verify(&signed).remove(0);
    assert!(report.is_trusted(), "{report:?}");
    assert_eq!(report.signature.format, "adbe.pkcs7.detached");
    assert_eq!(unknown_without_lists(&signed), NONE, "the signature has the lists");
    // Another key does not.
    let error = sign_as("p256").unwrap_err();
    assert!(error.contains("not one of the listed ones"), "{error}");
}

#[test]
fn unmet_seed_values() {
    let none = SeedValues::default;
    let none_cert = CertificateSeed::default;
    let text = |list: &[&str]| Some(Seed::required(strings(list)));
    let cert = |certificate| SeedValues { certificate: Some(certificate), ..none() };
    let name = |key: &str, value: &str| {
        cert(CertificateSeed { names: Some(Seed::required(vec![(key.into(), value.into())])), ..none_cert() })
    };
    let with_policy = |commitments: &[&str]| {
        cert(CertificateSeed {
            signature_policy: Some(policy()),
            commitments: Some(strings(commitments)),
            ..none_cert()
        })
    };
    let issued = |issuer, policies| {
        cert(CertificateSeed { issuers: Some(Seed::required(vec![certificate(issuer)])), policies, ..none_cert() })
    };
    let usage = |list: &[&str]| cert(CertificateSeed { key_usages: text(list), ..none_cert() });
    let url = |url_type: &str| {
        let url = Some(Seed::required("https://example.org".into()));
        cert(CertificateSeed { url, url_type: Some(url_type.into()), ..none_cert() })
    };
    let certification = |allowed| SeedValues { purpose: Some(SeedPurpose::Certification(allowed)), ..none() };
    let lock = |value| SeedValues { lock_document: Some(Seed::required(value)), ..none() };
    let formats = |list: &[&str]| SeedValues { formats: text(list), ..none() };
    let reasons = |list: &[&str]| SeedValues { reasons: text(list), ..none() };
    let attestations = SeedValues { attestations: text(&["x"]), ..none() };
    let revocation = SeedValues { revocation_data: Some(Seed::required(true)), ..none() };
    let handler = |seed| SeedValues { handler: Some(seed), ..none() };
    let digests = SeedValues { digests: Some(Seed::required(vec![Hash::Sha512])), ..none() };
    let stamp = SeedValues { time_stamp: Some(Seed::required("https://example.org/tsa".into())), ..none() };
    let locked = |allowed| on_field().lock(FieldLock { fields: LockedFields::All, allowed });
    let certify = |allowed| on_field().certify(allowed);
    let store = store();
    // Seed values, options, and a part of the error unless they fit.
    let cases: Vec<(SeedValues, SignatureOptions<'_>, Option<&str>)> = vec![
        (handler(Seed::required("Other.Handler".into())), on_field(), Some("handler")),
        (handler(Seed::suggested("Other.Handler".into())), on_field(), None),
        (formats(&["adbe.pkcs7.sha1"]), on_field(), Some("format shall be")),
        (formats(&["adbe.pkcs7.detached"]), on_field().format(SignatureFormat::Cades), Some("format shall be")),
        (
            formats(&["ETSI.CAdES.detached", "adbe.pkcs7.detached"]),
            on_field().format(SignatureFormat::Pkcs7),
            Some("format shall be ETSI.CAdES.detached"),
        ),
        // Hash functions are only for RSA, and the key here is another.
        (digests.clone(), on_field(), None),
        (reasons(&["a", "b"]), on_field(), Some("reason shall be")),
        (reasons(&["a", "b"]), on_field().reason("c"), Some("reason shall be")),
        (reasons(&["a", "b"]), on_field().reason("b"), None),
        (reasons(&[]), on_field().reason("b"), Some("shall not state a reason")),
        (reasons(&[]), on_field(), None),
        (
            SeedValues { purpose: Some(SeedPurpose::Approval), ..none() },
            certify(AllowedChanges::Annotate),
            Some("approval signature"),
        ),
        (certification(AllowedChanges::None), on_field(), Some("certification signature with P 1")),
        (certification(AllowedChanges::None), certify(AllowedChanges::FillForms), Some("with P 1")),
        (certification(AllowedChanges::None), certify(AllowedChanges::None), None),
        (stamp, on_field(), Some("https://example.org/tsa")),
        // Attestations are for certification signatures.
        (attestations.clone(), on_field(), None),
        (attestations, certify(AllowedChanges::Annotate).attestation("y"), Some("legal attestation")),
        (revocation.clone(), on_field().format(SignatureFormat::Pkcs7), Some("revocation data")),
        (revocation, on_field().format(SignatureFormat::Pkcs7).revocation_data(&store), None),
        (lock(LockDocument::Yes), on_field(), Some("shall lock the document")),
        (lock(LockDocument::Yes), locked(Some(AllowedChanges::FillForms)), Some("shall lock the document")),
        (lock(LockDocument::Yes), locked(Some(AllowedChanges::None)), None),
        (lock(LockDocument::Yes), certify(AllowedChanges::None), None),
        (lock(LockDocument::No), certify(AllowedChanges::None), Some("shall not lock")),
        (lock(LockDocument::Auto), certify(AllowedChanges::None), None),
        (with_policy(&[""]), on_field(), Some("signature policy 1.2.3.4")),
        (with_policy(&[""]), on_field().policy(policy()).commitment("1.2"), None),
        (with_policy(&["1.3"]), on_field().policy(policy()).commitment("1.2"), Some("commitment type")),
        (with_policy(&["1.3"]), on_field().policy(policy()), None),
        (issued("root", None), on_field(), None),
        (issued("ca", None), on_field(), None),
        (issued("sub-ca", None), on_field(), Some("listed issuers")),
        (issued("ca", text(&["1.2.3"])), on_field(), Some("certificate policies")),
        (name("CN", "Signer p256"), on_field(), None),
        (name("2.5.4.3", "Signer rsa"), on_field(), Some("attributes")),
        (name("givenName", "Signer p256"), on_field(), Some("attributes")),
        (usage(&["11"]), on_field(), None),
        (usage(&["XXXXXXXX0"]), on_field(), None),
        (usage(&["0", "XX1"]), on_field(), Some("key usages")),
        (url("Browser"), on_field(), None),
        (url("ASSP"), on_field(), Some("type of the address")),
    ];
    for (i, (seeds, options, expected)) in cases.into_iter().enumerate() {
        match (sign_with(&seeded(&seeds), signer("p256"), options), expected) {
            (Ok(signed), None) => {
                assert!(verify(&signed)[0].is_trusted(), "case {i}");
                assert_eq!(messages(&signed), NONE, "case {i}");
            }
            (Err(error), Some(expected)) => assert!(error.contains(expected), "case {i}: {error}"),
            (result, _) => panic!("case {i}: {expected:?} {:?}", result.err()),
        }
    }
    // Hash functions for RSA.
    let bytes = seeded(&digests);
    let error = sign_with(&bytes, signer("rsa"), on_field()).unwrap_err();
    assert!(error.contains("one of SHA-512"), "{error}");
    let strong = signer("rsa").with_algorithm(SignatureAlgorithm::RsaPkcs1(Hash::Sha512)).unwrap();
    sign_with(&bytes, strong, on_field()).unwrap();
    // Revocation data without any, and in the other format.
    let empty = Store::default();
    let pkcs7 = || on_field().format(SignatureFormat::Pkcs7);
    assert!(sign_with(&bytes, signer("p256"), pkcs7().revocation_data(&empty)).unwrap_err().contains("no revocation"));
    let error = sign_with(&bytes, signer("p256"), on_field().revocation_data(&store)).unwrap_err();
    assert!(error.contains("adbe.pkcs7.detached"), "{error}");
}

/// Other programs do not always follow seed values, or write wrong ones.
#[test]
fn diagnostics_of_seed_values() {
    let bytes = seeded(&SeedValues { reasons: Some(Seed::suggested(strings(&["a"]))), ..SeedValues::default() });
    let document = Document::open(&bytes).unwrap();
    let field = document.form_fields().unwrap().remove(0);
    let seeds = field.dict.get_reference("SV").unwrap();

    // The values became binding after the signature.
    let signed = sign(&bytes, on_field().reason("b"));
    let strict = change_object(&signed, seeds, |d| d.set("Ff", 8));
    assert!(messages(&strict).iter().any(|m| m.contains("does not follow the seed values: the reason")));
    assert!(!forbidden(&strict).is_empty());

    for (key, value, expected) in [
        ("Reasons", Object::Integer(1), "an array of text strings"),
        ("MDP", Dictionary::new().with("P", 4).into(), "from 0 to 3"),
        ("TimeStamp", Dictionary::new().with("Ff", 1).into(), "needs a URL"),
        ("SubFilter", Object::name("adbe.pkcs7.detached"), "an array of names"),
        ("AddRevInfo", Object::name("true"), "a boolean"),
        ("LockDocument", Object::Boolean(true), "true, false or auto"),
        ("Type", Object::name("SVCert"), "shall be SV"),
        (
            "Cert",
            Dictionary::new().with("Subject", Object::Array(vec![PdfString::literal("x").into()])).into(),
            "DER-encoded certificates",
        ),
    ] {
        let wrong = change_object(&bytes, seeds, |d| d.insert(Name::new(key).unwrap(), value));
        let found = messages(&wrong);
        assert!(found.len() == 1 && found[0].contains(expected), "{key}: {found:?}");
        let error = Document::open(&wrong).unwrap().sign(&mut signer("p256"), on_field()).unwrap_err();
        assert_eq!(error.kind.clause(), "12.7.5.5", "{key}");
    }
    let direct = change_object(&bytes, field.id, |d| d.set("SV", Dictionary::new()));
    assert!(messages(&direct)[0].contains("SV shall be an indirect reference"));
    // Some programs write strings for hash functions.
    let text = change_object(&bytes, seeds, |d| {
        d.set("DigestMethod", Object::Array(vec![PdfString::literal("SHA512").into()]));
        d.set("Ff", 64);
    });
    assert!(messages(&text)[0].contains("DigestMethod shall be an array of names"));
    assert!(sign_with(&text, signer("rsa"), on_field()).unwrap_err().contains("SHA-512"));
    // A required absence of reasons without Reasons (Table 237).
    let silent = change_object(&bytes, seeds, |d| {
        d.remove(b"Reasons");
        d.set("Ff", 8);
    });
    let read = Document::open(&silent).unwrap().seed_values("author").unwrap().unwrap();
    assert_eq!(read.reasons, Some(Seed::required(Vec::new())));
    assert!(DocumentBuilder::new().set_seed_values("author", &SeedValues::default()).is_err());
}

#[test]
fn legal_attestations() {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    for n in [1, 2] {
        first.add_link(Rect::from_size(20.0, 20.0), Target::Uri(format!("https://example.org/{n}")));
    }
    let state = doc.add_ext_gstate(&ExtGState { flatness: Some(2.0), ..ExtGState::default() }).unwrap();
    first.resources().add(ResourceKind::ExtGState, state);
    doc.add_page(first).unwrap();
    doc.add_page(page()).unwrap();
    doc.set_open_action(Action::Script("app.beep();".into()));
    let bytes = doc.finish().unwrap();
    let document = Document::open(&bytes).unwrap();
    assert_eq!(document.legal_attestation().unwrap(), None);
    let found = document.legal_contents();
    let expected = [
        (LegalContent::JavaScriptActions, 1),
        (LegalContent::UriActions, 2),
        (LegalContent::Flatness, 1),
        (LegalContent::Annotations, 2),
    ];
    assert_eq!(found.contents.into_iter().collect::<Vec<_>>(), expected);

    assert!(document.sign(&mut signer("p256"), options().attestation("x")).is_err(), "no certification");
    let signed = sign(&bytes, options().certify(AllowedChanges::FillForms).attestation("Nur Verweise"));
    let certified = Document::open(&signed).unwrap();
    let legal = certified.legal_attestation().unwrap().unwrap();
    assert_eq!(legal.attestation.as_deref(), Some("Nur Verweise"));
    // With the widget of the signature.
    assert_eq!(legal.contents[&LegalContent::Annotations], 3);
    assert_eq!(legal.contents, certified.legal_contents().contents);
    assert_eq!(messages(&signed), NONE);
    // It belongs to what was signed, and cannot change.
    let changed = change_object(&signed, certified.catalog_id(), |d| {
        let legal = d.get_dictionary("Legal").unwrap().clone();
        d.set("Legal", legal.with("Attestation", PdfString::literal("x")));
    });
    assert_eq!(forbidden(&changed), ["the catalog entry Legal changed"]);

    // Wrong numbers and types in documents without signatures.
    let with = |dict: Dictionary| messages(&change_object(&bytes, document.catalog_id(), |d| d.set("Legal", dict)));
    let found = with(Dictionary::new().with("URIActions", 1).with("OptionalContent", 1));
    assert!(found.iter().any(|m| m.contains("URIActions 1, but there are 2")), "{found:?}");
    assert!(found.iter().any(|m| m.contains("OptionalContent") && m.contains("boolean")), "{found:?}");
    let found = with(Dictionary::new().with("LaunchActions", -1).with("Attestation", 1));
    assert!(found.iter().any(|m| m.contains("LaunchActions")) && found.iter().any(|m| m.contains("text string")));
}

fn with_fields() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    let font = doc.add_font(INTER).unwrap();
    let font = doc.add_field_font(font).unwrap();
    for name in ["a", "b"] {
        let field = doc.add_field(Field::text(name, TextField::new(TextStyle::new(font, 10.0)))).unwrap();
        first.add_widget(&mut doc, field, Widget::new(Rect::new(10.0, 150.0, 100.0, 170.0))).unwrap();
    }
    first.add_signature_field(&mut doc, "author", Rect::new(10.0, 100.0, 100.0, 140.0), None).unwrap();
    doc.add_page(first).unwrap();
    doc.add_page(page()).unwrap();
    doc.finish().unwrap()
}

#[test]
fn details_of_signatures() {
    let details = options().application("Beispiel", "1.2").authenticated(AuthenticationMethod::Password, 30);
    let first = sign(&with_fields(), details);
    let document = Document::open(&first).unwrap();
    let info = document.signatures().unwrap().remove(0);
    assert_eq!(info.application.as_deref(), Some("Beispiel 1.2"));
    assert_eq!((info.authentication, info.authentication_age), (Some(AuthenticationMethod::Password), Some(30)));
    assert_eq!(info.changes, None, "there is no earlier signature");
    // One field filled in, another described, one page changed.
    let mut form = document.fill_form().unwrap();
    form.set_fallback_font(INTER).unwrap().set_text("a", "x").unwrap();
    let filled = form.finish().unwrap();
    let changed = update(&filled, |document, update| {
        let field = document.form_fields().unwrap().into_iter().find(|f| f.name == "b").unwrap();
        update.set(field.id, field.dict.with("TU", PdfString::literal("B"))).unwrap();
        let page = document.pages().unwrap().remove(1);
        let content = update.add(Stream::new(Dictionary::new(), b"0 0 9 9 re f".to_vec()));
        update.set(page.id, page.dict.with("Contents", content)).unwrap();
    });
    let second = sign(&changed, options());
    assert_eq!(Document::open(&second).unwrap().signatures().unwrap()[1].changes, Some([1, 1, 1]));
    // The field of the second signature belongs to its own revision.
    let third = sign(&second, options());
    assert_eq!(Document::open(&third).unwrap().signatures().unwrap()[2].changes, Some([0, 0, 0]));
    assert_eq!(messages(&third), NONE);

    // A lock for a field that had none.
    let lock = FieldLock { fields: LockedFields::Only(strings(&["b"])), allowed: Some(AllowedChanges::FillForms) };
    let locked = sign(&first, on_field().lock(lock));
    assert_eq!(forbidden(&locked), NONE);
    let document = Document::open(&locked).unwrap();
    assert_eq!(document.allowed_changes().unwrap(), AllowedChanges::FillForms);
    assert!(document.annotate().is_err());

    // Wrong types.
    let value = Document::open(&first).unwrap().form_fields().unwrap().into_iter().find_map(|f| f.value).unwrap();
    let wrong = change_object(&first, value.as_reference().unwrap(), |d| {
        d.set("Changes", Object::Array(vec![1.into()]));
        d.set("Prop_AuthType", Object::name("Voice"));
        d.set("Prop_AuthTime", -1);
        d.set("Prop_Build", 1);
    });
    let found = messages(&wrong);
    for key in ["Changes", "Prop_AuthType", "Prop_AuthTime", "Prop_Build"] {
        assert!(found.iter().any(|m| m.contains(&format!("{key} shall be"))), "{key}: {found:?}");
    }
}

#[test]
fn records_of_the_validation() {
    let signed = sign(&with_fields(), options().time_stamp(&mut authority(5)));
    let document = Document::open(&signed).unwrap();
    assert_eq!(document.validation_records().unwrap(), []);
    let random = Some(Random::from_seed(b"ltv"));
    let data = document.add_stamped_validation_data(&store(), date(6), &mut authority(6), random).unwrap();
    assert_eq!(messages(&data), NONE);
    assert_eq!(forbidden(&data), NONE);
    let document = Document::open(&data).unwrap();
    let record = document.validation_records().unwrap().remove(0);
    assert_eq!(record.field.as_deref(), Some("Signature1"));
    assert_eq!(record.stamped, Some(date(6)));
    assert_eq!(record.created.map(|d| (d.year, d.month, d.day)), Some((2026, 6, 15)));

    // A time-stamp for something else, and wrong types.
    let dss = document.catalog().get_reference("DSS").unwrap();
    let store = document.file().get_dictionary(dss).unwrap();
    let id = store.get_dictionary("VRI").unwrap().iter().next().unwrap().1.as_reference().unwrap();
    let digest = Hash::Sha256.digest(b"other");
    let mut random = Random::from_seed(b"x");
    let token = telchar_file::pki::tsp::obtain(&mut authority(6), Hash::Sha256, &digest, &mut random).unwrap();
    let wrong = update(&data, |document, update| {
        let stream = update.add(Stream::new(Dictionary::new(), token));
        let record = document.file().get_dictionary(id).unwrap();
        update.set(id, record.with("TS", stream).with("TU", 1)).unwrap();
    });
    let record = Document::open(&wrong).unwrap().validation_records().unwrap().remove(0);
    assert_eq!((record.stamped, record.created), (None, None));
    assert!(messages(&wrong).iter().any(|m| m.contains("TU shall be a date")));
    // Data that only the record mentions is used as well.
    let hidden = change_object(&data, dss, |d| {
        d.remove(b"Certs");
        d.remove(b"CRLs");
    });
    assert_eq!(unknown_without_lists(&hidden), NONE);
}

/// A document with three pages and two templates.
fn with_templates() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    for _ in 0..3 {
        doc.add_page(page()).unwrap();
    }
    let mut template = PageBuilder::new(Rect::from_size(200.0, 100.0));
    template.content().rect(1.0, 2.0, 3.0, 4.0).fill(FillRule::NonZero);
    template.add_annotation(&mut doc, Annotation::note(9.0, 9.0, NoteIcon::Note).with_contents("Hinweis")).unwrap();
    doc.add_template("Anlage", template).unwrap();
    doc.add_template("leer", page()).unwrap();
    doc.finish().unwrap()
}

#[test]
fn pages_from_templates() {
    let bytes = with_templates();
    let document = Document::open(&bytes).unwrap();
    for position in 0..=3 {
        let new = document.instantiate_template("Anlage", position).unwrap();
        assert_eq!(messages(&new), NONE);
        let opened = Document::open(&new).unwrap();
        let pages = opened.pages().unwrap();
        assert_eq!(pages.len(), 4);
        assert_eq!(pages[position].media_box, Rect::from_size(200.0, 100.0));
        assert_eq!(opened.annotations(&pages[position]).unwrap().len(), 1);
    }
    assert!(document.instantiate_template("Anlage", 4).is_err());
    assert!(document.instantiate_template("fehlt", 0).is_err());

    for allowed in [AllowedChanges::FillForms, AllowedChanges::Annotate] {
        let signed = sign(&bytes, options().certify(allowed));
        let once = Document::open(&signed).unwrap().instantiate_template("Anlage", 1).unwrap();
        let twice = Document::open(&once).unwrap().instantiate_template("leer", 4).unwrap();
        assert_eq!(forbidden(&twice), NONE);
        assert!(verify(&sign(&twice, options())).iter().all(SignatureReport::is_trusted));

        // Other pages are no templates, whatever they claim.
        let pages = Document::open(&once).unwrap().pages().unwrap();
        let page = &pages[1];
        let other = update(&once, |_, update| {
            let content = update.add(Stream::new(Dictionary::new(), b"0 0 9 9 re f".to_vec()));
            update.set(page.id, page.dict.clone().with("Contents", content)).unwrap();
        });
        assert!(forbidden(&other)[0].contains("the page made from the template Anlage"), "{:?}", forbidden(&other));
        let size = change_object(&once, page.id, |d| d.set("MediaBox", Rect::from_size(20.0, 10.0).to_object()));
        assert!(forbidden(&size)[0].contains("the page made from the template Anlage"));
        let action = change_object(&once, page.id, |d| d.set("AA", Dictionary::new()));
        assert!(!forbidden(&action).is_empty());
        let unnamed = change_object(&once, page.id, |d| {
            d.remove(b"TemplateInstantiated");
        });
        assert!(forbidden(&unnamed).contains(&"pages were added or removed".to_owned()));
        // The other pages still count.
        let rotated = change_object(&once, pages[0].id, |d| d.set("Rotate", 90));
        assert_eq!(forbidden(&rotated), ["page 1 changed"]);
        let root = document.catalog().get_reference("Pages").unwrap();
        // An object that only some viewers find, as its generation is wrong.
        for id in [pages[0].id, root] {
            let hidden = change_object(&once, id, |d| d.set("Rotate", ObjectId::new(root.number, 7).unwrap()));
            assert!(forbidden(&hidden).contains(&"the attributes of the pages changed".to_owned()));
        }
        let inherited = change_object(&once, root, |d| d.set("Rotate", 90));
        assert!(forbidden(&inherited).contains(&"page 1 changed".to_owned()));
        let moved = change_list(&once, root, "Kids", |kids| kids.swap(0, 2));
        assert!(!forbidden(&moved).is_empty());
        let removed = change_list(&once, root, "Kids", |kids| drop(kids.remove(0)));
        assert!(!forbidden(&change_object(&removed, root, |d| d.set("Count", 3))).is_empty());
    }
    // Annotations of such a page are free only on the third level.
    let annotated = |allowed| {
        let signed = sign(&bytes, options().certify(allowed));
        let once = Document::open(&signed).unwrap().instantiate_template("Anlage", 1).unwrap();
        let document = Document::open(&once).unwrap();
        let note = document.annotations(&document.pages().unwrap()[1]).unwrap()[0].id.unwrap();
        forbidden(&change_object(&once, note.object(), |d| d.set("Contents", PdfString::literal("x"))))
    };
    assert_eq!(annotated(AllowedChanges::Annotate), NONE);
    assert!(!annotated(AllowedChanges::FillForms).is_empty());
    let signed = sign(&bytes, options().certify(AllowedChanges::None));
    assert!(Document::open(&signed).unwrap().instantiate_template("leer", 0).is_err());
}

/// A form, and a template with fields.
fn with_template_fields() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let style = TextStyle::new(doc.add_field_font(font).unwrap(), 11.0);
    let mut first = page();
    let name = doc.add_field(Field::text("name", TextField::new(style))).unwrap();
    first.add_widget(&mut doc, name, Widget::new(Rect::new(100.0, 10.0, 200.0, 30.0))).unwrap();
    doc.add_page(first).unwrap();
    let mut template = page();
    for (i, name) in ["name", "row.sum"].into_iter().enumerate() {
        let field = Field::text(name, TextField::new(style));
        let field = field.with_script(FieldEvent::Calculate, "event.value = 1;");
        let field = doc.add_template_field(field).unwrap();
        for x in [80.0, 190.0] {
            let y = 40.0 * i as f64;
            template.add_widget(&mut doc, field, Widget::new(Rect::new(x, y, x + 100.0, y + 20.0))).unwrap();
        }
    }
    let news = doc.add_template_field(Field::check_box("news", false)).unwrap();
    template.add_widget(&mut doc, news, Widget::new(Rect::new(80.0, 150.0, 95.0, 165.0))).unwrap();
    let go = Field::button("go", style, "Go", Some(Action::Script("app.beep();".into())));
    let go = doc.add_template_field(go).unwrap();
    template.add_widget(&mut doc, go, Widget::new(Rect::new(80.0, 120.0, 120.0, 140.0))).unwrap();
    template.add_signature_field(&mut doc, "author", Rect::new(200.0, 100.0, 290.0, 140.0), None).unwrap();
    doc.add_template("Anlage", template).unwrap();
    doc.finish().unwrap()
}

#[test]
fn fields_of_templates_after_signing() {
    let bytes = with_template_fields();
    assert_eq!(messages(&bytes), NONE);
    let signed = sign(&bytes, options().certify(AllowedChanges::FillForms));
    let once = Document::open(&signed).unwrap().instantiate_template("Anlage", 1).unwrap();
    assert_eq!(messages(&once), NONE);
    assert_eq!(forbidden(&once), NONE);
    let twice = Document::open(&once).unwrap().instantiate_template("Anlage", 1).unwrap();
    assert_eq!(forbidden(&twice), NONE);

    // The new fields can be filled in and signed.
    let document = Document::open(&twice).unwrap();
    let names: Vec<String> = document.form().unwrap().unwrap().fields.into_iter().map(|f| f.name).collect();
    assert!(names.contains(&"P2_Anlage.name".to_owned()) && names.contains(&"row.sum".to_owned()), "{names:?}");
    assert!(names.contains(&"P2_Anlage_2.row.sum".to_owned()), "{names:?}");
    let mut form = document.fill_form().unwrap();
    form.set_text("P2_Anlage.name", "x").unwrap().set_text("row.sum", "7").unwrap();
    form.set_checked("news", true).unwrap().set_text("name", "y").unwrap();
    let filled = form.finish().unwrap();
    assert_eq!(forbidden(&filled), NONE);
    let again = sign(&filled, options().field("P2_Anlage_2.author"));
    assert_eq!(messages(&again), NONE);
    assert!(verify(&again).iter().all(SignatureReport::is_trusted), "{:?}", verify(&again));

    // Everything else about them still counts.
    let document = Document::open(&once).unwrap();
    let form = document.form().unwrap().unwrap();
    let field = |name: &str| form.field(name).unwrap();
    let refused = |what: &str, changed: &[u8]| assert!(!forbidden(changed).is_empty(), "{what}");
    let empty = Dictionary::new;
    refused("Ff", &change_object(&once, field("row.sum").id, |d| d.set("Ff", 2)));
    refused("AA", &change_object(&once, field("row.sum").id, |d| d.set("AA", empty())));
    refused(
        "Rect",
        &change_object(&once, field("row.sum").widgets[1], |d| {
            d.set("Rect", Rect::new(0.0, 0.0, 300.0, 200.0).to_object());
        }),
    );
    refused("A", &change_object(&once, field("go").id, |d| d.set("A", empty())));
    refused("AP", &change_object(&once, field("go").id, |d| d.set("AP", empty())));
    refused("AA of a button", &change_object(&once, field("news").id, |d| d.set("AA", empty())));
    let row = document.file().get_dictionary(field("row.sum").id).unwrap().get_reference("Parent").unwrap();
    refused("V", &change_object(&once, row, |d| d.set("V", 1)));
    let page = document.pages().unwrap()[1].clone();
    refused("last widget", &change_list(&once, page.id, "Annots", |list| drop(list.pop())));
    refused("first widget", &change_list(&once, page.id, "Annots", |list| drop(list.remove(0))));
    let tree = document.catalog().get_reference("Pages").unwrap();
    refused("Count", &change_object(&once, tree, |d| d.set("Count", 1)));
    // The widget of a field of another page.
    let name = field("name").id;
    refused("widget", &change_list(&once, page.id, "Annots", |list| list.push(name.into())));
    let mut catalog = document.catalog().clone();
    let mut dict = document.file().resolve(catalog.get("AcroForm").unwrap()).unwrap().as_dictionary().unwrap().clone();
    let mut order = dict.get_array("CO").unwrap().to_vec();
    order.push(name.into());
    dict.set("CO", Object::Array(order));
    catalog.set("AcroForm", dict);
    refused("CO", &update(&once, |document, update| update.set(document.catalog_id(), catalog).unwrap()));

    // A field of the same name belongs to the signed revision.
    let document = Document::open(&signed).unwrap();
    let same = [vec![PageTemplate::new("Anlage").rename(false)]];
    assert!(document.insert_pages(1, &same).unwrap_err().message.contains("cannot get more widgets"));
}

#[test]
fn signed_fields_are_not_copied() {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    first.add_signature_field(&mut doc, "author", Rect::new(10.0, 100.0, 100.0, 140.0), None).unwrap();
    doc.add_page(first).unwrap();
    doc.name_page("cover", 0).unwrap();
    let plain = doc.finish().unwrap();
    let signed = sign(&plain, options().field("author"));
    let target = Document::open(&plain).unwrap();
    let copy = |source: &[u8]| {
        let source = Document::open(source).unwrap();
        target.insert_pages(0, &[vec![PageTemplate::new("cover").in_document(&source)]])
    };
    assert_eq!(messages(&copy(&plain).unwrap().bytes), NONE);
    assert!(copy(&signed).unwrap_err().message.contains("is signed"));
}

#[test]
fn locks_hold_for_fields_of_templates() {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    let lock = FieldLock { fields: LockedFields::All, allowed: None };
    first.add_signature_field(&mut doc, "author", Rect::new(10.0, 100.0, 100.0, 140.0), Some(&lock)).unwrap();
    doc.add_page(first).unwrap();
    let mut template = page();
    let news = doc.add_template_field(Field::check_box("news", false)).unwrap();
    template.add_widget(&mut doc, news, Widget::new(Rect::new(80.0, 150.0, 95.0, 165.0))).unwrap();
    doc.add_template("Anlage", template).unwrap();
    let locked = sign(&doc.finish().unwrap(), on_field());
    let new = Document::open(&locked).unwrap().instantiate_template("Anlage", 0).unwrap();
    assert!(forbidden(&new).iter().any(|m| m.contains("news was added")), "{:?}", forbidden(&new));
}

/// A tagged document with a text annotation in an `Annot` element.
fn tagged() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    doc.add_element(Some(root), StandardType::P).unwrap();
    doc.add_page(page()).unwrap();
    annotate(&doc.finish().unwrap(), "Document")
}

fn element(document: &Document<'_>, name: &str) -> ObjectId {
    let tree = document.structure().unwrap().unwrap();
    tree.elements.iter().find(|e| e.name == name).unwrap().id.unwrap()
}

fn elements(bytes: &[u8]) -> usize {
    Document::open(bytes).unwrap().structure().unwrap().unwrap().elements.len()
}

fn annotate(bytes: &[u8], parent: &str) -> Vec<u8> {
    let document = Document::open(bytes).unwrap();
    let mut annotator = document.annotate().unwrap();
    let note = Annotation::note(9.0, 9.0, NoteIcon::Note).with_contents("Hinweis");
    annotator.add_tagged(0, note, element(&document, parent)).unwrap();
    annotator.finish().unwrap()
}

#[test]
fn structure_of_signed_documents() {
    let signed = sign(&tagged(), options());
    // Annotations with their elements come and go.
    let added = annotate(&annotate(&signed, "P"), "Document");
    assert_eq!(forbidden(&added), NONE);
    assert_eq!(elements(&added), 5);
    assert_eq!(forbidden(&annotate(&signed, "Annot")), NONE);
    let document = Document::open(&signed).unwrap();
    let note = document.annotations(&document.pages().unwrap()[0]).unwrap()[0].id.unwrap();
    let mut annotator = document.annotate().unwrap();
    annotator.remove(note).unwrap();
    let removed = annotator.finish().unwrap();
    assert_eq!(elements(&removed), 2);
    assert_eq!(forbidden(&removed), NONE);

    // Other changes of the structure are not permitted.
    let (root, p) = (element(&document, "Document"), element(&document, "P"));
    let is_reported = |bytes: &[u8]| {
        let changes = forbidden(bytes);
        assert!(changes.iter().any(|c| c.contains("the logical structure")), "{changes:?}");
    };
    is_reported(&change_object(&signed, p, |d| d.set("ActualText", PdfString::literal("x"))));
    is_reported(&change_object(&added, p, |d| d.set("S", Object::name("H1"))));
    is_reported(&change_list(&signed, root, "K", |kids| kids.reverse()));
    is_reported(&change_list(&signed, root, "K", |kids| kids.retain(|o| o.as_reference() != Some(p))));
    let with_element = |kind: &'static str, kid: Option<Object>| {
        let mut dict = Dictionary::new()
            .with("Type", Object::name("StructElem"))
            .with("S", Object::name(kind))
            .with("P", root)
            .with("Pg", document.pages().unwrap()[0].id);
        if let Some(kid) = kid {
            dict.set("K", kid);
        }
        update(&signed, |document, update| {
            let id = update.add(dict);
            let parent = document.file().get_dictionary(root).unwrap();
            let mut kids = parent.get_array("K").unwrap().to_vec();
            kids.push(id.into());
            update.set(root, parent.with("K", Object::Array(kids))).unwrap();
        })
    };
    is_reported(&with_element("P", None));
    is_reported(&with_element("Annot", None));
    is_reported(&with_element("Annot", Some(Object::Integer(0))));
    // The annotation is an old one, which has its place already.
    let objr = Dictionary::new().with("Type", Object::name("OBJR")).with("Obj", note.object());
    is_reported(&with_element("Annot", Some(objr.into())));
    let tree = document.structure().unwrap().unwrap().root;
    is_reported(&change_object(&signed, tree, |d| {
        // A new key, as if another content stream had an element.
        let nums = Object::Array(vec![99.into(), Object::Array(vec![p.into()])]);
        d.set("ParentTree", Dictionary::new().with("Nums", nums));
    }));
    let map = Dictionary::new().with("Text", Object::name("H1"));
    is_reported(&change_object(&signed, tree, |d| d.set("RoleMap", map)));

    // Where annotations are not permitted, the structure is fixed.
    let signed = sign(&tagged(), options().certify(AllowedChanges::FillForms));
    assert!(Document::open(&signed).unwrap().annotate().is_err());
    assert_eq!(forbidden(&sign(&signed, options())), NONE);
    is_reported(&change_object(&signed, p, |d| d.set("Alt", PdfString::literal("x"))));
}

/// The children of an element that is no indirect object are compared, too.
#[test]
fn direct_structure_elements() {
    let bytes = tagged();
    let document = Document::open(&bytes).unwrap();
    let (root, p) = (element(&document, "Document"), element(&document, "P"));
    let bytes = change_list(&bytes, root, "K", |kids| {
        let direct = Dictionary::new().with("S", Object::name("Sect")).with("P", root);
        kids[0] = direct.with("K", Object::Array(vec![p.into()])).into();
    });
    let signed = sign(&bytes, options());
    assert_eq!(forbidden(&signed), NONE);
    let changed = change_object(&signed, p, |d| {
        let content = Dictionary::new().with("Type", Object::name("MCR")).with("MCID", 0);
        d.set("K", content.with("Pg", document.pages().unwrap()[0].id));
    });
    assert!(!forbidden(&changed).is_empty());
}

#[test]
fn documents_for_recipients() {
    let path = |name: &str| format!("{}/../../{name}", env!("CARGO_MANIFEST_DIR"));
    let read = |name: &str| std::fs::read_to_string(path(&format!("tests/fixtures/pki/{name}"))).unwrap();
    let recipient = |name: &str| {
        let (key, certificate) = (read(&format!("{name}.key")), read(&format!("to-{name}.pem")));
        KeyRecipient::from_pem(&key, &certificate, Random::from_seed(b"r")).unwrap()
    };
    let bytes = std::fs::read(path("examples/output/encrypted-recipients.pdf")).unwrap();
    assert!(Document::open(&bytes).is_err());
    assert!(Document::open_with_password(&bytes, "owner").is_err());
    let names = ["rsa", "p256", "p384"];
    let opened: Vec<_> =
        names.iter().filter(|n| Document::open_with_recipient(&bytes, &mut recipient(n)).is_ok()).collect();
    assert!(!opened.is_empty() && opened.len() < names.len(), "{opened:?}");
    let document = Document::open_with_recipient(&bytes, &mut recipient(opened[0])).unwrap();
    assert!(!document.pages().unwrap().is_empty());
    assert_eq!(document.check(), vec![]);
    // Documents without encryption need no recipient.
    let plain = std::fs::read(path("examples/output/signed.pdf")).unwrap();
    assert!(Document::open_with_recipient(&plain, &mut recipient("rsa")).is_ok());
}
