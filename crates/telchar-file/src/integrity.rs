//! Byte ranges of signatures (ISO 32000-2 12.8.1) and the MAC that protects
//! the integrity of encrypted files (ISO/TS 32004).

use crate::reader::PdfFile;
use crate::security::{Access, Security};
use std::io::Write;
use telchar_crypto::{Hash, Random};
use telchar_pki::mac::{self, Integrity};
use telchar_pki::{self as pki, cms};
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, ObjectId, PdfString, Result, write_object};

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidSignature, message)
}

/// Converts an error of the signature formats.
#[must_use]
pub fn signature_error(error: pki::Error) -> Error {
    match error {
        pki::Error::Unsupported(message) => Error::unsupported("12.8", message),
        other => invalid(other.to_string()),
    }
}

/// The `ByteRange` of a signature or MAC: everything but a gap that holds
/// the signature as a hexadecimal string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Offset of the `<` that opens the string.
    pub gap_start: usize,
    /// Offset after the `>` that closes the string.
    pub gap_end: usize,
    /// End of the covered data.
    pub end: usize,
}

impl ByteRange {
    /// Reads a `ByteRange` entry and checks that it covers `input` from its
    /// start to some point, except for exactly the string `value` (12.8.1:
    /// this is required for the signatures of PDF 2.0, and any other range
    /// would allow changes that are not noticed).
    pub fn parse(array: &Object, input: &[u8], value: &[u8]) -> Result<Self> {
        let numbers: Option<Vec<usize>> = array
            .as_array()
            .and_then(|items| items.iter().map(|o| o.as_integer().and_then(|n| usize::try_from(n).ok())).collect());
        let Some([0, gap_start, gap_end, length]) = numbers.as_deref() else {
            return Err(invalid("ByteRange shall be an array of four non-negative integers that starts with 0"));
        };
        let end = gap_end.checked_add(*length).filter(|&end| end <= input.len());
        let Some((end, gap)) = end.and_then(|end| Some((end, input.get(*gap_start..*gap_end)?))) else {
            return Err(invalid("ByteRange exceeds the file"));
        };
        let digits = gap.strip_prefix(b"<").and_then(|g| g.strip_suffix(b">"));
        let same = digits.is_some_and(|digits| {
            digits.len() == 2 * value.len()
                && digits.as_chunks::<2>().0.iter().zip(value).all(|(pair, byte)| {
                    let digit = |b: u8| char::from(b).to_digit(16);
                    digit(pair[0]).zip(digit(pair[1])).is_some_and(|(a, b)| a << 4 | b == u32::from(*byte))
                })
        });
        if !same {
            return Err(invalid("ByteRange does not exclude exactly the signature value"));
        }
        Ok(Self { gap_start: *gap_start, gap_end: *gap_end, end })
    }

    /// The covered bytes of `input`.
    #[must_use]
    pub fn parts<'a>(&self, input: &'a [u8]) -> [&'a [u8]; 2] {
        let part = |from: usize, to: usize| input.get(from..to).unwrap_or_default();
        [part(0, self.gap_start), part(self.gap_end, self.end)]
    }

    /// The digest of the covered bytes.
    #[must_use]
    pub fn digest(&self, input: &[u8], hash: Hash) -> Vec<u8> {
        hash.digest_parts(&self.parts(input))
    }
}

/// Space for `ByteRange` and the value of a signature or MAC in a file that
/// is being written.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Gap {
    /// Where the numbers of the byte range start.
    range: usize,
    /// Where the hexadecimal string starts, and its length.
    start: usize,
    length: usize,
}

/// Width of the space for the last three numbers of a byte range.
const RANGE_WIDTH: usize = 36;

impl Gap {
    /// Writes a dictionary with the additional entries `ByteRange` and `key`,
    /// the latter with space for `size` bytes.
    pub(crate) fn write(out: &mut Vec<u8>, dict: &Dictionary, key: &str, size: usize) -> Result<Self> {
        write_open(out, dict)?;
        out.extend_from_slice(b"/ByteRange [0 ");
        let range = out.len();
        out.extend([b' '; RANGE_WIDTH]);
        let _ = write!(out, "/{key} ");
        let start = out.len();
        out.push(b'<');
        out.resize(out.len() + 2 * size, b'0');
        out.extend_from_slice(b">>>");
        Ok(Self { range, start, length: 2 * size + 2 })
    }

    /// Enters the byte range, once the file is complete.
    pub(crate) fn complete(self, out: &mut [u8]) -> Result<ByteRange> {
        let range = ByteRange { gap_start: self.start, gap_end: self.start + self.length, end: out.len() };
        let text = format!("{} {} {}]", range.gap_start, range.gap_end, range.end - range.gap_end);
        if text.len() > RANGE_WIDTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "the file is too large to be signed"));
        }
        out[self.range..self.range + text.len()].copy_from_slice(text.as_bytes());
        Ok(range)
    }
}

/// Writes a value into the gap, followed by zeros.
fn fill(out: &mut [u8], range: ByteRange, value: &[u8]) -> Result<()> {
    let space = &mut out[range.gap_start + 1..range.gap_end - 1];
    if 2 * value.len() > space.len() {
        let message = format!("the signature has {} bytes, but only {} are reserved", value.len(), space.len() / 2);
        return Err(Error::new(ErrorKind::LimitExceeded, message));
    }
    let digits = value.iter().flat_map(|b| [b >> 4, b & 15]).map(|d| b"0123456789abcdef"[usize::from(d)]);
    space.iter_mut().zip(digits).for_each(|(slot, digit)| *slot = digit);
    Ok(())
}

/// Writes a dictionary without the `>>` at its end.
pub(crate) fn write_open(out: &mut Vec<u8>, dict: &Dictionary) -> Result<()> {
    write_object(out, &Object::Dictionary(dict.clone()))?;
    out.truncate(out.len() - 2);
    Ok(())
}

/// The keys for creating and checking the MAC of one file.
#[derive(Clone)]
pub(crate) struct MacKeys {
    pub(crate) file_key: Vec<u8>,
    pub(crate) salt: Vec<u8>,
}

/// The hash function of new MAC tokens.
const HASH: Hash = Hash::Sha256;

impl MacKeys {
    fn token(&self, integrity: &Integrity, random: &mut Random) -> Result<Vec<u8>> {
        mac::create(&self.file_key, &self.salt, HASH, integrity, random).map_err(signature_error)
    }

    /// Writes the trailer dictionary with space for a MAC of the whole file
    /// (ISO/TS 32004 6.5.1), without its `>>`.
    pub(crate) fn write_trailer(&self, out: &mut Vec<u8>, trailer: &Dictionary, random: &mut Random) -> Result<Gap> {
        // All tokens have the same length.
        let size = self.token(&Integrity { data: vec![0; HASH.size()], signature: None }, random)?.len();
        write_open(out, trailer)?;
        out.extend_from_slice(b"/AuthCode ");
        Gap::write(out, &Dictionary::new().with("MACLocation", Object::name("Standalone")), "MAC", size)
    }

    /// Computes the MAC of a complete file.
    pub(crate) fn seal(&self, out: &mut [u8], gap: Gap, random: &mut Random) -> Result<()> {
        let range = gap.complete(out)?;
        let token = self.token(&Integrity { data: range.digest(out, HASH), signature: None }, random)?;
        fill(out, range, &token)
    }
}

/// The `AuthCode` of a revision whose MAC is attached to a signature.
pub(crate) fn attached_to(signature: ObjectId) -> Dictionary {
    Dictionary::new().with("MACLocation", Object::name("AttachedToSig")).with("SigObjRef", signature)
}

/// A complete file except for the value of one signature.
///
/// Created by [`IncrementalUpdate::write_for_signature`].
///
/// [`IncrementalUpdate::write_for_signature`]: crate::IncrementalUpdate::write_for_signature
pub struct UnsignedFile {
    pub(crate) bytes: Vec<u8>,
    pub(crate) range: ByteRange,
    pub(crate) mac: Option<(MacKeys, Random)>,
}

impl std::fmt::Debug for UnsignedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnsignedFile").field("range", &self.range).finish_non_exhaustive()
    }
}

impl UnsignedFile {
    /// The bytes that the signature will cover.
    #[must_use]
    pub fn byte_range(&self) -> ByteRange {
        self.range
    }

    /// The digest that the signature has to cover.
    #[must_use]
    pub fn digest(&self, hash: Hash) -> Vec<u8> {
        self.range.digest(&self.bytes, hash)
    }

    /// The token for the unsigned attribute of ISO/TS 32004 6.5.2, given the
    /// signature value. `None` if the file has no MAC.
    pub fn mac_token(&mut self, signature_value: &[u8]) -> Result<Option<Vec<u8>>> {
        let data = self.digest(HASH);
        let Some((keys, random)) = &mut self.mac else { return Ok(None) };
        keys.token(&Integrity { data, signature: Some(HASH.digest(signature_value)) }, random).map(Some)
    }

    /// Enters the signature and returns the file.
    ///
    /// Fails if the reserved space is too small, or if the file needs a MAC
    /// and the signature does not contain one.
    pub fn finish(mut self, signature: &[u8]) -> Result<Vec<u8>> {
        if self.mac.is_some() {
            let data = cms::SignedData::from_der(signature).map_err(signature_error)?;
            if !data.signers().iter().any(|s| s.mac().is_some()) {
                return Err(Error::new(
                    ErrorKind::InvalidEncryption,
                    "the file requires a MAC in every revision, but the signature has none (ISO/TS 32004 6.5.2)",
                ));
            }
        }
        fill(&mut self.bytes, self.range, signature)?;
        Ok(self.bytes)
    }
}

impl PdfFile<'_> {
    /// Checks the MAC of an encrypted file (ISO/TS 32004 Annex B). `None` if
    /// the file neither has nor requires one.
    ///
    /// The MAC shows that the file was last changed by somebody who knew a
    /// password. Opening a file does not fail if it is wrong.
    #[must_use]
    pub fn verify_mac(&self) -> Option<Result<()>> {
        let code = self.trailer().get("AuthCode");
        let Some(security) = self.security() else {
            // Somebody removed the encryption.
            let message = "the file has a MAC, but is not encrypted (ISO/TS 32004 5.2.1)";
            return code.map(|_| Err(Error::new(ErrorKind::InvalidEncryption, message)));
        };
        if code.is_none() && !security.info.requires_mac {
            return None;
        }
        Some(self.check_mac(security, code))
    }

    fn check_mac(&self, security: &Security, code: Option<&Object>) -> Result<()> {
        let bad = |message: &str| Error::new(ErrorKind::InvalidEncryption, message);
        if security.info.access == Access::Locked {
            return Err(Security::locked());
        }
        let code = code
            .ok_or_else(|| bad("the MAC that the permissions require is missing"))?
            .as_dictionary()
            .ok_or_else(|| bad("AuthCode shall be a direct dictionary"))?;
        let keys = security.mac_keys().ok_or_else(|| bad("KDFSalt is missing from the encryption dictionary"))?;
        let string = |dict: &Dictionary, key: &str| match dict.get(key) {
            Some(Object::String(s)) => Ok(PdfString::as_bytes(s).to_vec()),
            _ => Err(bad(&format!("{key} of the MAC or its signature is missing"))),
        };
        let (token, range, signature) = match code.get_name("MACLocation") {
            Some(location) if *location == "Standalone" => {
                let token = string(code, "MAC")?;
                (
                    token.clone(),
                    ByteRange::parse(code.get("ByteRange").unwrap_or(&Object::Null), self.input(), &token)?,
                    None,
                )
            }
            Some(location) if *location == "AttachedToSig" => {
                let id = code.get_reference("SigObjRef").ok_or_else(|| bad("SigObjRef shall be a reference"))?;
                let dict = self.get_dictionary(id)?;
                let contents = string(&dict, "Contents")?;
                let range = dict.get("ByteRange").unwrap_or(&Object::Null);
                let range = ByteRange::parse(range, self.input(), &contents)?;
                let data = cms::SignedData::from_der(&contents).map_err(signature_error)?;
                let found = data.signers().iter().find_map(|s| Some((s.mac()?.to_vec(), s.value().to_vec())));
                let (token, value) = found.ok_or_else(|| bad("the signature does not contain the MAC"))?;
                (token, range, Some(value))
            }
            _ => return Err(bad("MACLocation shall be Standalone or AttachedToSig")),
        };
        if range.end != self.input().len() {
            return Err(bad("the MAC does not cover the whole file; it was changed afterwards"));
        }
        mac::verify(&token, &keys.file_key, &keys.salt, |hash| Integrity {
            data: range.digest(self.input(), hash),
            signature: signature.as_ref().map(|value| hash.digest(value)),
        })
        .map_err(|e| bad(&e.to_string()))
    }
}
