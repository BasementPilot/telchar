#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]
//! Integration tests for public-key security handlers (ISO 32000-2 7.6.5).

use telchar_file::pki::envelope::{EncryptionPadding, KeyRecipient};
use telchar_file::pki::{Certificate, Error as PkiError};
use telchar_file::{
    Access, CryptMethod, Encryption, EncryptionAlgorithm, FileWriter, IncrementalUpdate, PdfFile, Permissions, Random,
    RecipientRights, SecurityHandler, TrailerInfo, Version, XrefMode, check_file,
};
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_syntax::{Dictionary, ErrorKind, Object, ObjectId, PdfString, Stream};

const SECRET: &[u8] = b"a secret that shall not be readable";
const PRINTING: Permissions = Permissions { print: true, ..Permissions::NONE };

fn path(name: &str) -> String {
    format!("{}/../../tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(path(&format!("encryption/pyhanko-{name}.pdf"))).unwrap()
}

fn certificate(name: &str) -> Certificate {
    let text = std::fs::read_to_string(path(&format!("pki/to-{name}.pem"))).unwrap();
    Certificate::from_pem(&text).unwrap().remove(0)
}

fn recipient(name: &str) -> KeyRecipient {
    let read = |file: String| std::fs::read_to_string(path(&format!("pki/{file}"))).unwrap();
    KeyRecipient::from_pem(&read(format!("{name}.key")), &read(format!("to-{name}.pem")), Random::from_seed(b"blind"))
        .unwrap()
}

fn open<'a>(bytes: &'a [u8], name: &str) -> telchar_syntax::Result<PdfFile<'a>> {
    PdfFile::parse_with_recipient(bytes, &mut recipient(name))
}

struct Ids {
    info: ObjectId,
    metadata: ObjectId,
    attached: ObjectId,
}

fn write(mode: XrefMode, encryption: Encryption) -> telchar_syntax::Result<(Vec<u8>, Ids)> {
    let mut w = FileWriter::new(Version::PDF_2_0);
    w.set_xref_mode(mode)?;
    w.set_encryption(encryption.with_random(Random::from_seed(b"recipients")))?;
    let pages = w.add(Dictionary::new().with("Type", Object::name("Pages")).with("Kids", vec![]).with("Count", 0));
    let info = w.add(Dictionary::new().with("Title", PdfString::literal(SECRET)));
    let typed = |name: &'static str, data: &[u8]| {
        Stream::new(Dictionary::new().with("Type", Object::name(name)), data.to_vec())
    };
    let metadata = w.add(typed("Metadata", b"<xmp/>"));
    let attached = w.add(typed("EmbeddedFile", b"an attachment"));
    let root =
        w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages).with("Metadata", metadata));
    Ok((w.write(&TrailerInfo { root, info: Some(info) })?, Ids { info, metadata, attached }))
}

fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|w| w == part)
}

fn title(file: &PdfFile<'_>, id: ObjectId) -> Vec<u8> {
    match file.get_dictionary(id).unwrap().get("Title") {
        Some(Object::String(s)) => s.as_bytes().to_vec(),
        other => panic!("{other:?}"),
    }
}

fn data(file: &PdfFile<'_>, id: ObjectId) -> telchar_syntax::Result<Vec<u8>> {
    decode_stream(file.get(id)?.unwrap().as_stream().unwrap(), &DecodeLimits::default())
}

#[test]
fn round_trips() {
    let names = ["rsa", "p256", "p384", "p521", "bp256", "bp384", "bp512"];
    let all: Vec<Certificate> = names.iter().map(|n| certificate(n)).collect();
    for mode in [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams] {
        for (algorithm, method) in
            [(EncryptionAlgorithm::Aes256Cbc, CryptMethod::AesV3), (EncryptionAlgorithm::Aes256Gcm, CryptMethod::AesV4)]
        {
            let encryption = Encryption::for_recipients(&all[..2], RecipientRights::User(PRINTING))
                .and_recipients(&all[1..], RecipientRights::Owner)
                .with_algorithm(algorithm);
            let (bytes, ids) = write(mode, encryption).unwrap();
            assert!(!contains(&bytes, SECRET) && !contains(&bytes, b"<xmp/>"));
            for name in names {
                let file = open(&bytes, name).unwrap();
                let info = file.encryption().unwrap();
                assert_eq!(info.handler, SecurityHandler::PublicKey);
                assert_eq!((info.streams, info.key_bits, info.revision), (method, 256, 0));
                // The first group counts for somebody in both.
                let expected = if ["rsa", "p256"].contains(&name) {
                    (Access::User, PRINTING)
                } else {
                    (Access::Owner, Permissions::ALL)
                };
                assert_eq!((info.access, info.allowed()), expected, "{name}");
                assert_eq!(check_file(&file), [], "{mode:?} {algorithm:?}");
                assert_eq!(title(&file, ids.info), SECRET);
                assert_eq!(data(&file, ids.metadata).unwrap(), b"<xmp/>");
            }
        }
    }
}

#[test]
fn others_cannot_open_the_file() {
    let encryption = Encryption::for_recipients(&[certificate("rsa")], RecipientRights::Owner);
    let (bytes, _) = write(XrefMode::Table, encryption).unwrap();
    let error = open(&bytes, "p256").unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidPassword);
    assert!(error.message.contains("not encrypted for this certificate"));
    for error in [PdfFile::parse(&bytes).unwrap_err(), PdfFile::parse_with_password(&bytes, "x").unwrap_err()] {
        assert_eq!(error.kind, ErrorKind::InvalidPassword);
        assert!(error.message.contains("private key"), "{error}");
    }
    assert_eq!(PdfFile::security_handler_name(&bytes).unwrap().as_deref(), Some("Adobe.PubSec"));
    // A key does no harm for files that need none, or only a password.
    let (bytes, _) = write(XrefMode::Table, Encryption::new("", "owner")).unwrap();
    assert_eq!(open(&bytes, "rsa").unwrap().encryption().unwrap().access, Access::User);
    let (bytes, _) = write(XrefMode::Table, Encryption::new("user", "owner")).unwrap();
    assert_eq!(open(&bytes, "rsa").unwrap_err().kind, ErrorKind::InvalidPassword);
}

/// The entries that Tables 23, 25 and 27 ask for.
#[test]
fn encryption_dictionary() {
    let encryption = Encryption::for_recipients(&[certificate("rsa")], RecipientRights::User(PRINTING))
        .and_recipients(&[certificate("p256")], RecipientRights::Owner)
        .with_key_padding(EncryptionPadding::Oaep(telchar_file::Hash::Sha256, telchar_file::Hash::Sha256))
        .with_plain_metadata();
    let (bytes, ids) = write(XrefMode::Table, encryption).unwrap();
    assert!(contains(&bytes, b"<xmp/>") && !contains(&bytes, SECRET));
    for name in ["rsa", "p256"] {
        let file = open(&bytes, name).unwrap();
        assert!(!file.encryption().unwrap().encrypt_metadata);
        assert_eq!(check_file(&file), []);
        assert_eq!((data(&file, ids.metadata).unwrap(), title(&file, ids.info)), (b"<xmp/>".to_vec(), SECRET.to_vec()));
    }
    let file = open(&bytes, "rsa").unwrap();
    let dict = file.get_dictionary(file.trailer().get_reference("Encrypt").unwrap()).unwrap();
    assert_eq!(dict.get_name("Filter").unwrap(), "Adobe.PubSec");
    assert_eq!(dict.get_name("SubFilter").unwrap(), "adbe.pkcs7.s5");
    assert_eq!((dict.get_integer("V"), dict.get("R"), dict.get("Recipients")), (Some(5), None, None));
    let filter = dict.get_dictionary("CF").unwrap().get_dictionary("DefaultCryptFilter").unwrap();
    assert_eq!(filter.get_integer("Length"), Some(256));
    assert_eq!(filter.get("EncryptMetadata"), Some(&Object::Boolean(false)));
    assert_eq!(filter.get_array("Recipients").unwrap().len(), 2);
}

#[test]
fn only_embedded_files() {
    let encryption =
        Encryption::for_recipients(&[certificate("rsa")], RecipientRights::Owner).with_only_embedded_files();
    let (bytes, ids) = write(XrefMode::Table, encryption).unwrap();
    assert!(contains(&bytes, SECRET) && !contains(&bytes, b"an attachment"));
    let file = open(&bytes, "rsa").unwrap();
    assert_eq!(data(&file, ids.attached).unwrap(), b"an attachment");
    assert_eq!(check_file(&file), []);
    // Everybody can read the rest.
    for file in [PdfFile::parse(&bytes).unwrap(), open(&bytes, "p256").unwrap()] {
        assert_eq!(file.encryption().unwrap().access, Access::Locked);
        assert_eq!(title(&file, ids.info), SECRET);
        assert_eq!(data(&file, ids.attached).unwrap_err().kind, ErrorKind::InvalidPassword);
    }
    let limited = Encryption::for_recipients(&[certificate("rsa")], RecipientRights::User(PRINTING));
    let error = write(XrefMode::Table, limited.with_only_embedded_files()).err().unwrap();
    assert_eq!(error.kind, ErrorKind::InvalidEncryption);
}

#[test]
fn unsuitable_recipients() {
    let refused = |encryption: Encryption| write(XrefMode::Table, encryption).err().unwrap().kind;
    assert_eq!(refused(Encryption::for_recipients(&[], RecipientRights::Owner)), ErrorKind::InvalidEncryption);
    // Table 27: one object for each set of permissions.
    let twice = Encryption::for_recipients(&[certificate("rsa")], RecipientRights::Owner)
        .and_recipients(&[certificate("p256")], RecipientRights::Owner);
    assert_eq!(refused(twice), ErrorKind::InvalidEncryption);
    // The key may only sign.
    let text = std::fs::read_to_string(path("pki/rsa.pem")).unwrap();
    let signing = Certificate::from_pem(&text).unwrap();
    assert_eq!(refused(Encryption::for_recipients(&signing, RecipientRights::Owner)), ErrorKind::InvalidEncryption);
    let wrong = KeyRecipient::from_pem(
        &std::fs::read_to_string(path("pki/p256.key")).unwrap(),
        &std::fs::read_to_string(path("pki/to-rsa.pem")).unwrap(),
        Random::from_seed(b""),
    );
    assert!(matches!(wrong, Err(PkiError::Key(_))));
}

#[test]
fn updates_and_macs() {
    let encryption = Encryption::for_recipients(&[certificate("rsa")], RecipientRights::User(PRINTING))
        .and_recipients(&[certificate("p256")], RecipientRights::Owner)
        .with_mac();
    let (bytes, ids) = write(XrefMode::Stream, encryption).unwrap();
    // Printing does not include changes.
    let file = open(&bytes, "rsa").unwrap();
    assert_eq!(file.verify_mac(), Some(Ok(())));
    let mut update = IncrementalUpdate::new(&file);
    update.set(ids.info, Dictionary::new().with("Title", PdfString::literal("new"))).unwrap();
    assert_eq!(update.write().unwrap_err().kind, ErrorKind::InvalidPassword);

    let file = open(&bytes, "p256").unwrap();
    let mut update = IncrementalUpdate::new(&file);
    update.set(ids.info, Dictionary::new().with("Title", PdfString::literal(SECRET.repeat(2)))).unwrap();
    let second = update.write().unwrap();
    assert!(!contains(&second, SECRET));
    for name in ["rsa", "p256"] {
        let file = open(&second, name).unwrap();
        assert_eq!(title(&file, ids.info), SECRET.repeat(2));
        assert_eq!(file.verify_mac(), Some(Ok(())));
        assert_eq!(check_file(&file), []);
        assert_eq!(title(&file.revision(bytes.len()).unwrap(), ids.info), SECRET);
    }
}

#[test]
fn files_of_pyhanko() {
    let limited = Permissions { print: true, print_high_quality: true, copy: true, ..Permissions::NONE };
    for (name, version, bits, method) in [
        ("s4-rc4-40", 1, 40, CryptMethod::Rc4),
        ("s4-rc4-128", 2, 128, CryptMethod::Rc4),
        ("s3-rc4-128", 2, 128, CryptMethod::Rc4),
        ("rc4-128", 4, 128, CryptMethod::Rc4),
        ("aes-128", 4, 128, CryptMethod::AesV2),
        ("aes-128-plain-metadata", 4, 128, CryptMethod::AesV2),
        ("aes-256", 5, 256, CryptMethod::AesV3),
        ("aes-256-plain-metadata", 5, 256, CryptMethod::AesV3),
        ("aes-256-oaep", 5, 256, CryptMethod::AesV3),
        ("aes-256-mac", 5, 256, CryptMethod::AesV3),
        ("aes-256-gcm", 6, 256, CryptMethod::AesV4),
    ] {
        let bytes = fixture(name);
        let file = open(&bytes, "rsa").unwrap();
        let info = file.encryption().unwrap();
        assert_eq!(
            (info.version, info.key_bits, info.streams, info.strings),
            (version, bits, method, method),
            "{name}"
        );
        assert_eq!((info.access, info.allowed()), (Access::User, limited), "{name}");
        assert_eq!(info.encrypt_metadata, !name.ends_with("metadata"), "{name}");
        assert_eq!(file.verify_mac(), name.ends_with("mac").then_some(Ok(())), "{name}");
        check_contents(&file, name);
        assert_eq!(open(&bytes, "p256").unwrap_err().kind, ErrorKind::InvalidPassword, "{name}");
    }
    let bytes = fixture("several");
    for (name, access) in [("p256", Access::User), ("rsa", Access::Owner), ("p384", Access::Owner)] {
        let file = open(&bytes, name).unwrap();
        assert_eq!(file.encryption().unwrap().access, access, "{name}");
        check_contents(&file, name);
    }
}

/// Streams can have a crypt filter with other recipients (7.6.6).
#[test]
fn crypt_filters_with_their_own_recipients() {
    let bytes = fixture("two-filters");
    let special = |file: &PdfFile<'_>| {
        let id = file.object_ids().find(|id| {
            let body = file.get(*id).ok().flatten();
            // Only the dictionary of the stream is needed to find it.
            body.is_none() || body.is_some_and(|b| b.dictionary().is_some_and(|d| d.contains_key("Special")))
        });
        data(file, id.unwrap())
    };
    let file = open(&bytes, "rsa").unwrap();
    check_contents(&file, "two filters");
    assert_eq!(special(&file).unwrap_err().kind, ErrorKind::InvalidPassword);
    let file = open(&bytes, "p384").unwrap();
    check_contents(&file, "two filters");
    assert_eq!(special(&file).unwrap(), b"for p384 only");
    // The default filter counts for opening the file.
    assert_eq!(open(&bytes, "p256").unwrap_err().kind, ErrorKind::InvalidPassword);
}

fn check_contents(file: &PdfFile<'_>, name: &str) {
    let info = file.trailer().get_reference("Info").unwrap();
    let title = telchar_syntax::text::decode_text_string(&title(file, info)).unwrap();
    assert_eq!(title.text, "Geheime Übersicht", "{name}");
    let metadata = file.get_dictionary(file.root().unwrap()).unwrap().get_reference("Metadata").unwrap();
    assert!(data(file, metadata).unwrap().starts_with(b"<?xpacket"), "{name}");
    let found = file.object_ids().any(|id| {
        file.get(id).is_ok_and(|body| body.unwrap().as_stream().is_some())
            && contains(&data(file, id).unwrap(), b"% secret content")
    });
    assert!(found, "{name}");
}

/// Opens a file with a changed encryption dictionary.
fn with_dictionary(name: &str, change: impl Fn(&mut Dictionary)) -> telchar_syntax::Result<Vec<String>> {
    let bytes = fixture(name);
    let file = open(&bytes, "rsa").unwrap();
    let mut dict = file.get_dictionary(file.trailer().get_reference("Encrypt").unwrap()).unwrap();
    change(&mut dict);
    let mut body = Vec::new();
    telchar_syntax::write_object(&mut body, &Object::Dictionary(dict)).unwrap();
    let at = bytes.windows(8).rposition(|w| w == b"/Encrypt").unwrap() + 8;
    let end = at + bytes[at..].iter().position(|&b| b == b'R').unwrap() + 1;
    let changed = [&bytes[..at], &body, &bytes[end..]].concat();
    let file = open(&changed, "rsa")?;
    Ok(check_file(&file).into_iter().map(|d| d.clause.to_string()).collect())
}

#[test]
fn malformed_encryption_dictionaries() {
    let filter = |change: fn(&mut Dictionary)| {
        move |d: &mut Dictionary| {
            let mut filters = d.get_dictionary("CF").unwrap().clone();
            let mut filter = filters.get_dictionary("DefaultCryptFilter").unwrap().clone();
            change(&mut filter);
            filters.set("DefaultCryptFilter", filter);
            d.set("CF", filters);
        }
    };
    assert!(with_dictionary("aes-256", |_| {}).is_ok());
    let kind = |name: &str, change: &dyn Fn(&mut Dictionary)| with_dictionary(name, change).unwrap_err().kind;
    let invalid = ErrorKind::InvalidEncryption;
    assert_eq!(kind("aes-256", &|d| d.set("SubFilter", Object::name("other"))), ErrorKind::Unsupported("7.6.2"));
    assert_eq!(kind("aes-256", &|d| d.set("SubFilter", Object::name("adbe.pkcs7.s4"))), invalid);
    assert_eq!(kind("aes-256", &|d| d.set("V", 3)), ErrorKind::Unsupported("7.6.2"));
    assert_eq!(kind("s4-rc4-128", &|d| d.set("V", 4)), invalid);
    assert_eq!(kind("s4-rc4-128", &|d| d.set("Length", 129)), invalid);
    assert_eq!(kind("s4-rc4-128", &|d| drop(d.remove(b"Recipients"))), invalid);
    assert_eq!(kind("aes-256", &filter(|f| drop(f.remove(b"Recipients")))), invalid);
    assert_eq!(kind("aes-256", &filter(|f| f.set("Recipients", vec![1.into()]))), invalid);
    assert_eq!(kind("aes-256", &filter(|f| f.set("Recipients", vec![]))), ErrorKind::InvalidPassword);
    let broken = filter(|f| f.set("Recipients", vec![PdfString::literal("no CMS").into()]));
    assert_eq!(kind("aes-256", &broken), invalid);
    assert_eq!(kind("aes-256", &filter(|f| f.set("CFM", Object::name("AESV2")))), ErrorKind::Unsupported("7.6.6"));
    assert_eq!(kind("aes-256", &filter(|f| f.set("EncryptMetadata", 1))), invalid);
    assert_eq!(kind("rc4-128", &filter(|f| f.set("Length", 300))), invalid);
}

/// Random damage has to give errors, not panics.
#[test]
fn mutated_files() {
    let mut random = Random::from_seed(b"mutations");
    for name in ["s4-rc4-128", "aes-256-mac", "several"] {
        let original = fixture(name);
        for _ in 0..40 {
            let mut bytes = original.clone();
            for _ in 0..4 {
                let at = u32::from_le_bytes(random.bytes()) as usize % bytes.len();
                bytes[at] = random.bytes::<1>()[0];
            }
            if let Ok(file) = open(&bytes, "rsa") {
                let _ = check_file(&file);
            }
        }
    }
}
