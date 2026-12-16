//! Certificates, revocation data, signatures, time-stamps and encrypted keys
//! in the formats
//! that ISO 32000-2 7.6.5 and 12.8 and ISO/TS 32002 and 32004 embed in PDF files.
//!
//! - [`key`]: private and public keys, signature algorithms
//! - [`mod@x509`]: X.509 certificates (RFC 5280)
//! - [`revocation`]: certificate revocation lists (RFC 5280) and OCSP
//!   responses (RFC 6960)
//! - [`chain`]: checking certificates against trust anchors
//! - [`cms`]: SignedData with CAdES attributes (RFC 5652, ETSI EN 319 122-1)
//! - [`envelope`]: EnvelopedData, encrypted for the holders of certificates
//! - [`pkcs12`]: files with keys and certificates
//! - [`tsp`]: time-stamp requests, responses and tokens (RFC 3161)
//! - [`mac`]: the MAC token of ISO/TS 32004
//!
//! The crate knows nothing about PDF and never opens a network connection:
//! it creates requests and reads responses, the application transports them.
#![forbid(unsafe_code)]

pub mod chain;
pub mod cms;
mod der;
pub mod envelope;
pub mod key;
pub mod mac;
mod names;
mod oid;
mod password;
pub mod pem;
pub mod pkcs12;
mod policy;
pub mod revocation;
pub mod time;
pub mod tsp;
pub mod x509;

pub use key::{PrivateKey, PublicKey, SignatureAlgorithm, hash_name};
pub use time::Time;
pub use x509::Certificate;

/// Why data of a public key infrastructure cannot be read or created.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The data violates its format.
    Malformed(String),
    /// The data uses a feature that is not implemented.
    Unsupported(String),
    /// A key does not fit the operation, or the password is wrong.
    Key(String),
    /// A time-stamp authority refused the request or sent a wrong answer.
    TimeStamp(String),
    /// A callback of the application failed.
    External(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(m) => write!(f, "malformed data: {m}"),
            Self::Unsupported(m) => write!(f, "not supported: {m}"),
            Self::Key(m) | Self::External(m) => f.write_str(m),
            Self::TimeStamp(m) => write!(f, "time-stamp: {m}"),
        }
    }
}

impl std::error::Error for Error {}

/// The result of this crate's functions.
pub type Result<T> = std::result::Result<T, Error>;
