//! Encryption (ISO 32000-2 7.6) with the standard security handler, with
//! public-key security handlers, and the AES-GCM extension of ISO/TS 32003.
//!
//! New files use AES-256 in CBC mode (revision 6) or GCM mode (revision 7).
//! The deprecated algorithms (RC4, AES-128; revisions 2 to 4) are supported
//! for reading and updating existing files only.

use crate::check::Diagnostic;
use crate::header::Version;
use crate::integrity::MacKeys;
use crate::public_key::{self, Purpose, RecipientRights};
use telchar_crypto::{Aes, Random, equal, gcm, md5::md5, rc4::rc4, saslprep, sha2};
use telchar_pki::Certificate;
use telchar_pki::envelope::{EncryptionPadding, Recipient};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream, StringFormat,
    text::char_to_pdfdoc,
};

/// Nesting limit for objects being encrypted or decrypted.
const MAX_DEPTH: usize = 512;

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidEncryption, message)
}

/// How a crypt filter encrypts data (Table 25 `CFM`, Table 26).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CryptMethod {
    /// Not encrypted.
    Identity,
    /// `V2`: RC4 (deprecated).
    Rc4,
    /// `AESV2`: AES-128 in CBC mode (deprecated).
    AesV2,
    /// `AESV3`: AES-256 in CBC mode.
    AesV3,
    /// `AESV4`: AES-256 in GCM mode (ISO/TS 32003).
    AesV4,
}

impl std::fmt::Display for CryptMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Identity => "none",
            Self::Rc4 => "RC4",
            Self::AesV2 => "AES-128-CBC",
            Self::AesV3 => "AES-256-CBC",
            Self::AesV4 => "AES-256-GCM",
        })
    }
}

/// What a reader allows somebody who opened the file with the user password
/// (Table 22). Nothing but the reader enforces these permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    /// Print, possibly at low quality only (bit 3).
    pub print: bool,
    /// Print at full quality, if `print` is set (bit 12).
    pub print_high_quality: bool,
    /// Change the contents in ways not covered by the other entries (bit 4).
    pub modify: bool,
    /// Copy or extract text and graphics (bit 5). Assistive technology is
    /// always allowed to.
    pub copy: bool,
    /// Add or change annotations and fill in form fields (bit 6).
    pub annotate: bool,
    /// Fill in existing form fields, including signature fields (bit 9).
    pub fill_forms: bool,
    /// Insert, rotate and delete pages, create outline items (bit 11).
    pub assemble: bool,
}

impl Permissions {
    /// Everything is allowed.
    pub const ALL: Self = Self {
        print: true,
        print_high_quality: true,
        modify: true,
        copy: true,
        annotate: true,
        fill_forms: true,
        assemble: true,
    };
    /// Only viewing is allowed.
    pub const NONE: Self = Self {
        print: false,
        print_high_quality: false,
        modify: false,
        copy: false,
        annotate: false,
        fill_forms: false,
        assemble: false,
    };
    /// Bits 7, 8, 10 and 13 to 32, which writers set, except that bit 13 is
    /// zero if the file has a MAC (ISO/TS 32004 Table 3).
    const RESERVED: u32 = 0xffff_f2c0;
    pub(crate) const NO_MAC: u32 = 1 << 12;

    /// The value of `P` as an unsigned number.
    #[must_use]
    pub fn to_bits(self) -> u32 {
        let bit = |set: bool, position: u32| u32::from(set) << (position - 1);
        Self::RESERVED
            | bit(self.print, 3)
            | bit(self.modify, 4)
            | bit(self.copy, 5)
            | bit(self.annotate, 6)
            | bit(self.fill_forms, 9)
            | bit(self.assemble, 11)
            | bit(self.print_high_quality, 12)
    }

    /// Interprets `P` for a security handler revision. Bits 9, 11 and 12
    /// have a meaning from revision 3 on; before, the more general bits
    /// include these operations.
    #[must_use]
    pub fn from_bits(bits: u32, revision: i64) -> Self {
        let bit = |position: u32| bits >> (position - 1) & 1 != 0;
        let selective = revision >= 3;
        let (print, modify, annotate) = (bit(3), bit(4), bit(6));
        Self {
            print,
            modify,
            annotate,
            copy: bit(5),
            print_high_quality: if selective { bit(12) } else { print },
            fill_forms: if selective { bit(9) || annotate } else { annotate },
            assemble: if selective { bit(11) || modify } else { modify },
        }
    }
}

/// What somebody needs to open a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SecurityHandler {
    /// A password (7.6.4).
    Standard,
    /// The private key of a certificate (7.6.5).
    PublicKey,
}

impl std::fmt::Display for SecurityHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Standard => "password",
            Self::PublicKey => "certificates",
        })
    }
}

/// What a file is opened with.
pub(crate) enum Credential<'k> {
    Password(&'k str),
    Recipient(&'k mut dyn Recipient),
}

/// With which rights the file was opened (7.6.4.1, Table 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Those of the user password or of a recipient; [`Permissions`] apply.
    User,
    /// Those of the owner password or of a recipient who may do everything.
    Owner,
    /// None. Only embedded files are encrypted, and they cannot be read
    /// (`AuthEvent` `EFOpen`, Table 25). [`Permissions`] apply.
    Locked,
}

/// How an existing file is encrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptionInfo {
    /// What somebody needs to open the file.
    pub handler: SecurityHandler,
    /// `V` (Table 20).
    pub version: i64,
    /// `R`, the revision of the standard security handler (Table 21); 0 for
    /// other handlers.
    pub revision: i64,
    /// Length of the file encryption key in bits.
    pub key_bits: usize,
    /// Method for streams without a crypt filter of their own.
    pub streams: CryptMethod,
    /// Method for strings.
    pub strings: CryptMethod,
    /// Method for embedded file streams.
    pub embedded_files: CryptMethod,
    /// Whether the document metadata is encrypted.
    pub encrypt_metadata: bool,
    /// What the user password permits, or the recipient may do.
    pub permissions: Permissions,
    /// The rights of the password or key that was used.
    pub access: Access,
    /// Whether every revision of the file needs a MAC (ISO/TS 32004). See
    /// [`PdfFile::verify_mac`](crate::PdfFile::verify_mac).
    pub requires_mac: bool,
}

impl EncryptionInfo {
    /// What is permitted with the password or key that was used.
    #[must_use]
    pub fn allowed(&self) -> Permissions {
        match self.access {
            Access::Owner => Permissions::ALL,
            Access::User | Access::Locked => self.permissions,
        }
    }
}

/// The encryption of new files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum EncryptionAlgorithm {
    /// AES-256 in CBC mode: `AESV3`, `V` 5, `R` 6 (PDF 2.0).
    #[default]
    Aes256Cbc,
    /// AES-256 in GCM mode, which also detects changes to each string and
    /// stream: `AESV4`, `V` 6, `R` 7 (ISO/TS 32003). Few readers support it.
    Aes256Gcm,
}

/// Encryption settings for a new file.
///
/// ```
/// use telchar_file::{Encryption, Permissions};
///
/// // Opens without a password, but allows printing only.
/// let encryption = Encryption::new("", "owner secret")
///     .with_permissions(Permissions { print: true, print_high_quality: true, ..Permissions::NONE });
/// ```
#[derive(Clone)]
pub struct Encryption {
    user_password: String,
    owner_password: String,
    permissions: Permissions,
    algorithm: EncryptionAlgorithm,
    encrypt_metadata: bool,
    only_files: bool,
    mac: bool,
    random: Option<Random>,
    recipients: Option<(Vec<public_key::Group>, EncryptionPadding)>,
}

impl std::fmt::Debug for Encryption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Encryption")
            .field("permissions", &self.permissions)
            .field("algorithm", &self.algorithm)
            .field("encrypt_metadata", &self.encrypt_metadata)
            .field("only_files", &self.only_files)
            .field("mac", &self.mac)
            .finish_non_exhaustive()
    }
}

impl Encryption {
    /// Encrypts with AES-256-CBC and full permissions.
    ///
    /// With an empty user password everybody can open the file, subject to
    /// the permissions. The owner password shall not be empty, as that would
    /// give everybody owner access; this is checked when the file is written.
    #[must_use]
    pub fn new(user_password: &str, owner_password: &str) -> Self {
        Self {
            user_password: user_password.into(),
            owner_password: owner_password.into(),
            permissions: Permissions::ALL,
            algorithm: EncryptionAlgorithm::default(),
            encrypt_metadata: true,
            only_files: false,
            mac: false,
            random: None,
            recipients: None,
        }
    }

    /// Encrypts with AES-256-CBC so that only the holders of `certificates`
    /// can open the file, with their private keys (7.6.5).
    ///
    /// The keys are RSA keys or on elliptic curves, and the key usage of the
    /// certificates shall permit encryption. Whether the certificates are
    /// trusted and valid is up to the application; see
    /// [`Store`](telchar_pki::chain::Store). Include a certificate of your
    /// own, or you cannot read the file yourself.
    #[must_use]
    pub fn for_recipients(certificates: &[Certificate], rights: RecipientRights) -> Self {
        let groups = vec![(certificates.to_vec(), rights)];
        Self { recipients: Some((groups, EncryptionPadding::Pkcs1)), ..Self::new("", "") }
    }

    /// Adds recipients with other rights. Somebody in several groups has the
    /// rights of the first one. Has no effect on encryption with passwords.
    #[must_use]
    pub fn and_recipients(mut self, certificates: &[Certificate], rights: RecipientRights) -> Self {
        if let Some((groups, _)) = &mut self.recipients {
            groups.push((certificates.to_vec(), rights));
        }
        self
    }

    /// Selects how the key is encrypted for RSA certificates. The default is
    /// PKCS #1 v1.5, which every reader supports.
    #[must_use]
    pub fn with_key_padding(mut self, padding: EncryptionPadding) -> Self {
        if let Some((_, own)) = &mut self.recipients {
            *own = padding;
        }
        self
    }

    /// Sets what the user password permits. Recipients have the permissions
    /// of their [`RecipientRights`] instead.
    #[must_use]
    pub fn with_permissions(mut self, permissions: Permissions) -> Self {
        self.permissions = permissions;
        self
    }

    /// Selects the algorithm.
    #[must_use]
    pub fn with_algorithm(mut self, algorithm: EncryptionAlgorithm) -> Self {
        self.algorithm = algorithm;
        self
    }

    /// Leaves the document's metadata stream readable for tools that do not
    /// have the password (`EncryptMetadata` false).
    #[must_use]
    pub fn with_plain_metadata(mut self) -> Self {
        self.encrypt_metadata = false;
        self
    }

    /// Encrypts only the embedded files (7.6.6). All other content can be
    /// read in the file without a password.
    ///
    /// Viewers may nevertheless ask for the password when the document is
    /// opened: the standard security handler supports no crypt filters that
    /// ask later (7.6.4.1).
    #[must_use]
    pub fn with_only_embedded_files(mut self) -> Self {
        self.only_files = true;
        self
    }

    /// Protects the integrity of the whole file with a MAC (ISO/TS 32004), so
    /// that readers can detect changes by anybody who does not know one of the
    /// passwords. With an empty user password it protects against nobody.
    ///
    /// [`IncrementalUpdate`](crate::IncrementalUpdate) renews the MAC; other
    /// software that changes the file without support for this extension
    /// makes it invalid.
    #[must_use]
    pub fn with_mac(mut self) -> Self {
        self.mac = true;
        self
    }

    /// Takes keys, salts and initialization vectors from `random` instead of
    /// the operating system. Writing two different files with the same
    /// generator state breaks the encryption of both.
    #[must_use]
    pub fn with_random(mut self, random: Random) -> Self {
        self.random = Some(random);
        self
    }

    /// The file encryption key and the entries of the standard security
    /// handler (7.6.4.4.7 to 7.6.4.4.9).
    fn standard(&self, encrypt_metadata: bool, random: &mut Random) -> Result<(Vec<u8>, Dictionary)> {
        let prepare = |password: &str, which: &str| {
            let text = saslprep::saslprep(password, saslprep::Usage::Stored)
                .map_err(|e| Error::new(ErrorKind::InvalidPassword, format!("{which} password: {e}")))?;
            Ok::<_, Error>(truncate(text.into_bytes()))
        };
        let user = prepare(&self.user_password, "user")?;
        let owner = prepare(&self.owner_password, "owner")?;
        if owner.is_empty() {
            return Err(Error::new(
                ErrorKind::InvalidPassword,
                "an empty owner password would give everybody owner access",
            ));
        }
        let key: [u8; 32] = random.bytes();
        // Algorithms 8 and 9: hash, validation salt, key salt; and the file
        // encryption key encrypted with a key derived from the password.
        let mut entry = |password: &[u8], user_entry: &[u8]| -> Result<(Vec<u8>, Vec<u8>)> {
            let (validation, key_salt): ([u8; 8], [u8; 8]) = (random.bytes(), random.bytes());
            let mut value = hash(password, &validation, user_entry).to_vec();
            value.extend_from_slice(&validation);
            value.extend_from_slice(&key_salt);
            let wrapped = aes(&hash(password, &key_salt, user_entry))?.encrypt_cbc(&[0; 16], &key);
            Ok((value, wrapped.unwrap_or_default()))
        };
        let (u, ue) = entry(&user, &[])?;
        let (o, oe) = entry(&owner, &u)?;
        // Algorithm 10.
        let bits = self.permissions.to_bits() & if self.mac { !Permissions::NO_MAC } else { !0 };
        let mut perms: [u8; 16] = random.bytes();
        perms[..4].copy_from_slice(&bits.to_le_bytes());
        perms[4..8].fill(0xff);
        perms[8] = if encrypt_metadata { b'T' } else { b'F' };
        perms[9..12].copy_from_slice(b"adb");
        let perms = aes(&key)?.encrypt_block(&perms);
        let dict = Dictionary::new()
            .with("O", PdfString::hex(o))
            .with("U", PdfString::hex(u))
            .with("OE", PdfString::hex(oe))
            .with("UE", PdfString::hex(ue))
            // A 32-bit two's complement number (7.6.4.2 NOTE).
            .with("P", i64::from(bits.cast_signed()))
            .with("Perms", PdfString::hex(perms.to_vec()));
        Ok((key.to_vec(), dict))
    }

    /// The entries that describe the method of encryption, without those that
    /// belong to a password or a recipient: the encryption dictionary for a
    /// document requirement (Table 274).
    #[must_use]
    pub fn parameters(&self) -> Dictionary {
        let (name, filter, dict) = self.method();
        dict.with("CF", Dictionary::new().with(name, filter))
    }

    /// The name of the crypt filter, its dictionary, and the encryption
    /// dictionary without `CF`.
    fn method(&self) -> (&'static str, Dictionary, Dictionary) {
        let encrypt_metadata = self.encrypt_metadata && !self.only_files;
        let (version, revision, cfm) = match self.algorithm {
            EncryptionAlgorithm::Aes256Cbc => (5, 6, "AESV3"),
            EncryptionAlgorithm::Aes256Gcm => (6, 7, "AESV4"),
        };
        let mut filter = Dictionary::new().with("Type", Object::name("CryptFilter")).with("CFM", Object::name(cfm));
        let (mut dict, name) = if self.recipients.is_none() {
            // The standard security handler gives Length in bytes (Table 25)
            // and supports no other event (7.6.4.1).
            filter.set("AuthEvent", Object::name("DocOpen"));
            filter.set("Length", 32);
            let mut dict = Dictionary::new().with("Filter", Object::name("Standard")).with("R", revision);
            if self.algorithm == EncryptionAlgorithm::Aes256Cbc {
                // Table 20 has this entry only for V 2 and 3, but without it
                // Acrobat cannot decrypt the file.
                dict.set("Length", 256);
            }
            (dict, "StdCF")
        } else {
            filter.set("AuthEvent", Object::name(if self.only_files { "EFOpen" } else { "DocOpen" }));
            filter.set("Length", 256);
            if !encrypt_metadata && !self.only_files {
                filter.set("EncryptMetadata", false);
            }
            let dict = Dictionary::new()
                .with("Filter", Object::name("Adobe.PubSec"))
                .with("SubFilter", Object::name("adbe.pkcs7.s5"))
                .with("Length", 256);
            (dict, "DefaultCryptFilter")
        };
        let default = if self.only_files { "Identity" } else { name };
        dict.set("V", version);
        dict.set("StmF", Object::name(default));
        dict.set("StrF", Object::name(default));
        if self.only_files {
            dict.set("EFF", Object::name(name));
        }
        if !encrypt_metadata {
            dict.set("EncryptMetadata", false);
        }
        (name, filter, dict)
    }

    /// Creates key and encryption dictionary.
    pub(crate) fn begin(&self) -> Result<(Security, Dictionary, Nonces)> {
        let mut random = match &self.random {
            Some(random) => random.clone(),
            None => system_random()?,
        };
        let encrypt_metadata = self.encrypt_metadata && !self.only_files;
        let (version, revision, method) = match self.algorithm {
            EncryptionAlgorithm::Aes256Cbc => (5, 6, CryptMethod::AesV3),
            EncryptionAlgorithm::Aes256Gcm => (6, 7, CryptMethod::AesV4),
        };
        let (name, mut filter, mut dict) = self.method();
        let key = match &self.recipients {
            None => {
                let (key, entries) = self.standard(encrypt_metadata, &mut random)?;
                for (name, value) in entries.iter() {
                    dict.insert(name.clone(), value.clone());
                }
                key
            }
            Some((groups, padding)) => {
                let options = (!self.only_files, !encrypt_metadata, self.mac);
                let (key, recipients) = public_key::seal(groups, *padding, options, &mut random)?;
                filter.set("Recipients", recipients);
                key
            }
        };
        dict.set("CF", Dictionary::new().with(name, filter));
        let mac_salt = self.mac.then(|| random.bytes::<32>().to_vec());
        if let Some(salt) = &mac_salt {
            dict.set("KDFSalt", PdfString::hex(salt.clone()));
        }
        let encrypted = Method { kind: method, key: Some(0) };
        let default = if self.only_files { Method::IDENTITY } else { encrypted };
        let security = Security {
            mac_salt,
            keys: vec![FileKey::new(key)?],
            filters: vec![(Name::from_static(name), Some(encrypted))],
            streams: default,
            strings: default,
            embedded_files: encrypted,
            info: EncryptionInfo {
                handler: if self.recipients.is_some() { SecurityHandler::PublicKey } else { SecurityHandler::Standard },
                version,
                revision: if self.recipients.is_some() { 0 } else { revision },
                key_bits: 256,
                streams: default.kind,
                strings: default.kind,
                embedded_files: method,
                encrypt_metadata,
                permissions: self.permissions,
                access: Access::Owner,
                requires_mac: self.mac,
            },
            dictionary: None,
            metadata: None,
            problems: Vec::new(),
        };
        Ok((security, dict, Nonces::new(random)))
    }
}

pub(crate) fn system_random() -> Result<Random> {
    Random::from_system().map_err(|e| invalid(e.to_string()))
}

/// The version that introduced the encryption of new files.
pub(crate) const REQUIRED_VERSION: Version = Version::PDF_2_0;

/// Source of initialization vectors.
pub(crate) struct Nonces {
    random: Random,
    /// The next GCM vector. Vectors of one session count up from a random
    /// start, so they never repeat within the session, and practically never
    /// between sessions that use the same key (ISO/TS 32003 5.2).
    next: u128,
}

impl Nonces {
    pub(crate) fn new(mut random: Random) -> Self {
        let next = u128::from_be_bytes(random.bytes());
        Self { random, next }
    }

    /// A new generator for other purposes.
    pub(crate) fn fork(&mut self) -> Random {
        Random::from_seed(&self.random.bytes::<32>())
    }

    fn cbc(&mut self) -> [u8; 16] {
        self.random.bytes()
    }

    fn gcm(&mut self) -> [u8; gcm::IV] {
        let bytes = self.next.to_be_bytes();
        self.next = self.next.wrapping_add(1);
        std::array::from_fn(|i| bytes[i + 4])
    }
}

fn aes(key: &[u8]) -> Result<Aes> {
    Aes::new(key).ok_or_else(|| invalid(format!("{} bytes are no AES key", key.len())))
}

fn truncate(mut password: Vec<u8>) -> Vec<u8> {
    password.truncate(127);
    password
}

/// Algorithm 2.B (7.6.4.3.4). `user` is the 48-byte `U` value when dealing
/// with the owner password, else empty.
fn hash(password: &[u8], salt: &[u8], user: &[u8]) -> [u8; 32] {
    let mut k = sha2::sha256(&[password, salt, user].concat()).to_vec();
    let mut round = 0u32;
    loop {
        let k1 = [password, &k, user].concat().repeat(64);
        // K has at least 32 bytes and K1 a multiple of 64.
        let iv: [u8; 16] = std::array::from_fn(|i| k[i + 16]);
        let Some(e) = Aes::new(&k[..16]).and_then(|a| a.encrypt_cbc(&iv, &k1)) else { break };
        // 256 is 1 modulo 3, so the digit sum decides.
        k = match e[..16].iter().map(|&b| u32::from(b)).sum::<u32>() % 3 {
            0 => sha2::sha256(&e).to_vec(),
            1 => sha2::sha384(&e).to_vec(),
            _ => sha2::sha512(&e).to_vec(),
        };
        round += 1;
        if round >= 64 && e.last().is_none_or(|&b| u32::from(b) + 32 <= round) {
            break;
        }
    }
    std::array::from_fn(|i| k[i])
}

/// The padding string of Algorithm 2.
const PADDING: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08, 0x2e, 0x2e, 0x00,
    0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

/// The password handling of revisions 2 to 4.
struct Legacy<'a> {
    revision: i64,
    key_length: usize,
    o: &'a [u8],
    u: &'a [u8],
    permissions: u32,
    file_id: &'a [u8],
    encrypt_metadata: bool,
}

impl Legacy<'_> {
    /// PDFDocEncoding, padded or truncated to 32 bytes (Algorithm 2 a).
    fn pad(password: &str) -> Option<[u8; 32]> {
        let bytes: Vec<u8> = password.chars().map(char_to_pdfdoc).collect::<Option<_>>()?;
        Some(Self::pad_bytes(&bytes))
    }

    fn pad_bytes(bytes: &[u8]) -> [u8; 32] {
        std::array::from_fn(|i| if i < bytes.len() { bytes[i] } else { PADDING[i - bytes.len()] })
    }

    /// RC4 with the key changed by each counter value (Algorithms 3 g, 5 e, 7 b).
    fn rc4_rounds(key: &[u8], data: &[u8], counters: impl Iterator<Item = u8>) -> Vec<u8> {
        counters.fold(data.to_vec(), |data, n| rc4(&key.iter().map(|b| b ^ n).collect::<Vec<_>>(), &data))
    }

    /// Algorithm 2.
    fn file_key(&self, password: &[u8; 32]) -> Vec<u8> {
        let mut input = password.to_vec();
        input.extend_from_slice(self.o);
        input.extend_from_slice(&self.permissions.to_le_bytes());
        input.extend_from_slice(self.file_id);
        if self.revision >= 4 && !self.encrypt_metadata {
            input.extend_from_slice(&[0xff; 4]);
        }
        let mut digest = md5(&input);
        if self.revision >= 3 {
            for _ in 0..50 {
                digest = md5(&digest[..self.key_length]);
            }
        }
        digest[..self.key_length].to_vec()
    }

    /// Algorithm 6: the file encryption key if this is the user password.
    fn authenticate_user(&self, password: &[u8; 32]) -> Option<Vec<u8>> {
        let key = self.file_key(password);
        let matches = if self.revision == 2 {
            equal(&rc4(&key, &PADDING), self.u)
        } else {
            let digest = md5(&[&PADDING, self.file_id].concat());
            equal(&Self::rc4_rounds(&key, &digest, 0..=19), &self.u[..16])
        };
        matches.then_some(key)
    }

    /// Algorithm 7: the file encryption key if this is the owner password.
    fn authenticate_owner(&self, password: &[u8; 32]) -> Option<Vec<u8>> {
        let mut digest = md5(password);
        if self.revision >= 3 {
            for _ in 0..50 {
                digest = md5(&digest);
            }
        }
        let key = &digest[..self.key_length];
        let user = if self.revision == 2 { rc4(key, self.o) } else { Self::rc4_rounds(key, self.o, (0..=19).rev()) };
        self.authenticate_user(&Self::pad_bytes(&user))
    }
}

/// A file encryption key.
#[derive(Clone)]
struct FileKey {
    bytes: Vec<u8>,
    /// The expanded key for `AESV3` and `AESV4`.
    cipher: Option<Aes>,
}

impl FileKey {
    fn new(bytes: Vec<u8>) -> Result<Self> {
        Ok(Self { cipher: if bytes.len() == 32 { Some(aes(&bytes)?) } else { None }, bytes })
    }

    fn cipher(&self) -> Result<&Aes> {
        self.cipher.as_ref().ok_or_else(|| invalid("AES-256 needs a key of 32 bytes"))
    }
}

/// What a crypt filter does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Method {
    kind: CryptMethod,
    /// Index of the key; `None` if it is not available or not needed.
    key: Option<usize>,
}

impl Method {
    const IDENTITY: Self = Self { kind: CryptMethod::Identity, key: None };
}

/// The state needed to encrypt and decrypt the objects of one file.
#[derive(Clone)]
pub(crate) struct Security {
    /// With public-key security handlers every crypt filter can have a key
    /// of its own.
    keys: Vec<FileKey>,
    streams: Method,
    strings: Method,
    embedded_files: Method,
    /// `KDFSalt` (ISO/TS 32004 Table 2).
    mac_salt: Option<Vec<u8>>,
    /// Entries of `CF`; `None` marks methods that are not supported.
    filters: Vec<(Name, Option<Method>)>,
    pub(crate) info: EncryptionInfo,
    /// The encryption dictionary itself, whose strings are not encrypted.
    pub(crate) dictionary: Option<ObjectId>,
    /// The document's metadata stream, if it is not encrypted.
    pub(crate) metadata: Option<ObjectId>,
    pub(crate) problems: Vec<Diagnostic>,
}

impl std::fmt::Debug for Security {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Security").field("info", &self.info).finish_non_exhaustive()
    }
}

/// The first `length` bytes of a required string.
fn string<'a>(dict: &'a Dictionary, key: &str, length: usize) -> Result<&'a [u8]> {
    match dict.get(key) {
        Some(Object::String(s)) if s.as_bytes().len() >= length => Ok(&s.as_bytes()[..length]),
        _ => Err(invalid(format!("encryption dictionary: {key} shall be a string of {length} bytes"))),
    }
}

impl Security {
    /// Reads the encryption dictionary and authenticates the password or
    /// recipient. `file_id` is the first element of the trailer's `ID`.
    pub(crate) fn open(dict: &Dictionary, file_id: &[u8], credential: Credential<'_>) -> Result<Self> {
        let password = match (dict.get_name("Filter"), credential) {
            (Some(n), Credential::Password(password)) if *n == "Standard" => password,
            // Nobody needs a key if the password is empty.
            (Some(n), Credential::Recipient(_)) if *n == "Standard" => "",
            (Some(n), credential) => {
                // Any handler can be used that supports the format (7.6.5.2).
                let format = dict.get_name("SubFilter").map(Name::as_bytes);
                let revision = match format {
                    Some(b"adbe.pkcs7.s3") => 2,
                    Some(b"adbe.pkcs7.s4" | b"adbe.pkcs7.s5") => 3,
                    _ => {
                        let name = String::from_utf8_lossy(n.as_bytes()).into_owned();
                        return Err(Error::unsupported("7.6.2", format!("security handler {name} is not supported")));
                    }
                };
                let recipient = match credential {
                    Credential::Password(_) => None,
                    Credential::Recipient(recipient) => Some(recipient),
                };
                return Self::open_public(dict, format == Some(b"adbe.pkcs7.s5"), revision, recipient);
            }
            (None, _) => return Err(invalid("encryption dictionary: Filter is required")),
        };
        let integer = |key: &str| {
            dict.get_integer(key).ok_or_else(|| invalid(format!("encryption dictionary: {key} shall be an integer")))
        };
        let (version, revision) = (integer("V")?, integer("R")?);
        let key_length = match (version, revision) {
            (1, 2 | 3) => 5,
            (2, 2 | 3) => match dict.get("Length") {
                None => 5,
                Some(Object::Integer(n)) if (40..=128).contains(n) && n % 8 == 0 => (*n / 8) as usize,
                Some(_) => return Err(invalid("Length shall be a multiple of 8 from 40 to 128")),
            },
            (4, 4) => 16,
            (5, 6) | (6, 7) => 32,
            (0 | 3, _) | (_, 5) => {
                return Err(Error::unsupported("7.6.2", format!("V {version} with R {revision} shall not be used")));
            }
            _ => return Err(invalid(format!("V {version} does not go with R {revision}"))),
        };
        // P is a 32-bit quantity; some writers store it without sign.
        let p = integer("P")?;
        let bits = (i64::from(i32::MIN)..=i64::from(u32::MAX))
            .contains(&p)
            .then_some(p as u32)
            .ok_or_else(|| invalid("P shall fit into 32 bits"))?;
        let encrypt_metadata = match dict.get("EncryptMetadata") {
            _ if version < 4 => true,
            None => true,
            Some(Object::Boolean(b)) => *b,
            Some(_) => return Err(invalid("EncryptMetadata shall be a boolean")),
        };
        let mut problems = Vec::new();
        let only_files = Self::asks_for_files_only(dict);
        let (key, access) = if key_length == 32 {
            match Self::authenticate(dict, password) {
                Ok(found) => {
                    Self::check_perms(dict, &found.0, bits, encrypt_metadata, &mut problems)?;
                    found
                }
                Err(_) if only_files && password.is_empty() => (Vec::new(), Access::Locked),
                Err(e) => return Err(e),
            }
        } else {
            let legacy = Legacy {
                revision,
                key_length: if revision == 2 { 5 } else { key_length },
                o: string(dict, "O", 32)?,
                u: string(dict, "U", 32)?,
                permissions: bits,
                file_id,
                encrypt_metadata,
            };
            let is_empty = password.is_empty();
            let password = Legacy::pad(password);
            let owner = password.and_then(|p| legacy.authenticate_owner(&p)).map(|k| (k, Access::Owner));
            owner
                .or_else(|| password.and_then(|p| legacy.authenticate_user(&p)).map(|k| (k, Access::User)))
                .or_else(|| (only_files && is_empty).then(|| (Vec::new(), Access::Locked)))
                .ok_or_else(Self::wrong_password)?
        };
        let requires_mac = version >= 5 && bits & Permissions::NO_MAC == 0;
        let reserved = if requires_mac { 0xffff_e0c0 } else { 0xffff_f0c0 };
        let mac_salt = Self::read_mac_salt(dict, version, requires_mac, &mut problems);
        if bits & 3 != 0 || (revision >= 3 && bits & reserved != reserved) {
            problems.push(Diagnostic { clause: "7.6.4.2", message: format!("reserved bits of P ({p}) are wrong") });
        }
        let available = access != Access::Locked;
        let rc4 = Method { kind: CryptMethod::Rc4, key: available.then_some(0) };
        let mut security = Self {
            keys: if available { vec![FileKey::new(key)?] } else { Vec::new() },
            streams: rc4,
            strings: rc4,
            embedded_files: rc4,
            info: EncryptionInfo {
                handler: SecurityHandler::Standard,
                version,
                revision,
                key_bits: key_length * 8,
                streams: CryptMethod::Rc4,
                strings: CryptMethod::Rc4,
                embedded_files: CryptMethod::Rc4,
                encrypt_metadata,
                permissions: Permissions::from_bits(bits, revision),
                access,
                requires_mac,
            },
            mac_salt,
            filters: Vec::new(),
            dictionary: None,
            metadata: None,
            problems,
        };
        if version >= 4 {
            for (name, filter) in dict.get_dictionary("CF").into_iter().flat_map(Dictionary::iter) {
                let kind = filter.as_dictionary().and_then(|filter| filter_method(filter, version));
                security.filters.push((name.clone(), kind.map(|kind| Method { kind, key: available.then_some(0) })));
            }
            security.select_filters(dict)?;
        }
        Ok(security)
    }

    /// `KDFSalt` (ISO/TS 32004 Table 2).
    fn read_mac_salt(
        dict: &Dictionary,
        version: i64,
        required: bool,
        problems: &mut Vec<Diagnostic>,
    ) -> Option<Vec<u8>> {
        match dict.get("KDFSalt") {
            Some(Object::String(salt)) if version >= 5 && salt.as_bytes().len() == 32 => Some(salt.as_bytes().to_vec()),
            None if !required => None,
            _ => {
                let message = "KDFSalt shall be a string of 32 bytes".into();
                problems.push(Diagnostic { clause: "ISO/TS 32004 5.1.1", message });
                None
            }
        }
    }

    /// Reads the encryption dictionary of a public-key security handler
    /// (7.6.5). `with_filters` is the format `adbe.pkcs7.s5`, and `revision`
    /// the one of the standard security handler whose permissions apply.
    fn open_public(
        dict: &Dictionary,
        with_filters: bool,
        revision: i64,
        mut recipient: Option<&mut dyn Recipient>,
    ) -> Result<Self> {
        let given = recipient.is_some();
        let version = dict.get_integer("V").ok_or_else(|| invalid("encryption dictionary: V shall be an integer"))?;
        match (version, with_filters) {
            (1 | 2, false) | (4..=6, true) => {}
            (0 | 3, _) => return Err(Error::unsupported("7.6.2", format!("V {version} shall not be used"))),
            _ => return Err(invalid(format!("V {version} does not go with this SubFilter (Table 23)"))),
        }
        let only_files = with_filters && Self::asks_for_files_only(dict);
        // Crypt filters of this handler tell whether metadata is encrypted
        // (Table 27), other writers use the entry of Table 20.
        let boolean = |dict: &Dictionary| match dict.get("EncryptMetadata") {
            None => Ok(None),
            Some(Object::Boolean(b)) => Ok(Some(*b)),
            Some(_) => Err(invalid("EncryptMetadata shall be a boolean")),
        };
        let filters = dict.get_dictionary("CF");
        let filter = |key: &str| filters?.get_bytes(dict.get_name(key)?.as_bytes())?.as_dictionary();
        let encrypt_metadata = match filter("StmF").map(boolean).transpose()?.flatten() {
            _ if !with_filters => true,
            Some(value) => value,
            None => boolean(dict)?.unwrap_or(true),
        };
        let identity = Method::IDENTITY;
        let mut security = Self {
            keys: Vec::new(),
            streams: identity,
            strings: identity,
            embedded_files: identity,
            info: EncryptionInfo {
                handler: SecurityHandler::PublicKey,
                version,
                revision: 0,
                key_bits: 0,
                streams: CryptMethod::Identity,
                strings: CryptMethod::Identity,
                embedded_files: CryptMethod::Identity,
                encrypt_metadata,
                permissions: Permissions::ALL,
                access: Access::Owner,
                requires_mac: false,
            },
            mac_salt: None,
            filters: Vec::new(),
            dictionary: None,
            metadata: None,
            problems: Vec::new(),
        };
        let mut permissions = None;
        if with_filters {
            for (name, entry) in filters.into_iter().flat_map(Dictionary::iter) {
                let Some(filter) = entry.as_dictionary() else { continue };
                let Some(method) = filter_method(filter, version) else {
                    security.filters.push((name.clone(), None));
                    continue;
                };
                let length = match (method, filter.get_integer("Length")) {
                    (CryptMethod::AesV3 | CryptMethod::AesV4, _) => 32,
                    (CryptMethod::AesV2, _) => 16,
                    // Some writers give bytes instead of bits.
                    (_, Some(n @ 5..=16)) => n as usize,
                    (_, Some(n)) if (40..=128).contains(&n) && n % 8 == 0 => (n / 8) as usize,
                    (_, None) => 5,
                    _ => return Err(invalid("Length shall be a multiple of 8 from 40 to 128 (Table 25)")),
                };
                let used = |key: &str| dict.get_name(key) == Some(name);
                let default = used("StmF") || used("StrF");
                let purpose = Purpose { method, length, plain_metadata: default && !encrypt_metadata };
                let opened = public_key::open(
                    filter,
                    purpose,
                    recipient.as_mut().map(|r| &mut **r as &mut dyn Recipient),
                    &mut security.problems,
                )?;
                let key = match opened {
                    Some(opened) => {
                        if default && permissions.is_none() {
                            permissions = opened.permissions;
                        }
                        Some(security.add_key(opened.key)?)
                    }
                    None if default => return Err(public_key::no_recipient(given)),
                    None => None,
                };
                security.filters.push((name.clone(), Some(Method { kind: method, key })));
            }
            security.select_filters(dict)?;
            let files = security.embedded_files;
            if files.kind != CryptMethod::Identity && files.key.is_none() && only_files {
                security.info.access = Access::Locked;
            }
        } else {
            let length = match dict.get("Length") {
                _ if version == 1 => 5,
                None => 5,
                Some(Object::Integer(n)) if (40..=128).contains(n) && n % 8 == 0 => (*n / 8) as usize,
                Some(_) => return Err(invalid("Length shall be a multiple of 8 from 40 to 128")),
            };
            let purpose = Purpose { method: CryptMethod::Rc4, length, plain_metadata: false };
            let opened = public_key::open(dict, purpose, recipient, &mut security.problems)?;
            let opened = opened.ok_or_else(|| public_key::no_recipient(given))?;
            permissions = opened.permissions;
            let method = Method { kind: CryptMethod::Rc4, key: Some(security.add_key(opened.key)?) };
            (security.streams, security.strings, security.embedded_files) = (method, method, method);
            let kind = CryptMethod::Rc4;
            (security.info.streams, security.info.strings, security.info.embedded_files) = (kind, kind, kind);
        }
        if let Some(bits) = permissions {
            security.info.permissions = Permissions::from_bits(bits, revision);
            if !public_key::is_owner(bits) {
                security.info.access = Access::User;
            }
            security.info.requires_mac = version >= 5 && bits & Permissions::NO_MAC == 0;
        }
        security.mac_salt = Self::read_mac_salt(dict, version, security.info.requires_mac, &mut security.problems);
        security.info.key_bits = security.keys.first().map_or(0, |key| key.bytes.len() * 8);
        Ok(security)
    }

    fn add_key(&mut self, key: Vec<u8>) -> Result<usize> {
        self.keys.push(FileKey::new(key)?);
        Ok(self.keys.len() - 1)
    }

    /// Whether only embedded files are encrypted, and readers need the
    /// password only for them (`EFOpen`, Table 25).
    fn asks_for_files_only(dict: &Dictionary) -> bool {
        let plain = |key: &str| dict.get(key).is_none_or(|f| f.as_name().is_some_and(|n| *n == "Identity"));
        let filters = dict.get_dictionary("CF");
        let filter = dict.get_name("EFF").and_then(|eff| filters?.get_bytes(eff.as_bytes())?.as_dictionary());
        dict.get_integer("V").is_some_and(|v| v >= 4)
            && plain("StmF")
            && plain("StrF")
            && filter.and_then(|f| f.get_name("AuthEvent")).is_some_and(|event| *event == "EFOpen")
    }

    /// The keys for the MAC, if the file can have one.
    pub(crate) fn mac_keys(&self) -> Option<MacKeys> {
        if self.info.access == Access::Locked {
            return None;
        }
        // Public-key security handlers use the key of this filter (ISO/TS
        // 32004 6.4).
        let named = self.filters.iter().find(|(name, _)| *name == "DefaultCryptFilter");
        let index = match (self.info.handler, named) {
            (SecurityHandler::PublicKey, Some((_, Some(method)))) => method.key?,
            _ => 0,
        };
        let key = self.keys.get(index)?;
        self.mac_salt.as_ref().map(|salt| MacKeys { file_key: key.bytes.clone(), salt: salt.clone() })
    }

    pub(crate) fn locked() -> Error {
        Error::new(ErrorKind::InvalidPassword, "the encrypted embedded files can only be read with the password or key")
    }

    fn wrong_password() -> Error {
        Error::new(ErrorKind::InvalidPassword, "the password is neither the user nor the owner password")
    }

    /// Algorithm 2.A (7.6.4.3.3) with Algorithms 11 and 12.
    fn authenticate(dict: &Dictionary, password: &str) -> Result<(Vec<u8>, Access)> {
        // Some writers do not prepare passwords with SASLprep, so the
        // password is tried unchanged as well.
        let raw = truncate(password.as_bytes().to_vec());
        let mut candidates: Vec<Vec<u8>> = saslprep::saslprep(password, saslprep::Usage::Query)
            .map(|s| truncate(s.into_bytes()))
            .into_iter()
            .collect();
        if !candidates.contains(&raw) {
            candidates.push(raw);
        }
        let (u, o) = (string(dict, "U", 48)?, string(dict, "O", 48)?);
        for (entry, wrapped, user, access) in [(o, "OE", u, Access::Owner), (u, "UE", &[][..], Access::User)] {
            for password in &candidates {
                if equal(&hash(password, &entry[32..40], user), &entry[..32]) {
                    let wrapped = string(dict, wrapped, 32)?;
                    let key = aes(&hash(password, &entry[40..48], user))?.decrypt_cbc(&[0; 16], wrapped);
                    return Ok((key.unwrap_or_default(), access));
                }
            }
        }
        Err(Self::wrong_password())
    }

    /// Algorithm 13. Differences do not prevent reading.
    fn check_perms(
        dict: &Dictionary,
        key: &[u8],
        bits: u32,
        encrypt_metadata: bool,
        out: &mut Vec<Diagnostic>,
    ) -> Result<()> {
        let mut problem = |message: &str| out.push(Diagnostic { clause: "7.6.4.4.12", message: message.into() });
        let Some(perms) = string(dict, "Perms", 16)?.first_chunk::<16>() else { return Ok(()) };
        let plain = aes(key)?.decrypt_block(perms);
        if plain[9..12] != *b"adb" {
            problem("Perms was not encrypted with the file encryption key");
        } else {
            if plain[..4] != bits.to_le_bytes() {
                problem("the permissions in P and Perms differ");
            }
            if plain[8] != if encrypt_metadata { b'T' } else { b'F' } {
                problem("EncryptMetadata and Perms differ");
            }
        }
        Ok(())
    }

    /// Reads `StmF`, `StrF` and `EFF` (7.6.6).
    fn select_filters(&mut self, dict: &Dictionary) -> Result<()> {
        let method = |key: &str, default: Method| match dict.get(key) {
            None => Ok(default),
            Some(Object::Name(n)) => self.method(n),
            Some(_) => Err(invalid(format!("{key} shall be a name"))),
        };
        let streams = method("StmF", Method::IDENTITY)?;
        let strings = method("StrF", Method::IDENTITY)?;
        let embedded_files = method("EFF", streams)?;
        (self.streams, self.strings, self.embedded_files) = (streams, strings, embedded_files);
        self.info.streams = streams.kind;
        self.info.strings = strings.kind;
        self.info.embedded_files = embedded_files.kind;
        Ok(())
    }

    /// The method of a named crypt filter.
    fn method(&self, name: &Name) -> Result<Method> {
        // Table 26 names take precedence over CF (Table 20).
        if *name == "Identity" {
            return Ok(Method::IDENTITY);
        }
        let shown = || String::from_utf8_lossy(name.as_bytes()).into_owned();
        match self.filters.iter().find(|(n, _)| n == name) {
            Some((_, Some(method))) => Ok(*method),
            Some((_, None)) => Err(Error::unsupported("7.6.6", format!("the method of crypt filter {}", shown()))),
            None => Err(invalid(format!("crypt filter {} is not defined", shown()))),
        }
    }

    /// The method for a stream's data, and whether the stream names it in a
    /// `Crypt` filter (7.4.10).
    fn stream_method(&self, id: ObjectId, dict: &Dictionary) -> Result<(Method, bool)> {
        if let Some(name) = crypt_filter(dict)? {
            return Ok((self.method(&name)?, true));
        }
        let method = if self.metadata == Some(id) {
            Method::IDENTITY
        } else if dict.has_type("EmbeddedFile") {
            self.embedded_files
        } else {
            self.streams
        };
        Ok((method, false))
    }

    /// The key for a method other than `Identity`.
    fn key(&self, method: Method) -> Result<&FileKey> {
        method.key.and_then(|index| self.keys.get(index)).ok_or_else(Self::locked)
    }

    fn decrypt(&self, method: Method, id: ObjectId, data: &[u8]) -> Result<Vec<u8>> {
        let cbc = |aes: &Aes| {
            let (iv, rest) = data.split_first_chunk()?;
            aes.decrypt_cbc_padded(iv, rest)
        };
        if method.kind == CryptMethod::Identity {
            return Ok(data.to_vec());
        }
        let key = self.key(method)?;
        match method.kind {
            CryptMethod::Identity => return Ok(data.to_vec()),
            CryptMethod::Rc4 => return Ok(rc4(&object_key(key, id, false), data)),
            // Some writers leave empty strings and streams as they are.
            _ if data.is_empty() => return Ok(Vec::new()),
            CryptMethod::AesV2 => cbc(&aes(&object_key(key, id, true))?),
            CryptMethod::AesV3 => cbc(key.cipher()?),
            CryptMethod::AesV4 => {
                let aes = key.cipher()?;
                data.split_first_chunk().and_then(|(iv, rest)| gcm::open(aes, iv, &[], rest))
            }
        }
        .ok_or_else(|| invalid(format!("object {id}: data encrypted with {} is damaged", method.kind)))
    }

    fn encrypt(&self, method: Method, id: ObjectId, data: &[u8], nonces: &mut Nonces) -> Result<Vec<u8>> {
        let cbc = |aes: &Aes, iv: [u8; 16]| [&iv[..], &aes.encrypt_cbc_padded(&iv, data)].concat();
        if method.kind == CryptMethod::Identity {
            return Ok(data.to_vec());
        }
        let key = self.key(method)?;
        Ok(match method.kind {
            CryptMethod::Identity => data.to_vec(),
            CryptMethod::Rc4 => rc4(&object_key(key, id, false), data),
            CryptMethod::AesV2 => cbc(&aes(&object_key(key, id, true))?, nonces.cbc()),
            CryptMethod::AesV3 => cbc(key.cipher()?, nonces.cbc()),
            CryptMethod::AesV4 => {
                let iv = nonces.gcm();
                let sealed = gcm::seal(key.cipher()?, &iv, &[], data).ok_or_else(|| {
                    Error::new(ErrorKind::LimitExceeded, "AES-GCM is limited to 2^39 - 256 bits per object")
                })?;
                [&iv[..], &sealed].concat()
            }
        })
    }

    /// Decrypts an object read from the file (not from an object stream).
    pub(crate) fn decrypt_body(&self, id: ObjectId, mut body: IndirectBody) -> Result<IndirectBody> {
        if self.dictionary == Some(id) {
            return Ok(body);
        }
        self.transform(id, &mut body, |method, data| self.decrypt(method, id, data))?;
        if let IndirectBody::Stream(s) = &mut body {
            if s.dict.contains_key("Length") {
                s.dict.set("Length", s.data.len());
            }
            // The data no longer needs the filter; Identity is harmless and
            // stays, so that an updated stream remains unencrypted.
            if crypt_filter(&s.dict)?.is_some_and(|name| name != "Identity") {
                remove_crypt_filter(&mut s.dict);
            }
        }
        Ok(body)
    }

    /// Encrypts an object that will be written outside of object streams.
    pub(crate) fn encrypt_body(
        &self,
        id: ObjectId,
        mut body: IndirectBody,
        nonces: &mut Nonces,
    ) -> Result<IndirectBody> {
        if self.dictionary == Some(id) {
            return Ok(body);
        }
        if let IndirectBody::Stream(s) = &mut body
            && self.metadata == Some(id)
            && crypt_filter(&s.dict)?.is_none()
        {
            add_identity_filter(&mut s.dict);
        }
        self.transform(id, &mut body, |method, data| self.encrypt(method, id, data, nonces))?;
        Ok(body)
    }

    /// Applies `change` to the strings and the data of `body` (7.6.2).
    fn transform(
        &self,
        id: ObjectId,
        body: &mut IndirectBody,
        mut change: impl FnMut(Method, &[u8]) -> Result<Vec<u8>>,
    ) -> Result<()> {
        let strings = self.strings;
        let mut change_string = |data: &[u8]| change(strings, data);
        match body {
            IndirectBody::Object(o) if strings != Method::IDENTITY => change_strings(o, MAX_DEPTH, &mut change_string),
            IndirectBody::Object(_) => Ok(()),
            // Cross-reference streams are never encrypted (7.5.8.2).
            IndirectBody::Stream(s) if s.dict.has_type("XRef") => Ok(()),
            IndirectBody::Stream(Stream { dict, data }) => {
                if strings != Method::IDENTITY {
                    change_dictionary(dict, MAX_DEPTH, &mut change_string)?;
                }
                let (method, _) = self.stream_method(id, dict)?;
                // Data in external files is not part of the PDF file.
                if method != Method::IDENTITY && !dict.contains_key("F") {
                    *data = change(method, data)?;
                }
                Ok(())
            }
        }
    }
}

/// The key for one object (Algorithm 1 a to d).
fn object_key(key: &FileKey, id: ObjectId, aes: bool) -> Vec<u8> {
    let mut input = key.bytes.clone();
    input.extend_from_slice(&id.number.to_le_bytes()[..3]);
    input.extend_from_slice(&id.generation.to_le_bytes());
    if aes {
        input.extend_from_slice(b"sAlT");
    }
    md5(&input)[..(key.bytes.len() + 5).min(16)].to_vec()
}

/// The method of a crypt filter if it fits the version, which determines the
/// length of the file encryption key.
fn filter_method(filter: &Dictionary, version: i64) -> Option<CryptMethod> {
    match (filter.get_name("CFM")?.as_bytes(), version) {
        (b"V2", 4) => Some(CryptMethod::Rc4),
        (b"AESV2", 4) => Some(CryptMethod::AesV2),
        (b"AESV3", 5 | 6) => Some(CryptMethod::AesV3),
        (b"AESV4", 6) => Some(CryptMethod::AesV4),
        _ => None,
    }
}

type Change<'a> = &'a mut dyn FnMut(&[u8]) -> Result<Vec<u8>>;

fn change_strings(object: &mut Object, depth: usize, change: Change<'_>) -> Result<()> {
    let Some(depth) = depth.checked_sub(1) else {
        return Err(Error::new(ErrorKind::LimitExceeded, "objects are nested too deeply to be encrypted"));
    };
    match object {
        Object::String(s) => {
            let bytes = change(s.as_bytes())?;
            *s = match s.format() {
                StringFormat::Literal => PdfString::literal(bytes),
                StringFormat::Hexadecimal => PdfString::hex(bytes),
            };
        }
        Object::Array(items) => {
            for item in items {
                change_strings(item, depth, change)?;
            }
        }
        Object::Dictionary(d) => change_dictionary(d, depth, change)?,
        _ => {}
    }
    Ok(())
}

fn change_dictionary(dict: &mut Dictionary, depth: usize, change: Change<'_>) -> Result<()> {
    // The Contents of a signature dictionary is not encrypted (7.6.2). Type
    // is optional there (Table 255), ByteRange identifies it as well.
    let signature = dict.has_type("Sig") || dict.has_type("DocTimeStamp") || dict.get_array("ByteRange").is_some();
    for (key, value) in dict.iter_mut() {
        if !(signature && *key == "Contents") {
            change_strings(value, depth, change)?;
        }
    }
    Ok(())
}

/// The crypt filter a stream names (7.4.10, Table 14).
fn crypt_filter(dict: &Dictionary) -> Result<Option<Name>> {
    let is_crypt = |o: &Object| o.as_name().is_some_and(|n| *n == "Crypt");
    let params = match dict.get("Filter") {
        Some(filter @ Object::Name(_)) if is_crypt(filter) => match dict.get("DecodeParms") {
            Some(Object::Array(items)) => items.first(),
            other => other,
        },
        Some(Object::Array(filters)) => {
            if filters.iter().skip(1).any(is_crypt) {
                return Err(Error::new(ErrorKind::InvalidStream, "Crypt shall be the first filter (7.4.10)"));
            }
            if !filters.first().is_some_and(is_crypt) {
                return Ok(None);
            }
            match dict.get("DecodeParms") {
                Some(Object::Array(items)) => items.first(),
                other => other,
            }
        }
        _ => return Ok(None),
    };
    let name = params.and_then(Object::as_dictionary).and_then(|d| d.get_name("Name"));
    Ok(Some(name.cloned().unwrap_or_else(|| Name::from_static("Identity"))))
}

fn remove_crypt_filter(dict: &mut Dictionary) {
    for key in ["Filter", "DecodeParms"] {
        let rest = match dict.remove(key.as_bytes()) {
            Some(Object::Array(items)) if items.len() > 1 => items[1..].to_vec(),
            _ => continue,
        };
        dict.set(key, Object::Array(rest));
    }
}

/// Puts `Crypt` with the `Identity` filter in front of the other filters.
fn add_identity_filter(dict: &mut Dictionary) {
    let list = |value: Option<Object>| match value {
        None => Vec::new(),
        Some(Object::Array(items)) => items,
        Some(other) => vec![other],
    };
    let mut filters = list(dict.remove(b"Filter"));
    let mut params = list(dict.remove(b"DecodeParms"));
    params.resize(filters.len(), Object::Null);
    filters.insert(0, Object::name("Crypt"));
    let identity =
        Dictionary::new().with("Type", Object::name("CryptFilterDecodeParms")).with("Name", Object::name("Identity"));
    dict.set("Filter", Object::Array(filters));
    // As in the example of 7.6.6, which more readers understand than an
    // array with one dictionary.
    let params = if params.is_empty() {
        Object::Dictionary(identity)
    } else {
        params.insert(0, identity.into());
        Object::Array(params)
    };
    dict.set("DecodeParms", params);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_bits() {
        // 7.6.4.2 NOTE: -44 for revision 2 permits printing and copying.
        let p = Permissions::from_bits((-44i32).cast_unsigned(), 2);
        assert!(p.print && p.copy && !p.modify && !p.annotate);
        assert!(p.print_high_quality && !p.fill_forms && !p.assemble);
        assert_eq!(Permissions::ALL.to_bits().cast_signed(), -4);
        assert_eq!(Permissions::NONE.to_bits() & 3, 0);
        for bits in 0..128u32 {
            let bit = |n: u32| bits >> n & 1 != 0;
            let p = Permissions {
                print: bit(0),
                print_high_quality: bit(1),
                modify: bit(2),
                copy: bit(3),
                annotate: bit(4),
                fill_forms: bit(5) || bit(4),
                assemble: bit(6) || bit(2),
            };
            assert_eq!(Permissions::from_bits(p.to_bits(), 6), p);
            assert_eq!(p.to_bits() & 0xffff_f2c3, 0xffff_f2c0);
        }
    }

    #[test]
    fn crypt_filter_entries() {
        let mut dict = Dictionary::new()
            .with("Filter", Object::name("FlateDecode"))
            .with("DecodeParms", Dictionary::new().with("Predictor", 12));
        let before = dict.clone();
        assert_eq!(crypt_filter(&dict).unwrap(), None);
        add_identity_filter(&mut dict);
        assert_eq!(crypt_filter(&dict).unwrap().unwrap(), "Identity");
        assert_eq!(dict.get_array("Filter").unwrap().len(), 2);
        remove_crypt_filter(&mut dict);
        assert_eq!(dict.get_array("Filter").unwrap(), [before.get("Filter").unwrap().clone()]);
        assert_eq!(dict.get_array("DecodeParms").unwrap(), [before.get("DecodeParms").unwrap().clone()]);
        // Alone, with a name and without parameters.
        let named = Dictionary::new().with("Filter", Object::name("Crypt"));
        assert_eq!(crypt_filter(&named).unwrap().unwrap(), "Identity", "Table 14 default");
        let mut named = named.with("DecodeParms", Dictionary::new().with("Name", Object::name("StdCF")));
        assert_eq!(crypt_filter(&named).unwrap().unwrap(), "StdCF");
        remove_crypt_filter(&mut named);
        assert!(named.is_empty());
        let late =
            Dictionary::new().with("Filter", Object::Array(vec![Object::name("FlateDecode"), Object::name("Crypt")]));
        assert!(crypt_filter(&late).is_err());
    }

    #[test]
    fn gcm_vectors_do_not_repeat() {
        let mut nonces = Nonces::new(Random::from_seed(b"test"));
        let all: std::collections::BTreeSet<_> = (0..1000).map(|_| nonces.gcm()).collect();
        assert_eq!(all.len(), 1000);
    }

    #[test]
    fn secrets_are_not_shown() {
        let encryption = Encryption::new("user-secret", "owner-secret").with_random(Random::from_seed(b"x"));
        let (security, ..) = encryption.begin().unwrap();
        let shown = format!("{encryption:?} {security:?}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(!shown.contains("key:"), "{shown}");
    }
}
