# ADR 0029: Encryption for recipients, rules for signatures, and what may change

Date: 2026-12-16. Status: accepted. Extends ADR 0006, 0007 and 0016. The lists "Not implemented" of ADR 0006 and 0007 are
settled by this one, except for usage rights signatures, which are deprecated.

## Public-key security handlers (7.6.5)

**New files use `adbe.pkcs7.s5` with AES-256 only.** The deprecated forms `s3` and `s4`, RC4 and AES-128 are read and
updated. One CMS object is written for each set of permissions. `RecipientRights` is either the owner or a set of
permissions, because bit 2 decides between the two. The reserved bits are 1, as erratum 475 demands.

**The recipient is a trait,** like `Signer`: the key can stay in a smart card. RSA (PKCS #1 and OAEP) and elliptic curves
are supported. A wrong padding of an RSA key is not reported as such, so that nobody can use the difference.

**The first matching CMS object counts.** A file can have several for one certificate with different permissions. The
standard does not order them; other programs take the first one too.

**DES, Triple DES, RC2 and RC4 are for reading only.** Old PKCS #12 files and old envelopes use them.

**The payload of a wrapper document is opened as far as its encryption dictionary** (7.6.7). Telchar refuses a payload
without encryption, or with another security handler than `Subtype` names, and reports both when reading.

## Seed values (12.7.5.5)

**`Seed<T>` is a value and whether it is required.** The standard spreads this over flags in `Ff`.

**Signing refuses what a required seed value forbids,** before anything is written, and names every point that is not met.
Nothing is chosen silently, with one exception: without a format in the options, the first one that the field prefers and
Telchar supports is used. Suggestions do not stop anybody.

**Verification reports violations in `check`, not as an invalid signature.** Seed values are instructions to the signing
program. A signature that ignores them is still a signature, and only the signed revision counts for the comparison.

- `DigestMethod` counts for RSA only (Table 237). RIPEMD160 is not implemented: a field that permits nothing else cannot be
  signed with RSA. Strings instead of names are accepted and reported, because pyHanko writes them.
- `AppearanceFilter` names an appearance that only the signing program knows. It can be obeyed, not verified.
- `URL` and the server for time-stamps are data. Telchar does not access a network.

## Entries of signatures (12.8)

**`Changes` is counted, not given.** The three numbers come from the same comparison that judges changes after signing.

**A certification always says what could deceive** (12.8.7). `Legal` is written when the document contains something that
Table 264 counts, or the caller gives an attestation. The check compares the numbers with the certified revision and
reports lower ones. Higher ones are no deception.

**`Prop_Build` has the name and version of the program only.** The rest of Adobe's specification describes Acrobat.

**Validation data can be time-stamped.** `TU` is always written; `add_stamped_validation_data` writes `TS` too.
`validation_records` returns `stamped` only if the time-stamp belongs to the signature.

**A withdrawn time-stamp authority.** If the certificate was revoked after the time-stamp for a reason that does not affect
the key (superseded, ceased operation and so on), the time-stamp stays good (12.8.3.4.7). Any other reason, or none, makes it
worthless, whatever the dates say.

## Certificates

**Delta and indirect lists, name and policy constraints follow RFC 5280.** Certificates with other critical extensions, and
names of kinds that Telchar cannot compare with a constraint, are still not trusted.

**BER is converted to DER before it is read,** with a limit of nesting. Only the parts that a signature covers keep their
bytes.

## What may change after signing

**Pages from templates** are permitted with `P` 2 and 3 (Table 257). A new page counts as such only if it is a copy of a
template that the signed revision names. Anything else on it is a forbidden change.

**The structure tree may grow with what is permitted elsewhere.** A new annotation or signature field may bring an
element `Annot`, `Link` or `Form` that contains nothing but this object, and takes it along when it is removed. All other
changes of the tree are forbidden, since they change what a screen reader says. With this rule, `add_tagged` works in
signed documents.

**Still forbidden, although harmless cases exist** (until ADR 0030, which permits the fields)**:** new form fields on an instantiated page, and a template laid over an
existing page. `instantiate_template` refuses templates with form fields, and documents with document parts, until M36.

## Checked without Telchar

pyHanko decrypts the files for recipients, and Telchar those of pyHanko in all forms. OpenSSL makes the PKCS #12 files,
revocation lists and envelopes, and agrees on name and policy constraints. `tools/verify_signing_rules.py` lets pyHanko read
the seed values of Telchar and judge the signature; pyHanko signs with and against seed values, and Telchar has to notice.
4,500 damaged signed documents and 60,000 damaged CMS objects, lists and key files were read without a panic; a part of the documents
was signed again. Not tested: Acrobat Reader, which was not available. No second program here compares `Legal` or `Changes` with the
document, so their meaning rests on the text of the standard and Telchar's own tests. As in ADR 0006 and 0007, the
cryptographic code is tested, not audited.
