//! Public-key security handlers (ISO 32000-2 7.6.5): the file encryption key
//! is derived from random numbers that are encrypted for the holders of
//! certificates.

use crate::check::Diagnostic;
use crate::security::{CryptMethod, Permissions, invalid};
use telchar_crypto::{Hash, Random};
use telchar_pki::envelope::{self, EncryptionPadding, Recipient};
use telchar_pki::{Certificate, Error as PkiError};
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, PdfString, Result};

/// The length of the random seed in the enveloped data.
const SEED: usize = 20;
/// Bit 2 of the permissions: changing the encryption, and everything else.
const OWNER: u32 = 1 << 1;
/// Bits 1, 10 and 13 to 32, which writers set (Table 24 with the erratum of
/// issue 475). Bit 1 has no meaning.
const RESERVED: u32 = 0xffff_f201;

/// What the holders of certificates may do with a file (Table 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipientRights {
    /// Everything, also changing the encryption.
    Owner,
    /// What is listed.
    User(Permissions),
}

/// Certificates with the same rights.
pub(crate) type Group = (Vec<Certificate>, RecipientRights);

/// Turns an error of the PKI crate into one about encryption.
pub(crate) fn encryption_error(error: PkiError) -> Error {
    match error {
        PkiError::Unsupported(message) => Error::unsupported("7.6.5", message),
        PkiError::Key(message) | PkiError::External(message) => Error::new(ErrorKind::InvalidPassword, message),
        other => invalid(other.to_string()),
    }
}

/// The error for a file that nobody present can open.
pub(crate) fn no_recipient(given: bool) -> Error {
    let message = if given {
        "the file is not encrypted for this certificate"
    } else {
        "the file is encrypted for the holders of certificates; a private key is needed, not a password (7.6.5)"
    };
    Error::new(ErrorKind::InvalidPassword, message)
}

/// Derives the file encryption key (7.6.5.3). `plain_metadata` says that the
/// key belongs to the default filters and the metadata is not encrypted.
fn derive(method: CryptMethod, length: usize, seed: &[u8], recipients: &[&[u8]], plain_metadata: bool) -> Vec<u8> {
    let hash = match method {
        CryptMethod::AesV3 | CryptMethod::AesV4 => Hash::Sha256,
        _ => Hash::Sha1,
    };
    let mark: &[u8] = if plain_metadata { &[0xff; 4] } else { &[] };
    let mut key = hash.digest_parts(&[&[seed][..], recipients, &[mark]].concat());
    key.truncate(length);
    key
}

/// A seed encrypted for groups of recipients: the file encryption key for
/// AES-256, and the value of `Recipients`.
pub(crate) fn seal(
    groups: &[Group],
    padding: EncryptionPadding,
    (with_permissions, plain_metadata, mac): (bool, bool, bool),
    random: &mut Random,
) -> Result<(Vec<u8>, Object)> {
    let seed = random.bytes::<SEED>();
    let mut seen = Vec::new();
    let mut out: Vec<Vec<u8>> = Vec::new();
    for (certificates, rights) in groups {
        let bits = match rights {
            RecipientRights::Owner => RESERVED | OWNER | Permissions::ALL.to_bits(),
            RecipientRights::User(permissions) => RESERVED | permissions.to_bits() & !OWNER,
        };
        let bits = if mac { bits & !Permissions::NO_MAC } else { bits };
        // "There shall be only one object per unique set of access
        // permissions" (Table 27).
        if seen.contains(&bits) {
            return Err(invalid("recipients with the same rights shall be in one group (Table 27)"));
        }
        seen.push(bits);
        let mut content = seed.to_vec();
        if with_permissions {
            content.extend_from_slice(&bits.to_be_bytes());
        } else if *rights != RecipientRights::Owner {
            return Err(invalid("permissions cannot be limited if only the embedded files are encrypted (7.6.5.3)"));
        }
        out.push(envelope::encrypt(&content, certificates, padding, random).map_err(|e| match e {
            PkiError::Key(message) => invalid(message),
            other => encryption_error(other),
        })?);
    }
    if out.is_empty() {
        return Err(invalid("encryption needs at least one recipient"));
    }
    let items: Vec<&[u8]> = out.iter().map(Vec::as_slice).collect();
    let key = derive(CryptMethod::AesV3, 32, &seed, &items, plain_metadata && with_permissions);
    let items = out.into_iter().map(|item| Object::from(PdfString::hex(item))).collect();
    Ok((key, Object::Array(items)))
}

/// A key that was obtained from a `Recipients` entry.
pub(crate) struct Opened {
    pub(crate) key: Vec<u8>,
    /// The permissions, if the enveloped data contains them.
    pub(crate) permissions: Option<u32>,
}

/// How data is encrypted with the key of a `Recipients` entry.
#[derive(Clone, Copy)]
pub(crate) struct Purpose {
    pub(crate) method: CryptMethod,
    /// Length of the key in bytes.
    pub(crate) length: usize,
    /// The document's metadata is not encrypted.
    pub(crate) plain_metadata: bool,
}

/// Reads the entry `Recipients` of `dict` (Tables 23 and 27). `None` if
/// nobody present is a recipient.
pub(crate) fn open(
    dict: &Dictionary,
    purpose: Purpose,
    recipient: Option<&mut dyn Recipient>,
    problems: &mut Vec<Diagnostic>,
) -> Result<Option<Opened>> {
    let strings: Vec<&[u8]> = match dict.get("Recipients") {
        Some(Object::String(s)) => vec![s.as_bytes()],
        Some(Object::Array(items)) => {
            let strings = items.iter().map(|o| match o {
                Object::String(s) => Some(s.as_bytes()),
                _ => None,
            });
            strings.collect::<Option<_>>().ok_or_else(|| invalid("Recipients shall contain strings (Table 23)"))?
        }
        _ => return Err(invalid("Recipients shall be an array of strings (Tables 23 and 27)")),
    };
    let Some(recipient) = recipient else { return Ok(None) };
    for item in &strings {
        let Some(content) = envelope::decrypt(item, recipient).map_err(encryption_error)? else { continue };
        let (seed, permissions) = match content.split_at_checked(SEED) {
            Some((seed, [])) => (seed, None),
            Some((seed, &[a, b, c, d])) => (seed, Some(u32::from_be_bytes([a, b, c, d]))),
            _ => return Err(invalid("the data for a recipient shall have 20 or 24 bytes (7.6.5.3)")),
        };
        if let Some(bits) = permissions
            && bits & 0xffff_e000 != 0xffff_e000
        {
            let message = format!("reserved bits of the permissions ({bits:08X}) are not set");
            problems.push(Diagnostic { clause: "7.6.5.2", message });
        }
        let key = derive(purpose.method, purpose.length, seed, &strings, purpose.plain_metadata);
        return Ok(Some(Opened { key, permissions }));
    }
    Ok(None)
}

/// Whether the permissions include changing the encryption.
pub(crate) fn is_owner(bits: u32) -> bool {
    bits & OWNER != 0
}
