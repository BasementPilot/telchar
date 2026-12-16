# ADR 0007: Digital signatures and integrity protection

Date: 2026-12-15. Status: accepted.

**A crate of its own.** `telchar-pki` contains ASN.1, X.509, revocation data,
CMS, time-stamps and the MAC token of ISO/TS 32004. It knows nothing about
PDF. `telchar-crypto` gained the arithmetic: SHA-3, SHAKE256, RSA, ECDSA with
NIST and Brainpool curves, Ed25519 and Ed448.

**Own signature code, with its limits stated.** Rule 1 allows no dependencies.
The code is tested with vectors of OpenSSL and the `cryptography` package, and
the results are checked by both, but it has not been audited. RSA is blinded
and checked before a signature leaves the library; ECDSA nonces are
deterministic (RFC 6979); multiplications with secret scalars perform the same
operations for every scalar. The compiler gives no guarantee that this becomes
constant time, and keys are not wiped from memory. For valuable keys
applications implement the trait `Signer`, so that the key stays in a smart
card, security module or signing service.

**No network access.** Telchar creates time-stamp and OCSP requests and reads
the responses; the application transports them (`TimestampAuthority`) and
supplies revocation data (`Store`).

**Signing is always an incremental update.** Nothing that was signed before is
touched. The default format is `ETSI.CAdES.detached`; `adbe.pkcs7.detached` is
available for older readers. The deprecated formats are only read.

**Three answers instead of one.** A `SignatureReport` separates whether the
signature is valid (bytes unchanged, only permitted changes later) from whether
the signer is trusted, and reports unknown revocation status without deciding
what it means. The application names the trusted certificates; there is no
built-in list.

**ByteRange is strict.** It has to start at 0 and leave out exactly the value
of `Contents`. Other ranges would allow changes that nobody notices.

**Changes after signing are forbidden unless a rule permits them.** The signed
revision and the current one are compared object by object from the catalog.
Always permitted are the document security store, document time-stamps and
extension declarations. With `P` 2, these are permitted too: new values and
appearances of fields, signatures in existing or new fields, additional form
resources, and metadata, which programs update on every save. With `P` 3 or
without certification, annotations that are no form fields are added to the
list. Unknown kinds of changes are reported as forbidden. This can reject
harmless updates of other programs; that is the safe direction. ADR 0029 adds
pages from templates and parts of the structure tree to the list.

**The time of a check.** Certificates are checked for the earliest time that
a trusted time-stamp proves, from the last document time-stamp backwards. The
time that the signer claims is only displayed.

**Old algorithms are reported, not refused.** Signatures with SHA-1 or RSA keys
from 1024 bits can be verified, because old documents use them. Applications
see `SignatureReport::algorithm` and decide. New signatures never use SHA-1.

**Not implemented at the time** (see ADR 0029)**:** BER with indefinite lengths, delta and indirect CRLs, name
and policy constraints (certificates with these critical extensions are not
trusted), PKCS #12, binding seed values (signing raises `Unsupported`), usage
rights signatures (deprecated), legal attestations (12.8.7), signature fields
in documents that `DocumentBuilder` tags.
