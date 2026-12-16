#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Integration tests for encryption (ISO 32000-2 7.6, ISO/TS 32003).

use telchar_file::{
    Access, CryptMethod, Encryption, EncryptionAlgorithm, FileWriter, IncrementalUpdate, PdfFile, Permissions, Random,
    TrailerInfo, Version, XrefMode, check_file,
};
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId, PdfString, Stream};

const SECRET: &[u8] = b"a secret that shall not be readable";
const ALGORITHMS: [EncryptionAlgorithm; 2] = [EncryptionAlgorithm::Aes256Cbc, EncryptionAlgorithm::Aes256Gcm];
const MODES: [XrefMode; 3] = [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams];

struct Ids {
    info: ObjectId,
    stream: ObjectId,
    metadata: ObjectId,
    signature: ObjectId,
}

fn writer(mode: XrefMode) -> (FileWriter, TrailerInfo, Ids) {
    let mut w = FileWriter::new(Version::PDF_2_0);
    w.set_xref_mode(mode).unwrap();
    let pages = w.add(Dictionary::new().with("Type", Object::name("Pages")).with("Kids", vec![]).with("Count", 0));
    let nested = Dictionary::new().with("Deep", Object::Array(vec![PdfString::hex(SECRET).into(), 1.into()]));
    let info = w.add(Dictionary::new().with("Title", PdfString::literal(SECRET)).with("Nested", nested));
    let stream = w.add(Stream::new(Dictionary::new().with("Note", PdfString::literal(SECRET)), SECRET.to_vec()));
    let metadata = w.add(Stream::new(Dictionary::new().with("Type", Object::name("Metadata")), b"<xmp/>".to_vec()));
    let signature = w.add(
        Dictionary::new()
            .with("Type", Object::name("Sig"))
            .with("Contents", PdfString::hex(b"signature".to_vec()))
            .with("Reason", PdfString::literal(SECRET)),
    );
    w.add(Stream::new(Dictionary::new(), Vec::new()));
    w.add(Object::from(PdfString::literal(Vec::new())));
    let root =
        w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages).with("Metadata", metadata));
    (w, TrailerInfo { root, info: Some(info) }, Ids { info, stream, metadata, signature })
}

fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|w| w == part)
}

fn all(file: &PdfFile<'_>) -> Vec<(ObjectId, IndirectBody)> {
    file.object_ids().map(|id| (id, file.get(id).unwrap().unwrap())).collect()
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/../../tests/fixtures/encryption/{name}.pdf", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).unwrap()
}

#[test]
fn round_trip() {
    for mode in MODES {
        let (plain, trailer, ids) = writer(mode);
        let plain_bytes = plain.write(&trailer).unwrap();
        let plain_file = PdfFile::parse(&plain_bytes).unwrap();
        assert!(plain_file.encryption().is_none());
        for algorithm in ALGORITHMS {
            let mut w = plain.clone();
            let printing = Permissions { print: true, ..Permissions::NONE };
            w.set_encryption(Encryption::new("user", "owner").with_algorithm(algorithm).with_permissions(printing))
                .unwrap();
            let bytes = w.write(&trailer).unwrap();
            assert!(!contains(&bytes, SECRET), "{mode:?} {algorithm:?}");
            for password in ["", "wrong", "USER"] {
                let error = PdfFile::parse_with_password(&bytes, password).unwrap_err();
                assert_eq!(error.kind, ErrorKind::InvalidPassword);
            }
            assert_eq!(PdfFile::parse(&bytes).unwrap_err().kind, ErrorKind::InvalidPassword);
            for (password, access) in [("user", Access::User), ("owner", Access::Owner)] {
                let file = PdfFile::parse_with_password(&bytes, password).unwrap();
                assert_eq!(check_file(&file), vec![]);
                let info = file.encryption().unwrap();
                let method =
                    if algorithm == EncryptionAlgorithm::Aes256Cbc { CryptMethod::AesV3 } else { CryptMethod::AesV4 };
                assert_eq!((info.streams, info.strings, info.embedded_files), (method, method, method));
                assert_eq!((info.access, info.permissions, info.key_bits), (access, printing, 256));
                assert_eq!(info.allowed(), if access == Access::Owner { Permissions::ALL } else { printing });
                for id in [ids.info, ids.stream, ids.metadata, ids.signature] {
                    assert_eq!(file.get(id).unwrap(), plain_file.get(id).unwrap(), "{id}");
                }
                // ISO/TS 32003 requires an entry in the catalog.
                let catalog = file.get_dictionary(trailer.root).unwrap();
                assert_eq!(catalog.contains_key("Extensions"), algorithm == EncryptionAlgorithm::Aes256Gcm);
            }
        }
    }
}

/// 7.6.2: Contents of signatures, the encryption dictionary and the file
/// identifiers are not encrypted; strings in object streams only once.
#[test]
fn exceptions() {
    let (mut w, trailer, ids) = writer(XrefMode::Table);
    w.set_encryption(Encryption::new("", "owner")).unwrap();
    let bytes = w.write(&trailer).unwrap();
    let hex: String = b"signature".iter().map(|b| format!("{b:02X}")).collect();
    assert!(contains(&bytes.to_ascii_uppercase(), hex.as_bytes()));
    let file = PdfFile::parse(&bytes).unwrap();
    let id = file.trailer().get_reference("Encrypt").unwrap();
    let dict = file.get_dictionary(id).unwrap();
    assert_eq!(dict.get_integer("V"), Some(5));
    assert_eq!(dict.get_integer("P"), Some(-4));
    assert_eq!(dict.get_integer("Length"), Some(256), "Acrobat needs it");
    for (key, length) in [("O", 48), ("U", 48), ("OE", 32), ("UE", 32), ("Perms", 16)] {
        assert!(matches!(dict.get(key), Some(Object::String(s)) if s.as_bytes().len() == length), "{key}");
    }
    assert_eq!(file.get_dictionary(ids.signature).unwrap().get("Reason"), Some(&PdfString::literal(SECRET).into()));

    // In object streams the dictionary stays outside.
    let (mut w, trailer, _) = writer(XrefMode::ObjectStreams);
    w.set_encryption(Encryption::new("", "owner")).unwrap();
    let bytes = w.write(&trailer).unwrap();
    assert!(contains(&bytes, b"/CFM /AESV3") || contains(&bytes, b"/CFM/AESV3"));
}

#[test]
fn plain_metadata() {
    for algorithm in ALGORITHMS {
        for mode in MODES {
            let (mut w, trailer, ids) = writer(mode);
            let encryption = Encryption::new("user", "owner").with_plain_metadata().with_algorithm(algorithm);
            w.set_encryption(encryption).unwrap();
            let bytes = w.write(&trailer).unwrap();
            assert!(contains(&bytes, b"<xmp/>") && !contains(&bytes, SECRET));
            let file = PdfFile::parse_with_password(&bytes, "user").unwrap();
            assert!(!file.encryption().unwrap().encrypt_metadata);
            assert_eq!(check_file(&file), vec![]);
            let body = file.get(ids.metadata).unwrap().unwrap();
            let stream = body.as_stream().unwrap();
            // 7.6.6 EXAMPLE: the stream names the Identity crypt filter.
            assert_eq!(stream.dict.get_array("Filter").unwrap(), [Object::name("Crypt")]);
            assert_eq!(stream.dict.get_dictionary("DecodeParms").unwrap().get_name("Name").unwrap(), "Identity");
            assert_eq!(decode_stream(stream, &DecodeLimits::default()).unwrap(), b"<xmp/>");

            // An update keeps it readable, even with a new catalog.
            let mut update = IncrementalUpdate::new(&file);
            let metadata = update.add(Stream::new(Dictionary::new(), b"<new/>".to_vec()));
            let catalog = file.get_dictionary(trailer.root).unwrap().with("Metadata", metadata);
            update.set(trailer.root, catalog).unwrap();
            let bytes = update.write().unwrap();
            assert!(contains(&bytes, b"<new/>"));
            let file = PdfFile::parse_with_password(&bytes, "user").unwrap();
            let body = file.get(metadata).unwrap().unwrap();
            assert_eq!(decode_stream(body.as_stream().unwrap(), &DecodeLimits::default()).unwrap(), b"<new/>");
        }
    }
}

#[test]
fn files_of_other_writers() {
    for (name, revision, bits, method) in [
        ("rc4-40", 2, 40, CryptMethod::Rc4),
        ("rc4-128", 3, 128, CryptMethod::Rc4),
        ("aes-128", 4, 128, CryptMethod::AesV2),
        ("aes-256", 6, 256, CryptMethod::AesV3),
    ] {
        for writer in ["pypdf", "mupdf"] {
            let bytes = fixture(&format!("{writer}-{name}"));
            assert_eq!(PdfFile::parse(&bytes).unwrap_err().kind, ErrorKind::InvalidPassword);
            for (password, access) in [("user", Access::User), ("owner", Access::Owner)] {
                let file = PdfFile::parse_with_password(&bytes, password).unwrap();
                let info = file.encryption().unwrap();
                assert_eq!((info.revision, info.key_bits), (revision, bits), "{writer} {name}");
                assert_eq!((info.streams, info.strings, info.access), (method, method, access), "{writer} {name}");
                assert!(info.permissions.print && info.permissions.copy && !info.permissions.modify);
                check_contents(&file, &format!("{writer} {name}"));
            }
        }
    }
    let bytes = fixture("pypdf-no-user-password");
    check_contents(&PdfFile::parse(&bytes).unwrap(), "no user password");
    // pypdf does not apply SASLprep.
    let bytes = fixture("pypdf-unprepared-password");
    check_contents(&PdfFile::parse_with_password(&bytes, "\u{2168} pa\u{308}sse").unwrap(), "unprepared");
}

fn check_contents(file: &PdfFile<'_>, name: &str) {
    let title = file.trailer().get("Info").map(|i| file.resolve(i).unwrap()).unwrap();
    let Some(Object::String(title)) = title.as_dictionary().unwrap().get("Title") else { panic!("{name}") };
    let title = telchar_syntax::text::decode_text_string(title.as_bytes()).unwrap();
    assert_eq!(title.text, "Geheime Übersicht", "{name}");
    let found = all(file).iter().any(|(_, body)| {
        body.as_stream().is_some_and(|s| {
            decode_stream(s, &DecodeLimits::default()).is_ok_and(|data| contains(&data, b"% secret content"))
        })
    });
    assert!(found, "{name}");
}

/// Updates keep the algorithm of the file, including the deprecated ones.
#[test]
fn updates_of_encrypted_files() {
    let mut files: Vec<(String, Vec<u8>)> = ["rc4-40", "rc4-128", "aes-128", "aes-256"]
        .iter()
        .flat_map(|n| [format!("pypdf-{n}"), format!("mupdf-{n}")])
        // The key depends on the file identifier, which must stay missing.
        .chain(["pypdf-no-id".to_string()])
        .map(|n| (n.clone(), fixture(&n)))
        .collect();
    for algorithm in ALGORITHMS {
        for mode in MODES {
            let (mut w, trailer, _) = writer(mode);
            w.set_encryption(Encryption::new("user", "owner").with_algorithm(algorithm)).unwrap();
            files.push((format!("{algorithm:?} {mode:?}"), w.write(&trailer).unwrap()));
        }
    }
    for (name, bytes) in files {
        let file = PdfFile::parse_with_password(&bytes, "owner").unwrap();
        let before = all(&file);
        let mut update = IncrementalUpdate::new(&file);
        let string = update.add(Object::from(PdfString::literal(SECRET)));
        let stream = update.add(Stream::new(Dictionary::new(), SECRET.to_vec()));
        let out = update.write().unwrap();
        assert!(out.starts_with(&bytes) && !contains(&out, SECRET), "{name}");
        let updated = PdfFile::parse_with_password(&out, "user").unwrap();
        assert_eq!(updated.get(string).unwrap().unwrap(), Object::from(PdfString::literal(SECRET)).into(), "{name}");
        assert_eq!(updated.get(stream).unwrap().unwrap().as_stream().unwrap().data, SECRET, "{name}");
        for (id, body) in before {
            assert_eq!(updated.get(id).unwrap().unwrap(), body, "{name} {id}");
        }
        // The encryption itself cannot be changed.
        let mut update = IncrementalUpdate::new(&file);
        // MuPDF writes a direct dictionary.
        if let Some(dictionary) = file.trailer().get_reference("Encrypt") {
            assert!(update.set(dictionary, Dictionary::new()).is_err());
            assert!(update.delete(dictionary).is_err());
        }
        assert!(update.set_trailer_entry("Encrypt", Dictionary::new()).is_err());
    }
}

#[test]
fn updates_respect_permissions() {
    let write = |permissions| {
        let (mut w, trailer, _) = writer(XrefMode::Table);
        w.set_encryption(Encryption::new("user", "owner").with_permissions(permissions)).unwrap();
        w.write(&trailer).unwrap()
    };
    let update = |bytes: &[u8], password| {
        let file = PdfFile::parse_with_password(bytes, password).unwrap();
        let mut update = IncrementalUpdate::new(&file);
        update.add(Object::from(1));
        update.write().map(|_| ())
    };
    let locked = write(Permissions { print: true, copy: true, ..Permissions::NONE });
    assert_eq!(update(&locked, "user").unwrap_err().kind, ErrorKind::InvalidPassword);
    update(&locked, "owner").unwrap();
    update(&write(Permissions { fill_forms: true, ..Permissions::NONE }), "user").unwrap();
}

#[test]
fn passwords() {
    let open = |user: &str, owner: &str, password: &str| {
        let (mut w, trailer, _) = writer(XrefMode::Table);
        w.set_encryption(Encryption::new(user, owner)).unwrap();
        let bytes = w.write(&trailer)?;
        PdfFile::parse_with_password(&bytes, password).map(|f| f.encryption().unwrap().access)
    };
    // SASLprep makes equivalent spellings equal.
    assert_eq!(open("\u{2168} pa\u{308}sse", "o", "IX p\u{e4}sse").unwrap(), Access::User);
    assert_eq!(open("IX p\u{e4}sse", "o", "\u{2168}\u{a0}pa\u{308}s\u{ad}se").unwrap(), Access::User);
    // Only the first 127 bytes count.
    let long = "x".repeat(200);
    assert_eq!(open(&long, "o", &long[..127]).unwrap(), Access::User);
    assert_eq!(open(&long, "o", &long[..126]).unwrap_err().kind, ErrorKind::InvalidPassword);
    // The owner password is tried first.
    assert_eq!(open("same", "same", "same").unwrap(), Access::Owner);
    for (user, owner) in [("user", ""), ("", ""), ("user", "\u{ad}"), ("bell\u{7}", "o"), ("\u{1f600}", "o")] {
        assert_eq!(open(user, owner, "x").unwrap_err().kind, ErrorKind::InvalidPassword, "{user:?} {owner:?}");
    }
}

#[test]
fn encryption_requires_pdf_2() {
    let mut w = FileWriter::new(Version::PDF_1_7);
    assert_eq!(w.set_encryption(Encryption::new("a", "b")).unwrap_err().kind, ErrorKind::InvalidEncryption);
    // The programs that hybrid-reference files are for cannot decrypt them.
    let (mut w, trailer, _) = writer(XrefMode::Hybrid);
    w.set_encryption(Encryption::new("a", "b")).unwrap();
    assert_eq!(w.write(&trailer).unwrap_err().kind, ErrorKind::InvalidEncryption);
}

#[test]
fn keys_and_vectors_are_fresh() {
    let (mut w, trailer, _) = writer(XrefMode::Table);
    w.set_encryption(Encryption::new("a", "b")).unwrap();
    assert_ne!(w.write(&trailer).unwrap(), w.write(&trailer).unwrap());
    // Equal strings encrypt differently.
    let (mut w, trailer, _) = writer(XrefMode::Table);
    let ids = [w.add(Object::from(PdfString::hex(SECRET))), w.add(Object::from(PdfString::hex(SECRET)))];
    for algorithm in ALGORITHMS {
        w.set_encryption(Encryption::new("", "b").with_algorithm(algorithm)).unwrap();
        let bytes = w.write(&trailer).unwrap();
        let stored: Vec<Vec<u8>> = ids
            .iter()
            .map(|id| {
                let start = format!("\n{} 0 obj", id.number);
                let at = bytes.windows(start.len()).position(|w| w == start.as_bytes()).unwrap() + start.len();
                bytes[at..at + 60].to_vec()
            })
            .collect();
        assert_ne!(stored[0], stored[1]);
    }
    // Except with a given generator.
    w.set_encryption(Encryption::new("a", "b").with_random(Random::from_seed(b"test"))).unwrap();
    assert_eq!(w.write(&trailer).unwrap(), w.write(&trailer).unwrap());
}

/// AES-GCM detects every change; CBC only damaged padding.
#[test]
fn damaged_data() {
    let (mut w, trailer, ids) = writer(XrefMode::Table);
    w.set_encryption(Encryption::new("", "owner").with_algorithm(EncryptionAlgorithm::Aes256Gcm)).unwrap();
    let mut bytes = w.write(&trailer).unwrap();
    let start = format!("\n{} 0 obj", ids.stream.number);
    let object = bytes.windows(start.len()).position(|w| w == start.as_bytes()).unwrap();
    let data = object + bytes[object..].windows(7).position(|w| w == b"stream\n").unwrap() + 7;
    bytes[data + 20] ^= 1;
    let file = PdfFile::parse(&bytes).unwrap();
    assert_eq!(file.get(ids.stream).unwrap_err().kind, ErrorKind::InvalidEncryption);
    let found = check_file(&file);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].clause, "7.6");
}

/// Changes the encryption dictionary of a file and opens it.
fn with_dictionary(change: impl Fn(&mut Dictionary)) -> telchar_syntax::Result<Vec<String>> {
    // Written without encryption, but with the dictionary of an encrypted file.
    let (mut w, trailer, _) = writer(XrefMode::Table);
    w.set_encryption(Encryption::new("", "owner")).unwrap();
    let bytes = w.write(&trailer).unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    let id = file.trailer().get_reference("Encrypt").unwrap();
    let mut dict = file.get_dictionary(id).unwrap();
    change(&mut dict);
    let mut body = Vec::new();
    telchar_syntax::write_object(&mut body, &Object::Dictionary(dict)).unwrap();
    // The trailer takes a direct dictionary as well.
    let at = bytes.windows(8).rposition(|w| w == b"/Encrypt").unwrap() + 8;
    let end = at + bytes[at..].iter().position(|&b| b == b'R').unwrap() + 1;
    let changed = [&bytes[..at], &body, &bytes[end..]].concat();
    let file = PdfFile::parse(&changed)?;
    // The original dictionary is now an ordinary object with strings that
    // are not encrypted, which is reported for 7.6.
    Ok(check_file(&file).into_iter().map(|d| d.clause.to_string()).filter(|c| c != "7.6").collect())
}

#[test]
fn malformed_encryption_dictionaries() {
    assert_eq!(with_dictionary(|_| {}).unwrap(), Vec::<String>::new());
    let kind = |change: fn(&mut Dictionary)| with_dictionary(change).unwrap_err().kind;
    assert_eq!(kind(|d| d.set("Filter", Object::name("Adobe.PubSec"))), ErrorKind::Unsupported("7.6.2"));
    assert_eq!(kind(|d| d.set("R", 5)), ErrorKind::Unsupported("7.6.2"));
    assert_eq!(kind(|d| d.set("V", 3)), ErrorKind::Unsupported("7.6.2"));
    assert_eq!(kind(|d| d.set("V", 4)), ErrorKind::InvalidEncryption);
    assert_eq!(kind(|d| d.set("U", PdfString::hex(vec![0; 47]))), ErrorKind::InvalidEncryption);
    assert_eq!(kind(|d| d.set("U", PdfString::hex(vec![0; 48]))), ErrorKind::InvalidPassword);
    assert_eq!(kind(|d| d.set("P", 1i64 << 40)), ErrorKind::InvalidEncryption);
    assert_eq!(kind(|d| d.set("StmF", Object::name("Other"))), ErrorKind::InvalidEncryption);
    assert_eq!(kind(|d| d.set("EncryptMetadata", 1)), ErrorKind::InvalidEncryption);
    for key in ["Filter", "V", "R", "O", "U", "UE", "P", "Perms"] {
        let error = with_dictionary(|d| drop(d.remove(key.as_bytes()))).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidEncryption, "{key}");
    }
    let unknown = |d: &mut Dictionary| {
        let filter = Dictionary::new().with("CFM", Object::name("Future"));
        d.set("CF", Dictionary::new().with("StdCF", filter));
    };
    assert_eq!(with_dictionary(unknown).unwrap_err().kind, ErrorKind::Unsupported("7.6.6"));
    // Differences that do not prevent reading (Algorithm 13).
    assert_eq!(with_dictionary(|d| d.set("P", -8)).unwrap(), ["7.6.4.4.12"]);
    assert_eq!(with_dictionary(|d| d.set("P", 0xffff_fffci64)).unwrap(), Vec::<String>::new(), "unsigned");
    assert_eq!(with_dictionary(|d| d.set("Perms", PdfString::hex(vec![1; 16]))).unwrap(), ["7.6.4.4.12"]);
}

/// Streams may select another crypt filter, and the defaults may be
/// Identity (7.6.6).
#[test]
fn crypt_filters() {
    let (mut w, trailer, _) = writer(XrefMode::Table);
    let crypt = |name: &'static str| {
        Dictionary::new()
            .with("Filter", Object::Array(vec![Object::name("Crypt"), Object::name("ASCIIHexDecode")]))
            .with(
                "DecodeParms",
                Object::Array(vec![Dictionary::new().with("Name", Object::name(name)).into(), Object::Null]),
            )
    };
    let named = w.add(Stream::new(crypt("StdCF"), b"4142>".to_vec()));
    let identity = w.add(Stream::new(crypt("Identity"), b"4344>".to_vec()));
    w.set_encryption(Encryption::new("", "owner")).unwrap();
    let bytes = w.write(&trailer).unwrap();
    assert!(!contains(&bytes, b"4142>") && contains(&bytes, b"4344>"));
    let file = PdfFile::parse(&bytes).unwrap();
    let decode = |id| {
        let body = file.get(id).unwrap().unwrap();
        decode_stream(body.as_stream().unwrap(), &DecodeLimits::default()).unwrap()
    };
    assert_eq!((decode(named), decode(identity)), (b"AB".to_vec(), b"CD".to_vec()));
    let body = file.get(named).unwrap().unwrap();
    assert_eq!(body.dictionary().unwrap().get_array("Filter").unwrap(), [Object::name("ASCIIHexDecode")]);

    let mut w = FileWriter::new(Version::PDF_2_0);
    let root = w.add(Dictionary::new());
    w.add(Stream::new(crypt("Missing"), Vec::new()));
    w.set_encryption(Encryption::new("", "owner")).unwrap();
    assert!(w.write(&TrailerInfo { root, info: None }).is_err());
}

/// The Crypt filter goes before the filters that the metadata already has.
#[test]
fn filtered_plain_metadata() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let dict = Dictionary::new()
        .with("Type", Object::name("Metadata"))
        .with("Filter", Object::Array(vec![Object::name("ASCIIHexDecode"), Object::name("ASCIIHexDecode")]));
    let metadata = w.add(Stream::new(dict, b"34 31>".to_vec()));
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Metadata", metadata));
    w.set_encryption(Encryption::new("", "owner").with_plain_metadata()).unwrap();
    let bytes = w.write(&TrailerInfo { root, info: None }).unwrap();
    assert!(contains(&bytes, b"34 31>"));
    let file = PdfFile::parse(&bytes).unwrap();
    let body = file.get(metadata).unwrap().unwrap();
    let stream = body.as_stream().unwrap();
    assert_eq!(stream.dict.get_array("Filter").unwrap().len(), 3);
    assert_eq!(stream.dict.get_array("DecodeParms").unwrap().len(), 3);
    assert_eq!(decode_stream(stream, &DecodeLimits::default()).unwrap(), b"A");
}

/// Damaged input gives errors, never panics or endless loops.
#[test]
fn mutated_files() {
    let (mut w, trailer, _) = writer(XrefMode::Table);
    w.set_encryption(Encryption::new("", "owner").with_random(Random::from_seed(b"mutation"))).unwrap();
    let files = [w.write(&trailer).unwrap(), fixture("pypdf-aes-128"), fixture("mupdf-rc4-40")];
    let mut random = Random::from_seed(b"positions");
    for bytes in files {
        for _ in 0..400 {
            let [a, b, c, value] = random.bytes::<4>();
            let mut changed = bytes.clone();
            let at = u32::from_be_bytes([0, a, b, c]) as usize % changed.len();
            changed[at] = value;
            for password in ["user", "owner"] {
                if let Ok(file) = PdfFile::parse_with_password(&changed, password) {
                    let _ = check_file(&file);
                    for id in file.object_ids() {
                        let _ = file.get(id);
                    }
                }
            }
        }
    }
}
