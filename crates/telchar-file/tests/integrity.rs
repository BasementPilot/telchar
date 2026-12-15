//! The MAC of ISO/TS 32004 and the space for signatures.

#![allow(clippy::unwrap_used, clippy::panic)]

use telchar_file::pki::cms::{self, KeySigner, SignedData};
use telchar_file::{
    Encryption, EncryptionAlgorithm, FileWriter, Hash, IncrementalUpdate, PdfFile, Random, TrailerInfo, Version,
    XrefMode, check_file,
};
use telchar_syntax::{Dictionary, ErrorKind, Object, ObjectId, PdfString};

fn file(mode: XrefMode, encryption: Option<Encryption>) -> Vec<u8> {
    let mut w = FileWriter::new(Version::PDF_2_0);
    w.set_xref_mode(mode).unwrap();
    if let Some(encryption) = encryption {
        w.set_encryption(encryption).unwrap();
    }
    let pages = w.reserve();
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages));
    let kids = Object::Array(vec![]);
    w.set(pages, Dictionary::new().with("Type", Object::name("Pages")).with("Kids", kids).with("Count", 0)).unwrap();
    w.add(Object::from(PdfString::literal("a secret")));
    w.write(&TrailerInfo { root, info: None }).unwrap()
}

fn encryption(algorithm: EncryptionAlgorithm) -> Encryption {
    Encryption::new("user", "owner").with_algorithm(algorithm).with_mac().with_random(Random::from_seed(b"integrity"))
}

const MODES: [XrefMode; 3] = [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams];

fn open(bytes: &[u8]) -> PdfFile<'_> {
    PdfFile::parse_with_password(bytes, "user").unwrap()
}

#[test]
fn new_and_updated_files_have_a_mac() {
    for mode in MODES {
        for algorithm in [EncryptionAlgorithm::Aes256Cbc, EncryptionAlgorithm::Aes256Gcm] {
            let first = file(mode, Some(encryption(algorithm)));
            let parsed = open(&first);
            let info = parsed.encryption().unwrap();
            assert!(info.requires_mac);
            assert_eq!(info.permissions, telchar_file::Permissions::ALL);
            assert_eq!(parsed.verify_mac(), Some(Ok(())), "{mode:?} {algorithm:?}");
            assert_eq!(check_file(&parsed), []);

            let mut update = IncrementalUpdate::new(&parsed);
            update.add(Object::from(PdfString::literal("more")));
            let second = update.write().unwrap();
            let parsed = open(&second);
            assert_eq!(parsed.verify_mac(), Some(Ok(())));
            assert_eq!(check_file(&parsed), []);
            let earlier = parsed.revision(first.len()).unwrap();
            assert_eq!(earlier.verify_mac(), Some(Ok(())));
            assert_eq!(earlier.sections().len(), 1);
            assert!(parsed.revision(second.len() + 1).is_err());
        }
    }
}

#[test]
fn changes_are_detected() {
    let bytes = file(XrefMode::Table, Some(encryption(EncryptionAlgorithm::Aes256Cbc)));
    let mut found = 0;
    for i in (0..bytes.len()).step_by(2) {
        let mut bad = bytes.clone();
        bad[i] ^= 0x11;
        let Ok(parsed) = PdfFile::parse_with_password(&bad, "user") else { continue };
        assert!(!matches!(parsed.verify_mac(), Some(Ok(()))), "byte {i}");
        assert!(!check_file(&parsed).is_empty());
        found += 1;
    }
    assert!(found > 50, "{found}");
    // An update by software that does not know the extension.
    let mut appended = bytes.clone();
    let end = bytes.windows(9).rposition(|w| w == b"startxref").unwrap();
    appended.extend_from_slice(&bytes[end..]);
    let error = open(&appended).verify_mac().unwrap().unwrap_err();
    assert!(error.message.contains("whole file"), "{error}");
    // Removing the MAC.
    let text = String::from_utf8_lossy(&bytes);
    let at = text.find("/AuthCode").map(|_| bytes.windows(9).position(|w| w == b"/AuthCode").unwrap()).unwrap();
    let mut removed = bytes;
    removed[at + 1] = b'X';
    let error = open(&removed).verify_mac().unwrap().unwrap_err();
    assert!(error.message.contains("missing"), "{error}");
}

#[test]
fn files_without_mac() {
    assert_eq!(PdfFile::parse(&file(XrefMode::Table, None)).unwrap().verify_mac(), None);
    let plain = Encryption::new("user", "owner").with_random(Random::from_seed(b"x"));
    let bytes = file(XrefMode::Table, Some(plain));
    assert_eq!(open(&bytes).verify_mac(), None);
    assert!(!open(&bytes).encryption().unwrap().requires_mac);
}

fn signer() -> KeySigner {
    let key = include_str!("../../../tests/fixtures/pki/p256.key");
    let certificate = include_str!("../../../tests/fixtures/pki/p256.pem");
    KeySigner::from_pem(key, certificate, Random::from_seed(b"signer")).unwrap()
}

fn signature_update(update: &mut IncrementalUpdate<'_, '_>) -> ObjectId {
    update.add(
        Dictionary::new()
            .with("Type", Object::name("Sig"))
            .with("Filter", Object::name("Adobe.PPKLite"))
            .with("Reason", PdfString::literal(b"/Contents <0000000000000000>/ByteRange [0 ".to_vec())),
    )
}

#[test]
fn signatures_fill_their_gap() {
    for mode in MODES {
        for encryption in [None, Some(encryption(EncryptionAlgorithm::Aes256Cbc))] {
            let protected = encryption.is_some();
            let bytes = file(mode, encryption);
            let parsed = open(&bytes);
            let mut update = IncrementalUpdate::new(&parsed);
            update.set_random(Random::from_seed(b"update"));
            let id = signature_update(&mut update);
            let mut unsigned = update.write_for_signature(id, 3000).unwrap();
            let range = unsigned.byte_range();
            let mut signature = cms::Signature::detached(&mut signer(), &unsigned.digest(Hash::Sha256)).unwrap();
            let mac = unsigned.mac_token(signature.value()).unwrap();
            assert_eq!(mac.is_some(), protected);
            if let Some(token) = mac {
                signature.add_mac(&token);
            }
            let signed = unsigned.finish(&signature.encode()).unwrap();
            assert_eq!(range.end, signed.len());
            assert_eq!(signed[..bytes.len()], bytes);

            let parsed = open(&signed);
            assert_eq!(check_file(&parsed), [], "{mode:?}");
            assert_eq!(parsed.verify_mac(), protected.then_some(Ok(())));
            let dict = parsed.get_dictionary(id).unwrap();
            let Some(Object::String(contents)) = dict.get("Contents") else { panic!() };
            assert_eq!(contents.as_bytes().len(), 3000);
            let read = telchar_file::ByteRange::parse(dict.get("ByteRange").unwrap(), &signed, contents.as_bytes());
            assert_eq!(read.unwrap(), range);
            let data = SignedData::from_der(contents.as_bytes()).unwrap();
            let info = &data.signers()[0];
            let digest = range.digest(&signed, Hash::Sha256);
            assert_eq!(info.verify(&data.certificates()[0], cms::DATA, &digest), Ok(()));
        }
    }
}

#[test]
fn refused_signatures() {
    let bytes = file(XrefMode::Table, Some(encryption(EncryptionAlgorithm::Aes256Cbc)));
    let parsed = open(&bytes);
    let mut update = IncrementalUpdate::new(&parsed);
    let id = signature_update(&mut update);
    let kind = |r: Result<Vec<u8>, telchar_syntax::Error>| r.unwrap_err().kind;
    let small = update.write_for_signature(id, 10).unwrap();
    let signature = cms::Signature::detached(&mut signer(), &small.digest(Hash::Sha256)).unwrap().encode();
    assert_eq!(kind(small.finish(&signature)), ErrorKind::InvalidEncryption, "no MAC");
    assert!(update.write_for_signature(ObjectId { number: 1, generation: 0 }, 10).is_err());

    let bytes = file(XrefMode::Table, None);
    let parsed = PdfFile::parse(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(&parsed);
    let id = signature_update(&mut update);
    assert_eq!(kind(update.write_for_signature(id, 10).unwrap().finish(&signature)), ErrorKind::LimitExceeded);
    let shifted = [b"junk\n", &bytes[..]].concat();
    if let Ok(parsed) = PdfFile::parse(&shifted) {
        let mut update = IncrementalUpdate::new(&parsed);
        let id = signature_update(&mut update);
        assert_eq!(update.write_for_signature(id, 10).unwrap_err().kind, ErrorKind::InvalidSignature);
    }
}

#[test]
fn byte_ranges() {
    let parse = |numbers: [i64; 4], input: &[u8], value: &[u8]| {
        let array = Object::Array(numbers.map(Object::from).to_vec());
        telchar_file::ByteRange::parse(&array, input, value)
    };
    let input = b"0123<aBcD>4567";
    let range = parse([0, 4, 10, 4], input, &[0xab, 0xcd]).unwrap();
    assert_eq!(range.parts(input), [&b"0123"[..], b"4567"]);
    assert_eq!(parse([0, 4, 10, 2], input, &[0xab, 0xcd]).unwrap().end, 12);
    for bad in
        [[1, 3, 10, 4], [0, 4, 10, 5], [0, 5, 10, 4], [0, 4, 11, 3], [0, 3, 10, 4], [0, 10, 4, 4], [0, -4, 10, 4]]
    {
        assert!(parse(bad, input, &[0xab, 0xcd]).is_err(), "{bad:?}");
    }
    assert!(parse([0, 4, 10, i64::MAX], input, &[0xab, 0xcd]).is_err());
    assert!(parse([0, 4, 10, 4], input, &[0xab, 0xce]).is_err(), "another value");
}
