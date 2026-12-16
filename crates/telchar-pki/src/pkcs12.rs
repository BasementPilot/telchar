//! Key files in the format PKCS #12 (RFC 7292), usually named `.p12` or
//! `.pfx`.

use crate::der::{self, Reader, Value};
use crate::password::{self, Use};
use crate::{Certificate, Error, PrivateKey, Result, key, oid, pem};
use telchar_crypto::equal;

/// Nesting of SafeContents in SafeContents.
const MAX_DEPTH: usize = 8;

/// The private keys and certificates of a file.
///
/// Read are files with a password, encrypted with the schemes of PKCS #12
/// (triple DES, RC2, RC4) or PKCS #5 (AES, triple DES). Files that a public
/// key protects are not supported.
#[derive(Debug, Clone, Default)]
pub struct KeyStore {
    keys: Vec<PrivateKey>,
    certificates: Vec<Certificate>,
}

impl KeyStore {
    /// Reads a file with private keys and certificates, either in PEM or in
    /// PKCS #12.
    pub fn from_file(bytes: &[u8], password: &str) -> Result<Self> {
        let pem = std::str::from_utf8(bytes).ok().filter(|text| text.contains("-----BEGIN "));
        let Some(text) = pem else { return Self::from_der(bytes, password) };
        let mut out = Self::default();
        for (label, block) in pem::decode(text)? {
            if label == "CERTIFICATE" {
                out.certificates.push(Certificate::from_der(&block)?);
            } else {
                out.keys.extend(PrivateKey::from_block(&label, &block, password)?);
            }
        }
        Ok(out)
    }

    /// Reads a PKCS #12 file and checks its integrity with `password`.
    pub fn from_der(bytes: &[u8], password: &str) -> Result<Self> {
        let (bytes, _) = der::from_ber(bytes)?;
        let mut file = der::open(&bytes)?;
        if file.small()? != 3 {
            return Err(Error::Unsupported("version of a PKCS #12 file".into()));
        }
        let mut content = file.sequence()?;
        if content.oid()? != oid::DATA {
            return Err(Error::Unsupported("PKCS #12 files protected with a public key".into()));
        }
        let content = content.expect(der::context(0))?.reader().octets()?;
        if let Some(mac) = file.optional(der::SEQUENCE)? {
            check_mac(&mac, content, password)?;
        }
        let mut out = Self::default();
        let (content, _) = der::from_ber(content)?;
        for info in der::open(&content)?.values()? {
            let mut reader = info.reader();
            let name = reader.oid()?;
            let mut inner = reader.expect(der::context(0))?.reader();
            let safe = match name.as_str() {
                oid::DATA => inner.octets()?.to_vec(),
                oid::ENCRYPTED_DATA => {
                    let mut fields = inner.sequence()?;
                    fields.small()?;
                    let mut encrypted = fields.sequence()?;
                    encrypted.expect(der::OID)?;
                    let algorithm = encrypted.expect(der::SEQUENCE)?;
                    let data = der::implicit_octets(&encrypted.next()?, 0)?;
                    password::decrypt(&algorithm, &data, password)?
                }
                _ => return Err(Error::Unsupported(format!("content {name} of a PKCS #12 file"))),
            };
            let (safe, _) = der::from_ber(&safe)?;
            out.read(der::open(&safe)?, password, MAX_DEPTH)?;
        }
        Ok(out)
    }

    /// SafeContents: a sequence of bags.
    fn read(&mut self, bags: Reader<'_>, password: &str, depth: usize) -> Result<()> {
        let too_deep = || Error::Malformed("PKCS #12 bags are nested too deeply".into());
        let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
        for bag in bags.values()? {
            let mut reader = bag.reader();
            let name = reader.oid()?;
            let value = reader.expect(der::context(0))?.reader().next()?;
            match name.as_str() {
                oid::KEY_BAG => self.keys.push(PrivateKey::from_pkcs8(value.encoded)?),
                oid::SHROUDED_KEY_BAG => {
                    self.keys.push(PrivateKey::from_pkcs8(&key::decrypt(value.encoded, password)?)?);
                }
                oid::CERTIFICATE_BAG => {
                    let mut fields = value.reader();
                    if fields.oid()? == oid::X509_CERTIFICATE {
                        let certificate = fields.expect(der::context(0))?.reader().octets()?;
                        // One that cannot be read matters only if it is needed.
                        self.certificates.extend(Certificate::from_der(certificate).ok());
                    }
                }
                oid::SAFE_CONTENTS_BAG => self.read(value.reader(), password, depth)?,
                // Revocation lists and secrets.
                _ => {}
            }
        }
        Ok(())
    }

    /// All private keys.
    #[must_use]
    pub fn keys(&self) -> &[PrivateKey] {
        &self.keys
    }

    /// All certificates.
    #[must_use]
    pub fn certificates(&self) -> &[Certificate] {
        &self.certificates
    }

    /// The first private key that one of the certificates belongs to, this
    /// certificate, and the other certificates.
    pub fn identity(&self) -> Result<(PrivateKey, Certificate, Vec<Certificate>)> {
        for key in &self.keys {
            let public = key.public_key()?;
            let own = self.certificates.iter().position(|c| c.public_key().is_ok_and(|k| *k == public));
            if let Some(own) = own {
                let mut others = self.certificates.clone();
                return Ok((key.clone(), others.remove(own), others));
            }
        }
        Err(Error::Key("the file contains no private key with its certificate".into()))
    }
}

/// MacData (RFC 7292 4, 5.1).
fn check_mac(mac: &Value<'_>, content: &[u8], password: &str) -> Result<()> {
    let mut reader = mac.reader();
    let mut info = reader.sequence()?;
    let algorithm = info.expect(der::SEQUENCE)?;
    if algorithm.reader().oid()? == oid::PBMAC1 {
        return Err(Error::Unsupported("PKCS #12 files with PBMAC1".into()));
    }
    let hash = key::parse_hash(&algorithm)?;
    let (expected, salt) = (info.octets()?, reader.octets()?);
    let count = if reader.is_empty() { 1 } else { password::iterations(&mut reader)? };
    let matches = |password: &Vec<u8>| {
        let key = password::derive(hash, password, (salt, count), Use::Mac, hash.size());
        equal(&hash.hmac(&key, &[content]), expected)
    };
    if password::wide(password).iter().any(matches) {
        Ok(())
    } else {
        Err(Error::Key("wrong password for the key file, or the file is damaged".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cms::{KeySigner, Signer};
    use crate::x509::tests::{certificate, fixture};
    use telchar_crypto::Random;

    /// Files of OpenSSL with different encryption, and one of the package
    /// cryptography.
    #[test]
    fn files_of_others() {
        let cases = [
            ("modern", "p256", "geheim"),
            ("des", "rsa", "geheim"),
            ("rc2", "rsa", "geheim"),
            ("rc4", "p256", "geheim"),
            ("no-password", "p256", ""),
            ("no-mac", "p256", "geheim"),
            ("sha512", "p384", "geh\u{e4}im"),
            ("cryptography", "ed25519", "geheim"),
        ];
        for (file, name, password) in cases {
            let bytes = fixture(&format!("{file}.p12"));
            let store = KeyStore::from_der(&bytes, password).unwrap_or_else(|e| panic!("{file}: {e}"));
            let (key, own, others) = store.identity().unwrap();
            assert_eq!(own, certificate(name), "{file}");
            assert_eq!(others, [certificate("ca")], "{file}");
            assert_eq!(&key.public_key().unwrap(), own.public_key().unwrap());
            assert!(matches!(KeyStore::from_der(&bytes, "wrong"), Err(Error::Key(_))), "{file}");
            let signer = KeySigner::from_pkcs12(&bytes, password, Random::from_seed(b"x")).unwrap();
            assert_eq!(signer.certificate(), &own);
            assert_eq!(signer.chain(), others);
        }
    }

    #[test]
    fn pem_files() {
        let text = [fixture("ca.pem"), fixture("p256.pem"), fixture("p256-encrypted.key")].concat();
        let (_, own, others) = KeyStore::from_file(&text, "secret").unwrap().identity().unwrap();
        assert_eq!((own, others), (certificate("p256"), vec![certificate("ca")]));
        assert!(matches!(KeyStore::from_file(&text, "wrong"), Err(Error::Key(_))));
        assert_eq!(KeyStore::from_file(&fixture("modern.p12"), "geheim").unwrap().keys().len(), 1);
    }

    #[test]
    fn unsuitable_files() {
        let store = KeyStore::from_der(&fixture("only-certificates.p12"), "geheim").unwrap();
        assert!(store.keys().is_empty() && store.certificates().len() == 1);
        assert!(matches!(store.identity(), Err(Error::Key(_))));
        assert!(KeyStore::from_der(b"nothing", "").is_err());
        let bytes = fixture("modern.p12");
        for length in (0..bytes.len()).step_by(7) {
            assert!(KeyStore::from_der(&bytes[..length], "geheim").is_err());
        }
        let bytes = fixture("no-mac.p12");
        for i in 0..80 {
            let mut bad = bytes.clone();
            bad[i] ^= 0x11;
            let _ = KeyStore::from_der(&bad, "geheim");
        }
    }
}
