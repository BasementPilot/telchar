//! Time-stamps (RFC 3161).

use crate::chain::{Problem, Purpose, Store, Validation};
use crate::cms::{Invalid, Signature, SignedData, Signer, SignerInfo};
use crate::der::{self, Reader};
use crate::revocation::Status;
use crate::{Certificate, Error, Result, Time, key, oid};
use telchar_crypto::{Hash, Random};

/// affiliationChanged, superseded, cessationOfOperation, privilegeWithdrawn
/// (RFC 5280 5.3.1).
const HARMLESS_REASONS: [u8; 4] = [3, 4, 5, 9];

/// A service that issues time-stamps.
///
/// The library does not access networks. An application usually sends the
/// request as `application/timestamp-query` in an HTTP POST and returns the
/// body of the answer; a closure of this type is enough.
pub trait TimestampAuthority {
    /// Answers a TimeStampReq with a TimeStampResp, both in DER.
    fn respond(&mut self, request: &[u8]) -> Result<Vec<u8>>;
}

impl<F: FnMut(&[u8]) -> Result<Vec<u8>>> TimestampAuthority for F {
    fn respond(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        self(request)
    }
}

/// `SEQUENCE { hashAlgorithm, hashedMessage }`
fn imprint(hash: Hash, digest: &[u8]) -> Vec<u8> {
    der::sequence(&[&key::encode_hash(hash), &der::octets(digest)])
}

/// A request for a time-stamp of data with this digest, including the
/// certificate of the authority in the answer.
#[must_use]
pub fn request(hash: Hash, digest: &[u8], nonce: [u8; 8]) -> Vec<u8> {
    let yes = [der::BOOLEAN, 1, 0xff];
    der::sequence(&[&der::small(1), &imprint(hash, digest), &der::unsigned(&nonce), &yes])
}

/// Obtains a time-stamp token for data with this digest and checks that the
/// answer fits. Whether the authority is trusted is not checked.
pub fn obtain(
    authority: &mut dyn TimestampAuthority,
    hash: Hash,
    digest: &[u8],
    random: &mut Random,
) -> Result<Vec<u8>> {
    let nonce = random.bytes::<8>();
    let answer = authority.respond(&request(hash, digest, nonce))?;
    let mut reader = der::open(&answer)?;
    let mut status = reader.sequence()?;
    let code = status.small()?;
    // 0 granted, 1 granted with modifications
    if code > 1 {
        let text = status.optional(der::SEQUENCE)?.map(|v| v.reader().values()).transpose()?.unwrap_or_default();
        let text: Vec<_> = text.iter().map(|v| String::from_utf8_lossy(v.content)).collect();
        return Err(Error::TimeStamp(format!("refused with status {code} {}", text.join("; "))));
    }
    let token = reader.expect(der::SEQUENCE)?.encoded;
    let parsed = Token::from_der(token)?;
    let wrong = |what: &str| Err(Error::TimeStamp(format!("the answer has another {what}")));
    if parsed.hash != hash || parsed.digest != digest {
        return wrong("digest than the request");
    }
    if parsed.nonce.as_deref() != Some(der::single(&der::unsigned(&nonce))?.content) {
        return wrong("nonce than the request");
    }
    parsed.verify_signature().map_err(|e| Error::TimeStamp(e.to_string()))?;
    Ok(token.to_vec())
}

/// A time-stamp token.
#[derive(Debug, Clone)]
pub struct Token {
    data: SignedData,
    policy: String,
    hash: Hash,
    digest: Vec<u8>,
    serial: Vec<u8>,
    time: Time,
    nonce: Option<Vec<u8>>,
}

impl Token {
    /// Reads a TimeStampToken in DER; data after it is ignored.
    pub fn from_der(bytes: &[u8]) -> Result<Self> {
        let data = SignedData::from_der(bytes)?;
        let (oid::TST_INFO, Some(content)) = (data.content_type(), data.content()) else {
            return Err(Error::Malformed("the signed data is no time-stamp".into()));
        };
        let mut info = der::open(content)?;
        info.small()?;
        let policy = info.oid()?;
        let mut imprint = info.sequence()?;
        let hash = key::parse_hash(&imprint.expect(der::SEQUENCE)?)?;
        let digest = imprint.octets()?.to_vec();
        let serial = info.integer()?.to_vec();
        let time = Time::parse(&info.expect(der::GENERALIZED_TIME)?)?;
        // Accuracy and ordering do not matter here.
        info.optional(der::SEQUENCE)?;
        info.optional(der::BOOLEAN)?;
        let nonce = info.optional(der::INTEGER)?.map(|v| v.content.to_vec());
        Ok(Self { policy, hash, digest, serial, time, nonce, data })
    }

    /// The time at which the data existed.
    #[must_use]
    pub fn time(&self) -> Time {
        self.time
    }

    /// The hash function of the covered digest.
    #[must_use]
    pub fn hash(&self) -> Hash {
        self.hash
    }

    /// The policy of the authority.
    #[must_use]
    pub fn policy(&self) -> &str {
        &self.policy
    }

    /// The serial number, a big-endian number.
    #[must_use]
    pub fn serial(&self) -> &[u8] {
        &self.serial
    }

    /// The signature with its certificates.
    #[must_use]
    pub fn signed_data(&self) -> &SignedData {
        &self.data
    }

    /// Whether the time-stamp is for data with this digest.
    #[must_use]
    pub fn covers(&self, digest: &[u8]) -> bool {
        self.digest == digest
    }

    fn signer(&self) -> std::result::Result<&SignerInfo, Invalid> {
        // RFC 3161 2.4.2
        match self.data.signers() {
            [signer] => Ok(signer),
            _ => Err(Invalid::Unsupported("time-stamps without exactly one signer".into())),
        }
    }

    /// The certificate of the authority, if embedded.
    #[must_use]
    pub fn certificate(&self) -> Option<&Certificate> {
        self.signer().ok()?.certificate(self.data.certificates())
    }

    /// Checks the signature of the authority with the embedded certificate.
    pub fn verify_signature(&self) -> std::result::Result<(), Invalid> {
        self.verify_with(self.data.certificates())
    }

    fn verify_with(&self, certificates: &[Certificate]) -> std::result::Result<(), Invalid> {
        let signer = self.signer()?;
        let certificate = signer
            .certificate(certificates)
            .ok_or(Invalid::Unsupported("the authority's certificate is missing".into()))?;
        // The content exists, see from_der.
        let digest = signer.hash().digest(self.data.content().unwrap_or_default());
        if signer.names_certificate(certificate).is_none() {
            return Err(Invalid::MissingAttribute("signing-certificate"));
        }
        signer.verify(certificate, oid::TST_INFO, &digest)
    }

    /// Checks the signature and, with the data in `store`, the certificate
    /// of the authority at the time `at`: now, or that of a later time-stamp
    /// that covers this one.
    pub fn verify(&self, store: &Store, at: Time) -> std::result::Result<Validation, Invalid> {
        let mut store = store.clone();
        store.certificates.extend_from_slice(self.data.certificates());
        store.lists.extend(self.data.lists());
        store.responses.extend(self.data.responses());
        self.verify_with(&store.certificates)?;
        let certificate = self.signer()?.certificate(&store.certificates);
        let certificate = certificate.ok_or(Invalid::Unsupported("the authority's certificate is missing".into()))?;
        let mut validation = store.validate(certificate, Purpose::TimeStamping, at);
        // The time stays reliable if the certificate was revoked afterwards
        // for a reason that does not concern its key (ISO 32000-2
        // 12.8.3.4.6).
        let issuer = validation.chain.get(1);
        if let Some(Status::Revoked(when, Some(reason))) = issuer.and_then(|i| store.status(certificate, i, at))
            && HARMLESS_REASONS.contains(&reason)
            && when > self.time
        {
            let problem = Problem::Revoked(certificate.common_name(), when);
            if let Some(at) = validation.problems.iter().position(|p| *p == problem) {
                validation.problems.remove(at);
            }
        }
        Ok(validation)
    }
}

/// An authority that signs time-stamps with a key of the application.
///
/// The certificate needs a critical extended key usage extension for
/// time-stamping. Note that a time-stamp proves as much as readers trust
/// this certificate and clock.
pub struct LocalAuthority<S> {
    signer: S,
    policy: String,
    serial: u64,
    clock: Box<dyn FnMut() -> Time>,
}

impl<S: std::fmt::Debug> std::fmt::Debug for LocalAuthority<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalAuthority")
            .field("signer", &self.signer)
            .field("serial", &self.serial)
            .finish_non_exhaustive()
    }
}

impl<S: Signer> LocalAuthority<S> {
    /// An authority with a policy identifier in dotted notation, the serial
    /// number of its next time-stamp, which must never repeat, and a clock.
    pub fn new(signer: S, policy: &str, first_serial: u64, clock: impl FnMut() -> Time + 'static) -> Result<Self> {
        let valid = der::single(&der::oid(policy))?.oid()? == policy;
        if !valid {
            return Err(Error::Malformed(format!("{policy} is no object identifier")));
        }
        Ok(Self { signer, policy: policy.into(), serial: first_serial, clock: Box::new(clock) })
    }
}

impl<S: Signer> TimestampAuthority for LocalAuthority<S> {
    fn respond(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        let mut fields: Reader<'_> = der::open(request)?;
        fields.small()?;
        let imprint = fields.expect(der::SEQUENCE)?;
        let mut inner = imprint.reader();
        let hash = key::parse_hash(&inner.expect(der::SEQUENCE)?)?;
        if inner.octets()?.len() != hash.size() {
            return Err(Error::TimeStamp("the digest has the wrong length".into()));
        }
        let requested = fields.optional(der::OID)?.map(|v| v.oid()).transpose()?;
        if requested.is_some_and(|policy| policy != self.policy) {
            return Err(Error::TimeStamp("the requested policy is not available".into()));
        }
        let nonce = fields.optional(der::INTEGER)?.map(|v| v.encoded).unwrap_or_default();
        let info = der::sequence(&[
            &der::small(1),
            &der::oid(&self.policy),
            imprint.encoded,
            &der::small(self.serial),
            &(self.clock)().encode_generalized(),
            nonce,
        ]);
        self.serial += 1;
        let token = Signature::encapsulated(&mut self.signer, oid::TST_INFO, info)?.encode();
        Ok(der::sequence(&[&der::sequence(&[&der::small(0)]), &token]))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cms::KeySigner;
    use crate::cms::tests::signer;
    use crate::revocation::RevocationList;
    use crate::x509::tests::{certificate, fixture};

    pub(crate) const NOW: Time = Time(1_780_000_000);

    fn authority() -> LocalAuthority<KeySigner> {
        LocalAuthority::new(signer("tsa"), "1.2.3.4", 7, || NOW).unwrap()
    }

    fn store() -> Store {
        Store { trusted: vec![certificate("root")], ..Store::default() }
    }

    #[test]
    fn token_of_openssl() {
        let mut reader = der::single(&fixture("openssl.tsr")).unwrap().encoded.to_vec();
        let mut answer = |_: &[u8]| Ok(std::mem::take(&mut reader));
        let digest = Hash::Sha256.digest(&fixture("content.txt"));
        // The nonce is that of the recorded request.
        let mut random = Random::from_seed(b"x");
        assert!(
            matches!(obtain(&mut answer, Hash::Sha256, &digest, &mut random), Err(Error::TimeStamp(m)) if m.contains("nonce"))
        );
        let answer = fixture("openssl.tsr");
        let mut fields = der::open(&answer).unwrap();
        fields.next().unwrap();
        let token = Token::from_der(fields.rest()).unwrap();
        assert!(token.covers(&digest) && token.hash() == Hash::Sha256);
        assert_eq!(token.policy(), "1.2.3.4.1");
        assert!(token.verify(&store(), NOW).unwrap().is_trusted());
        let untrusted = token.verify(&Store::default(), NOW).unwrap();
        assert!(!untrusted.is_trusted());
    }

    /// ISO 32000-2 12.8.3.4.8: the reason matters if the certificate of the
    /// authority was revoked after it issued the time-stamp.
    #[test]
    fn revoked_authorities() {
        let token = |time| {
            let digest = Hash::Sha256.digest(b"data");
            let mut authority = LocalAuthority::new(signer("tsa"), "1.2.3.4", 7, move || time).unwrap();
            let token = obtain(&mut authority, Hash::Sha256, &digest, &mut Random::from_seed(b"tsp")).unwrap();
            Token::from_der(&token).unwrap()
        };
        let later = Time::from_utc([2026, 9, 1, 0, 0, 0]).unwrap();
        let after = Time::from_utc([2026, 7, 20, 0, 0, 0]).unwrap();
        for (list, time, trusted) in [
            ("tsa-superseded", NOW, true),
            ("tsa-superseded", after, false),
            ("tsa-stolen", NOW, false),
            ("tsa-revoked", NOW, false),
        ] {
            let mut store = store();
            store.lists.push(RevocationList::from_der(&fixture(&format!("{list}.crl"))).unwrap());
            let validation = token(time).verify(&store, later).unwrap();
            assert_eq!(validation.is_trusted(), trusted, "{list}: {:?}", validation.problems);
        }
    }

    #[test]
    fn own_tokens() {
        let mut random = Random::from_seed(b"tsp");
        let mut authority = authority();
        for hash in [Hash::Sha256, Hash::Sha512, Hash::Sha3_256] {
            let digest = hash.digest(b"data");
            let token = Token::from_der(&obtain(&mut authority, hash, &digest, &mut random).unwrap()).unwrap();
            assert_eq!((token.time(), token.hash()), (NOW, hash));
            assert!(token.covers(&digest) && !token.covers(&hash.digest(b"other")));
            assert!(token.verify(&store(), NOW).unwrap().is_trusted());
        }
        assert_eq!(authority.serial, 10);
    }

    #[test]
    fn wrong_answers() {
        let digest = Hash::Sha256.digest(b"data");
        let mut random = Random::from_seed(b"tsp");
        let mut ask = |authority: &mut dyn TimestampAuthority| obtain(authority, Hash::Sha256, &digest, &mut random);
        let mut inner = authority();
        // An answer to another request.
        let mut wrong = |_: &[u8]| inner.respond(&request(Hash::Sha256, &[1; 32], [1; 8]));
        assert!(matches!(ask(&mut wrong), Err(Error::TimeStamp(_))));
        let mut refusal = |_: &[u8]| {
            let text = der::sequence(&[&der::encode(0x0c, &[b"no service"])]);
            Ok(der::sequence(&[&der::sequence(&[&der::small(2), &text])]))
        };
        assert_eq!(ask(&mut refusal), Err(Error::TimeStamp("refused with status 2 no service".into())));
        let mut offline = |_: &[u8]| Err(Error::External("offline".into()));
        assert_eq!(ask(&mut offline), Err(Error::External("offline".into())));
        // The certificate of the signer does not allow time-stamps.
        let mut other = LocalAuthority::new(signer("p256"), "1.2.3.4", 1, || NOW).unwrap();
        let token = Token::from_der(&ask(&mut other).unwrap()).unwrap();
        assert!(!token.verify(&store(), NOW).unwrap().is_trusted());
        assert!(LocalAuthority::new(signer("tsa"), "policy", 1, || NOW).is_err());
    }
}
