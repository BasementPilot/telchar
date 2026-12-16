"""Generates certificates for encryption, key files, encrypted messages,
special revocation lists and certificates with constraints for tests.

Development tool, not part of the build. Uses the `cryptography` package and
the OpenSSL command line with its legacy provider, and the keys that
tools/make_pki_fixtures.py made. All keys are for tests only and worthless.

Run from the repository root: python -I tools/make_security_fixtures.py
"""
import datetime
import os
import subprocess

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.serialization import pkcs12
from cryptography.x509.oid import ObjectIdentifier

OUT = "tests/fixtures/pki/"
PEM, DER = serialization.Encoding.PEM, serialization.Encoding.DER
SHA256 = hashes.SHA256()


def date(year, month=1, day=1):
    return datetime.datetime(year, month, day)


def write(name, data):
    data = data.replace(b"\r\n", b"\n") if name.endswith((".key", ".pem")) else data
    with open(OUT + name, "wb") as f:
        f.write(data)


def key(name):
    return serialization.load_pem_private_key(open(OUT + name + ".key", "rb").read(), None)


def certificate(name):
    return x509.load_pem_x509_certificate(open(OUT + name + ".pem", "rb").read())


def name(common, *more):
    return x509.Name([x509.NameAttribute(x509.NameOID.COUNTRY_NAME, "DE"),
                      x509.NameAttribute(x509.NameOID.ORGANIZATION_NAME, "Telchar Test"),
                      x509.NameAttribute(x509.NameOID.COMMON_NAME, common), *more])


def usage(*names):
    fields = ["digital_signature", "content_commitment", "key_encipherment", "data_encipherment", "key_agreement",
              "key_cert_sign", "crl_sign", "encipher_only", "decipher_only"]
    return x509.KeyUsage(**{f: f in names for f in fields})


serial = 2000


def issue(file, subject, own, issuer, issuer_key, *extensions, ca=False, uses=("digital_signature",)):
    """Extensions are critical if they come as a list with one element."""
    global serial
    serial += 1
    b = (x509.CertificateBuilder().subject_name(subject).issuer_name(issuer.subject)
         .public_key(own.public_key()).serial_number(serial).not_valid_before(date(2020)).not_valid_after(date(2120))
         .add_extension(x509.SubjectKeyIdentifier.from_public_key(own.public_key()), False)
         .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(issuer_key.public_key()), False))
    if ca:
        b = b.add_extension(x509.BasicConstraints(True, None), True)
        uses = ("key_cert_sign", "crl_sign")
    b = b.add_extension(usage(*uses), True)
    for e in extensions:
        b = b.add_extension(*((e[0], True) if isinstance(e, list) else (e, False)))
    out = b.sign(issuer_key, SHA256)
    write(file + ".pem", out.public_bytes(PEM))
    return out


root, ca = certificate("root"), certificate("ca")
root_key, ca_key = key("root"), key("ca")

# Certificates for encryption.
for label in ["rsa", "p256", "p384", "p521", "bp256", "bp384", "bp512"]:
    uses = ["key_encipherment"] if label == "rsa" else ["key_agreement"]
    issue("to-" + label, name("Recipient " + label), key(label), ca, ca_key, uses=uses)


def openssl(*args, **kw):
    done = subprocess.run(["openssl", *args], capture_output=True, **kw)
    if done.returncode:
        raise SystemExit(f"openssl {args}: {done.stderr.decode()}")
    return done.stdout


# Key files. "cipher" for the key, then for the certificates.
LEGACY = ["-provider", "legacy", "-provider", "default"]


def key_file(file, label, *options, password="geheim"):
    openssl("pkcs12", "-export", "-inkey", OUT + label + ".key", "-in", OUT + label + ".pem", "-certfile", OUT + "ca.pem",
            "-name", "test", "-passout", "stdin", "-out", OUT + file + ".p12", *options, *LEGACY,
            input=password.encode() + b"\n")


key_file("modern", "p256")
key_file("des", "rsa", "-keypbe", "PBE-SHA1-3DES", "-certpbe", "PBE-SHA1-2DES", "-macalg", "sha1")
key_file("rc2", "rsa", "-keypbe", "PBE-SHA1-RC2-128", "-certpbe", "PBE-SHA1-RC2-40", "-macalg", "sha1")
key_file("rc4", "p256", "-keypbe", "PBE-SHA1-RC4-128", "-certpbe", "PBE-SHA1-RC4-40", "-macalg", "sha256")
key_file("no-password", "p256", "-keypbe", "PBE-SHA1-3DES", "-certpbe", "NONE", password="")
key_file("no-mac", "p256", "-nomac")
key_file("sha512", "p384", "-keypbe", "aes-192-cbc", "-certpbe", "des-ede3-cbc", "-macalg", "sha512",
         password="gehäim")
openssl("pkcs12", "-export", "-nokeys", "-in", OUT + "ca.pem", "-passout", "pass:geheim", "-out",
        OUT + "only-certificates.p12")
write("cryptography.p12", pkcs12.serialize_key_and_certificates(
    b"test", key("ed25519"), certificate("ed25519"), [ca], serialization.BestAvailableEncryption(b"geheim")))


# Encrypted messages.
def message(file, *options):
    openssl("cms", "-encrypt", "-binary", "-in", OUT + "content.txt", "-outform", "DER", "-out", OUT + file + ".p7m",
            *LEGACY, *options)


TO_RSA = ["-recip", OUT + "to-rsa.pem"]
OAEP = ["-keyopt", "rsa_padding_mode:oaep"]
message("rsa", "-aes-256-cbc", *TO_RSA)
message("rsa-ber", "-stream", "-aes-256-cbc", *TO_RSA)
message("oaep", "-aes-256-cbc", *TO_RSA, *OAEP)
message("oaep-sha256", "-aes-256-cbc", *TO_RSA, *OAEP, "-keyopt", "rsa_oaep_md:sha256", "-keyopt", "rsa_mgf1_md:sha512")
message("key-id", "-aes-256-cbc", "-keyid", *TO_RSA)
for file, cipher in [("aes128", "aes-128-cbc"), ("aes192", "aes-192-cbc"), ("3des", "des-ede3-cbc"), ("des", "des-cbc"),
                     ("rc2", "rc2-cbc"), ("rc4", "rc4")]:
    message(file, "-" + cipher, *TO_RSA)
message("p256", "-aes-256-cbc", "-recip", OUT + "to-p256.pem")
message("p384", "-aes-256-cbc", "-recip", OUT + "to-p384.pem", "-keyopt", "ecdh_kdf_md:sha384")
message("bp512", "-aes-256-cbc", "-recip", OUT + "to-bp512.pem", "-keyopt", "ecdh_kdf_md:sha512", "-keyopt",
        "ecdh_cofactor_mode:1")
message("several", "-aes-256-cbc", *TO_RSA, "-recip", OUT + "to-p256.pem")
# A signature with indefinite lengths that contains its content in parts.
openssl("cms", "-sign", "-binary", "-nodetach", "-stream", "-in", OUT + "content.txt", "-signer", OUT + "p256.pem",
        "-inkey", OUT + "p256.key", "-outform", "DER", "-cades", "-out", OUT + "openssl-ber.p7s")

# Revocation lists.
URL = x509.UniformResourceIdentifier


def point(*names, relative=None, reasons=None, issuer=None):
    return x509.DistributionPoint(list(names) or None, relative, reasons, issuer)


def scope(*names, indirect=False, reasons=None):
    return x509.IssuingDistributionPoint(list(names) or None, None, False, False, reasons, indirect, False)


def crl(file, issuer, signer, entries=(), *extensions, start=date(2026), end=date(2027), number=None,
        revoked=date(2025, 6)):
    b = x509.CertificateRevocationListBuilder().issuer_name(issuer.subject).last_update(start).next_update(end)
    b = b.add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(signer.public_key()), False)
    for serial_number, reason, *certificate_issuer in entries:
        e = x509.RevokedCertificateBuilder().serial_number(serial_number).revocation_date(revoked)
        if reason:
            e = e.add_extension(x509.CRLReason(reason), False)
        if certificate_issuer:
            e = e.add_extension(x509.CertificateIssuer([x509.DirectoryName(certificate_issuer[0].subject)]), True)
        b = b.add_revoked_certificate(e.build())
    if number is not None:
        b = b.add_extension(x509.CRLNumber(number), False)
    for e in extensions:
        b = b.add_extension(*((e[0], True) if isinstance(e, list) else (e, False)))
    write(file + ".crl", b.sign(signer, SHA256).public_bytes(DER))


R = x509.ReasonFlags
p256, p384, rsa = certificate("p256").serial_number, certificate("p384").serial_number, certificate("rsa").serial_number
# The full list knows a certificate on hold; the delta list releases it and revokes another one.
crl("base", ca, ca_key, [(p256, R.certificate_hold)],
    x509.FreshestCRL([x509.DistributionPoint([x509.UniformResourceIdentifier("http://crl.invalid/delta.crl")], None, None,
                                             None)]), number=7)
crl("delta", ca, ca_key, [(p256, R.remove_from_crl), (p384, R.key_compromise)], [x509.DeltaCRLIndicator(7)],
    start=date(2026, 7), number=9)
crl("later-delta", ca, ca_key, [], [x509.DeltaCRLIndicator(8)], start=date(2026, 8), number=10)

# The authority of the time-stamps was replaced, or its key was stolen.
tsa = certificate("tsa").serial_number
for file, reason in [("tsa-superseded", R.superseded), ("tsa-stolen", R.key_compromise), ("tsa-revoked", None)]:
    crl(file, ca, ca_key, [(tsa, reason)], start=date(2026, 8), revoked=date(2026, 7))

# A list of another authority that covers certificates of several issuers.
lister_key = key("p521")
lister = issue("lister", name("Telchar Test Lists"), lister_key, root, root_key, uses=["crl_sign"])
covered = issue("indirect", name("Covered by an indirect list"), key("p256"), ca, ca_key, x509.CRLDistributionPoints(
    [point(URL("http://crl.invalid/all.crl"), issuer=[x509.DirectoryName(lister.subject)])]))
listed = issue("indirect-revoked", name("Revoked by an indirect list"), key("p256"), ca, ca_key,
               x509.CRLDistributionPoints([point(issuer=[x509.DirectoryName(lister.subject)])]))
crl("indirect", lister, lister_key, [(covered.serial_number, None), (covered.serial_number, R.superseded, root),
                                     (listed.serial_number, R.superseded, ca), (4711, None)],
    [scope(indirect=True)])
crl("not-indirect", lister, lister_key, [])

# Lists for some reasons only, at a point with the name of a directory.
directory = x509.DirectoryName(name("Lists"))
COMPROMISE = frozenset([R.key_compromise, R.ca_compromise, R.aa_compromise])
OTHERS = frozenset([R.affiliation_changed, R.superseded, R.cessation_of_operation, R.certificate_hold,
                    R.privilege_withdrawn])
issue("parted", name("Covered by two lists"), key("p256"), ca, ca_key,
      x509.CRLDistributionPoints([point(directory)]))
crl("compromise", ca, ca_key, [], [scope(directory, reasons=COMPROMISE)])
crl("other-reasons", ca, ca_key, [], [scope(directory, reasons=OTHERS)])

# Certification authorities with constraints, and certificates below them.
EMAIL, DNS, DIRECTORY = x509.RFC822Name, x509.DNSName, x509.DirectoryName
names_key = key("bp256")


def constrained(file, *extensions, issuer=root, issuer_key=root_key):
    return issue(file, name(file), names_key, issuer, issuer_key, *extensions, ca=True)


def below(file, subject, issuer, *extensions):
    return issue(file, subject, key("p256"), issuer, names_key, *extensions)


organization = x509.Name(list(name("x"))[:2])
other = x509.Name([x509.NameAttribute(x509.NameOID.ORGANIZATION_NAME, "Somebody else")])
limited = constrained("names-ca", [x509.NameConstraints(
    [DIRECTORY(organization), EMAIL("example.org"), DNS("example.org")],
    [EMAIL("secret.example.org"), DNS("intern.example.org")])])
alternative = x509.SubjectAlternativeName
below("names-good", name("Inside"), limited, alternative([EMAIL("anna@Example.org"), DNS("www.example.org")]))
below("names-subject", other, limited)
below("names-email", name("Other mail"), limited, alternative([EMAIL("anna@example.com")]))
below("names-excluded", name("Excluded"), limited, alternative([DNS("a.intern.example.org")]))
below("names-old-email", name("Mail in the name", x509.NameAttribute(x509.NameOID.EMAIL_ADDRESS, "a@example.com")), limited)
below("names-address", name("Address"), limited, alternative([URL("http://example.com/")]))


def policies(*identifiers):
    return x509.CertificatePolicies([x509.PolicyInformation(ObjectIdentifier(i), None) for i in identifiers])


# PolicyMappings { { issuerDomainPolicy, subjectDomainPolicy } }
def mapping(source, target):
    inner = b"".join(b"\x06" + bytes([len(v)]) + v for v in (encoded(source), encoded(target)))
    pair = b"\x30" + bytes([len(inner)]) + inner
    return x509.UnrecognizedExtension(ObjectIdentifier("2.5.29.33"), b"\x30" + bytes([len(pair)]) + pair)


def encoded(dotted):
    arcs = [int(a) for a in dotted.split(".")]
    assert all(a < 128 for a in arcs)
    return bytes([40 * arcs[0] + arcs[1], *arcs[2:]])


ANY = "2.5.29.32.0"
strict = constrained("policy-ca", policies("1.2.3.1", "1.2.3.2"), [x509.PolicyConstraints(0, None)],
                     [mapping("1.2.3.2", "1.2.4.2")])
below("policy-good", name("With a policy"), strict, policies("1.2.3.1"))
below("policy-mapped", name("With a mapped policy"), strict, policies("1.2.4.2"))
below("policy-other", name("With another policy"), strict, policies("1.2.3.9"))
below("policy-none", name("Without a policy"), strict)
below("policy-any", name("With any policy"), strict, policies(ANY))
no_any = constrained("no-any-ca", policies(ANY), [x509.InhibitAnyPolicy(0)], [x509.PolicyConstraints(0, 0)])
below("no-any-good", name("With any policy forbidden"), no_any, policies("1.2.3.1"))
below("no-any-bad", name("With the forbidden policy"), no_any, policies(ANY))


# OpenSSL has to agree with the results that the tests expect.
def accepts(file, authority, *options, crls=()):
    """Whether OpenSSL accepts a certificate in September 2026."""
    with open(OUT + "all.tmp", "wb") as f:
        for name_ in {authority, "lister"}:
            f.write(open(OUT + name_ + ".pem", "rb").read())
    with open(OUT + "crl.tmp", "wb") as f:
        for name_ in crls:
            f.write(x509.load_der_x509_crl(open(OUT + name_ + ".crl", "rb").read()).public_bytes(PEM))
    command = ["openssl", "verify", "-CAfile", OUT + "root.pem", "-untrusted", OUT + "all.tmp", "-attime", "1788220800",
               *(["-CRLfile", OUT + "crl.tmp", "-crl_check", "-extended_crl", "-use_deltas"] if crls else []), *options,
               OUT + file + ".pem"]
    done = subprocess.run(command, capture_output=True)
    return done.returncode == 0


for file, authority, good in [
        ("names-good", "names-ca", True), ("names-address", "names-ca", True), ("names-subject", "names-ca", False),
        ("names-email", "names-ca", False), ("names-excluded", "names-ca", False),
        ("names-old-email", "names-ca", False), ("policy-good", "policy-ca", True), ("policy-mapped", "policy-ca", True),
        ("policy-any", "policy-ca", True), ("policy-other", "policy-ca", False), ("policy-none", "policy-ca", False),
        ("no-any-good", "no-any-ca", True), ("no-any-bad", "no-any-ca", False)]:
    assert accepts(file, authority, "-policy_check", "-policy", ANY) == good, file
for file, policy, good in [("policy-good", "1.2.3.1", True), ("policy-good", "1.2.3.2", False),
                           ("policy-mapped", "1.2.3.2", True), ("policy-mapped", "1.2.4.2", False),
                           ("policy-any", "1.2.3.2", True), ("policy-any", "1.2.3.9", False)]:
    assert accepts(file, "policy-ca", "-policy_check", "-explicit_policy", "-policy", policy) == good, (file, policy)
for file, lists, good in [
        ("p256", ["base"], False), ("p256", ["base", "delta"], True), ("p384", ["base", "delta"], False),
        ("rsa", ["base", "delta"], True), ("rsa", ["delta"], False), ("indirect", ["indirect"], True),
        ("indirect-revoked", ["indirect"], False), ("indirect", ["not-indirect"], False), ("parted", ["compromise"], False),
        ("parted", ["compromise", "other-reasons"], True)]:
    result = accepts(file, "ca", crls=lists)
    if result != good:
        print("OpenSSL differs:", file, lists, result)
for temporary in ["all.tmp", "crl.tmp"]:
    os.remove(OUT + temporary)
print(len(os.listdir(OUT)), "files")
