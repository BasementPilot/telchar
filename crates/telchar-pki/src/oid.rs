//! Object identifiers.

pub(crate) const SHA1: &str = "1.3.14.3.2.26";
pub(crate) const SHA256: &str = "2.16.840.1.101.3.4.2.1";
pub(crate) const SHA384: &str = "2.16.840.1.101.3.4.2.2";
pub(crate) const SHA512: &str = "2.16.840.1.101.3.4.2.3";
pub(crate) const SHA3_256: &str = "2.16.840.1.101.3.4.2.8";
pub(crate) const SHA3_384: &str = "2.16.840.1.101.3.4.2.9";
pub(crate) const SHA3_512: &str = "2.16.840.1.101.3.4.2.10";
pub(crate) const SHAKE256: &str = "2.16.840.1.101.3.4.2.12";

pub(crate) const RSA: &str = "1.2.840.113549.1.1.1";
pub(crate) const RSA_SHA1: &str = "1.2.840.113549.1.1.5";
pub(crate) const MGF1: &str = "1.2.840.113549.1.1.8";
pub(crate) const RSA_PSS: &str = "1.2.840.113549.1.1.10";
pub(crate) const RSA_SHA256: &str = "1.2.840.113549.1.1.11";
pub(crate) const RSA_SHA384: &str = "1.2.840.113549.1.1.12";
pub(crate) const RSA_SHA512: &str = "1.2.840.113549.1.1.13";
pub(crate) const RSA_SHA3_256: &str = "2.16.840.1.101.3.4.3.14";
pub(crate) const RSA_SHA3_384: &str = "2.16.840.1.101.3.4.3.15";
pub(crate) const RSA_SHA3_512: &str = "2.16.840.1.101.3.4.3.16";

pub(crate) const EC_PUBLIC_KEY: &str = "1.2.840.10045.2.1";
pub(crate) const ECDSA_SHA1: &str = "1.2.840.10045.4.1";
pub(crate) const ECDSA_SHA256: &str = "1.2.840.10045.4.3.2";
pub(crate) const ECDSA_SHA384: &str = "1.2.840.10045.4.3.3";
pub(crate) const ECDSA_SHA512: &str = "1.2.840.10045.4.3.4";
pub(crate) const ECDSA_SHA3_256: &str = "2.16.840.1.101.3.4.3.10";
pub(crate) const ECDSA_SHA3_384: &str = "2.16.840.1.101.3.4.3.11";
pub(crate) const ECDSA_SHA3_512: &str = "2.16.840.1.101.3.4.3.12";
pub(crate) const P256: &str = "1.2.840.10045.3.1.7";
pub(crate) const P384: &str = "1.3.132.0.34";
pub(crate) const P521: &str = "1.3.132.0.35";
pub(crate) const BRAINPOOL_P256: &str = "1.3.36.3.3.2.8.1.1.7";
pub(crate) const BRAINPOOL_P384: &str = "1.3.36.3.3.2.8.1.1.11";
pub(crate) const BRAINPOOL_P512: &str = "1.3.36.3.3.2.8.1.1.13";
pub(crate) const ED25519: &str = "1.3.101.112";
pub(crate) const ED448: &str = "1.3.101.113";

pub(crate) const PBKDF2: &str = "1.2.840.113549.1.5.12";
pub(crate) const PBES2: &str = "1.2.840.113549.1.5.13";
pub(crate) const HMAC_SHA1: &str = "1.2.840.113549.2.7";
pub(crate) const HMAC_SHA256: &str = "1.2.840.113549.2.9";
pub(crate) const HMAC_SHA384: &str = "1.2.840.113549.2.10";
pub(crate) const HMAC_SHA512: &str = "1.2.840.113549.2.11";
pub(crate) const AES128_CBC: &str = "2.16.840.1.101.3.4.1.2";
pub(crate) const AES256_CBC: &str = "2.16.840.1.101.3.4.1.42";
pub(crate) const AES256_WRAP: &str = "2.16.840.1.101.3.4.1.45";

pub(crate) const SUBJECT_KEY_ID: &str = "2.5.29.14";
pub(crate) const KEY_USAGE: &str = "2.5.29.15";
pub(crate) const SUBJECT_ALT_NAME: &str = "2.5.29.17";
pub(crate) const BASIC_CONSTRAINTS: &str = "2.5.29.19";
pub(crate) const CRL_REASON: &str = "2.5.29.21";
pub(crate) const ISSUING_DISTRIBUTION_POINT: &str = "2.5.29.28";
pub(crate) const CRL_DISTRIBUTION_POINTS: &str = "2.5.29.31";
pub(crate) const CERTIFICATE_POLICIES: &str = "2.5.29.32";
pub(crate) const AUTHORITY_KEY_ID: &str = "2.5.29.35";
pub(crate) const EXTENDED_KEY_USAGE: &str = "2.5.29.37";
pub(crate) const AUTHORITY_INFO_ACCESS: &str = "1.3.6.1.5.5.7.1.1";
pub(crate) const QC_STATEMENTS: &str = "1.3.6.1.5.5.7.1.3";
pub(crate) const TIME_STAMPING: &str = "1.3.6.1.5.5.7.3.8";
pub(crate) const OCSP_SIGNING: &str = "1.3.6.1.5.5.7.3.9";
pub(crate) const OCSP: &str = "1.3.6.1.5.5.7.48.1";
pub(crate) const CA_ISSUERS: &str = "1.3.6.1.5.5.7.48.2";
pub(crate) const OCSP_BASIC: &str = "1.3.6.1.5.5.7.48.1.1";

pub(crate) const DATA: &str = "1.2.840.113549.1.7.1";
pub(crate) const SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
pub(crate) const CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
pub(crate) const MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
pub(crate) const SIGNING_TIME: &str = "1.2.840.113549.1.9.5";
pub(crate) const ALGORITHM_PROTECTION: &str = "1.2.840.113549.1.9.52";
pub(crate) const AUTHENTICATED_DATA: &str = "1.2.840.113549.1.9.16.1.2";
pub(crate) const TST_INFO: &str = "1.2.840.113549.1.9.16.1.4";
pub(crate) const SIGNING_CERTIFICATE: &str = "1.2.840.113549.1.9.16.2.12";
pub(crate) const SIGNATURE_TIME_STAMP: &str = "1.2.840.113549.1.9.16.2.14";
pub(crate) const SIGNING_CERTIFICATE_V2: &str = "1.2.840.113549.1.9.16.2.47";
pub(crate) const REVOCATION_INFO_ARCHIVAL: &str = "1.2.840.113583.1.1.8";

pub(crate) const MAC_INTEGRITY_INFO: &str = "1.0.32004.1.0";
pub(crate) const MAC_KDF: &str = "1.0.32004.1.1";
pub(crate) const MAC_DATA: &str = "1.0.32004.1.2";
