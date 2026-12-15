"""Generates keys, certificates, revocation data and CMS objects for tests.

Development tool, not part of the build. Uses the `cryptography` package and
the OpenSSL command line. All keys are for tests only and worthless.

Run from the repository root: python -I tools/make_pki_fixtures.py
"""
import datetime
import os
import subprocess

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, ed448, ed25519, padding, rsa
from cryptography.x509 import ocsp
from cryptography.x509.oid import AuthorityInformationAccessOID, ExtendedKeyUsageOID, NameOID

OUT = "tests/fixtures/pki/"
os.makedirs(OUT, exist_ok=True)
PEM, DER = serialization.Encoding.PEM, serialization.Encoding.DER
PKCS8, TRADITIONAL = serialization.PrivateFormat.PKCS8, serialization.PrivateFormat.TraditionalOpenSSL
PLAIN = serialization.NoEncryption()


def date(year, month=1, day=1):
    return datetime.datetime(year, month, day)


def write(name, data):
    data = data.replace(b"\r\n", b"\n") if name.endswith((".key", ".pem")) else data
    with open(OUT + name, "wb") as f:
        f.write(data)


def name(common):
    return x509.Name([x509.NameAttribute(NameOID.COUNTRY_NAME, "DE"),
                      x509.NameAttribute(NameOID.ORGANIZATION_NAME, "Telchar Test"),
                      x509.NameAttribute(NameOID.COMMON_NAME, common)])


def usage(*names):
    fields = ["digital_signature", "content_commitment", "key_encipherment", "data_encipherment", "key_agreement",
              "key_cert_sign", "crl_sign", "encipher_only", "decipher_only"]
    return x509.KeyUsage(**{f: f in names for f in fields})


serial = 1000


def issue(file, common, key, issuer=None, issuer_key=None, start=date(2020), end=date(2120), ca=None, purpose=None,
          pss=False, extra=()):
    global serial
    serial += 1
    signer = issuer_key or key
    public = signer.public_key()
    b = (x509.CertificateBuilder().subject_name(name(common)).issuer_name(issuer.subject if issuer else name(common))
         .public_key(key.public_key()).serial_number(serial).not_valid_before(start).not_valid_after(end)
         .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), False)
         .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(public), False))
    if ca is not None:
        b = (b.add_extension(x509.BasicConstraints(True, ca if ca >= 0 else None), True)
             .add_extension(usage("key_cert_sign", "crl_sign"), True))
    else:
        b = b.add_extension(usage("digital_signature", "content_commitment"), True)
    if purpose:
        b = b.add_extension(x509.ExtendedKeyUsage([purpose]), purpose == ExtendedKeyUsageOID.TIME_STAMPING)
    for extension, critical in extra:
        b = b.add_extension(extension, critical)
    edwards = isinstance(signer, (ed25519.Ed25519PrivateKey, ed448.Ed448PrivateKey))
    options = {"rsa_padding": padding.PSS(padding.MGF1(hashes.SHA256()), 32)} if pss else {}
    cert = b.sign(signer, None if edwards else hashes.SHA256(), **options)
    write(file, cert.public_bytes(PEM))
    return cert


P256 = ec.SECP256R1()
keys = {
    "rsa": rsa.generate_private_key(65537, 2048),
    "p256": ec.generate_private_key(P256),
    "p384": ec.generate_private_key(ec.SECP384R1()),
    "p521": ec.generate_private_key(ec.SECP521R1()),
    "bp256": ec.generate_private_key(ec.BrainpoolP256R1()),
    "bp384": ec.generate_private_key(ec.BrainpoolP384R1()),
    "bp512": ec.generate_private_key(ec.BrainpoolP512R1()),
    "ed25519": ed25519.Ed25519PrivateKey.generate(),
    "ed448": ed448.Ed448PrivateKey.generate(),
    "root": ec.generate_private_key(ec.SECP384R1()),
    "ca": ec.generate_private_key(P256),
    "tsa": rsa.generate_private_key(65537, 2048),
    "ocsp": ec.generate_private_key(P256),
}
for label, key in keys.items():
    write(f"{label}.key", key.private_bytes(PEM, PKCS8, PLAIN))
write("rsa-traditional.key", keys["rsa"].private_bytes(PEM, TRADITIONAL, PLAIN))
write("p256-traditional.key", keys["p256"].private_bytes(PEM, TRADITIONAL, PLAIN))
write("p256-encrypted.key", keys["p256"].private_bytes(PEM, PKCS8, serialization.BestAvailableEncryption(b"secret")))

URL = x509.UniformResourceIdentifier
root = issue("root.pem", "Telchar Test Root", keys["root"], ca=-1)
ca = issue("ca.pem", "Telchar Test CA", keys["ca"], root, keys["root"], ca=0)
points = x509.CRLDistributionPoints([x509.DistributionPoint([URL("http://crl.invalid/ca.crl")], None, None, None)])
access = x509.AuthorityInformationAccess(
    [x509.AccessDescription(AuthorityInformationAccessOID.OCSP, URL("http://ocsp.invalid/"))])
leaf = lambda file, common, key, **kw: issue(file, common, key, ca, keys["ca"], **kw)
certs = {}
for label in ["rsa", "p256", "p384", "p521", "bp256", "bp384", "bp512", "ed25519", "ed448"]:
    certs[label] = leaf(f"{label}.pem", f"Signer {label}", keys[label], extra=[(points, False), (access, False)])
leaf("tsa.pem", "Telchar Test TSA", keys["tsa"], purpose=ExtendedKeyUsageOID.TIME_STAMPING)
responder = leaf("ocsp.pem", "Telchar Test OCSP", keys["ocsp"], purpose=ExtendedKeyUsageOID.OCSP_SIGNING,
                 extra=[(x509.OCSPNoCheck(), False)])
leaf("expired.pem", "Expired", keys["p256"], end=date(2021))
revoked = leaf("revoked.pem", "Revoked", keys["p256"])
leaf("critical.pem", "Unknown critical extension", keys["p256"],
     extra=[(x509.UnrecognizedExtension(x509.ObjectIdentifier("1.2.3.4"), b"\x05\x00"), True)])
issue("self-pss.pem", "Self-signed with PSS", keys["rsa"], pss=True)
# A certificate issued by an end entity, and a second CA below a CA with pathLen 0.
issue("issued-by-leaf.pem", "Issued by a leaf", keys["p384"], certs["p256"], keys["p256"])
sub = leaf("sub-ca.pem", "Sub CA", keys["p521"], ca=-1)
issue("below-sub-ca.pem", "Below the sub CA", keys["p384"], sub, keys["p521"])


def crl(file, issuer, key, entries, extension=None):
    b = x509.CertificateRevocationListBuilder().issuer_name(issuer.subject).last_update(date(2026)).next_update(date(2027))
    for cert, when in entries:
        b = b.add_revoked_certificate(
            x509.RevokedCertificateBuilder().serial_number(cert.serial_number).revocation_date(when)
            .add_extension(x509.CRLReason(x509.ReasonFlags.key_compromise), False).build())
    if extension:
        b = b.add_extension(extension, True)
    write(file, b.sign(key, hashes.SHA256()).public_bytes(DER))


crl("ca.crl", ca, keys["ca"], [(revoked, date(2025, 6))])
crl("root.crl", root, keys["root"], [])
crl("point.crl", ca, keys["ca"], [], x509.IssuingDistributionPoint(
    [URL("http://crl.invalid/ca.crl")], None, False, False, None, False, False))
crl("other-point.crl", ca, keys["ca"], [], x509.IssuingDistributionPoint(
    [URL("http://crl.invalid/other.crl")], None, False, False, None, False, False))
crl("authority.crl", ca, keys["ca"], [], x509.IssuingDistributionPoint(None, None, False, True, None, False, False))
crl("foreign.crl", ca, keys["root"], [])


def status(file, cert, responder, key, revoked_at=None):
    good = ocsp.OCSPCertStatus.GOOD if revoked_at is None else ocsp.OCSPCertStatus.REVOKED
    b = ocsp.OCSPResponseBuilder().add_response(
        cert=cert, issuer=ca, algorithm=hashes.SHA1(), cert_status=good, this_update=date(2026), next_update=date(2027),
        revocation_time=revoked_at, revocation_reason=None if revoked_at is None else x509.ReasonFlags.superseded)
    b = b.responder_id(ocsp.OCSPResponderEncoding.HASH, responder)
    if responder is not ca:
        b = b.certificates([responder])
    write(file, b.sign(key, hashes.SHA256()).public_bytes(DER))


status("good.ocsp", certs["p256"], responder, keys["ocsp"])
status("direct.ocsp", certs["p256"], ca, keys["ca"])
status("revoked.ocsp", revoked, responder, keys["ocsp"], date(2025, 6))
status("unauthorized.ocsp", certs["p256"], certs["p384"], keys["p384"])


def openssl(*args, **kw):
    return subprocess.run(["openssl", *args], check=True, capture_output=True, **kw).stdout


write("content.txt", b"Telchar signs this content.\n")
for label, options in [("rsa", []), ("rsa-pss", ["-keyopt", "rsa_padding_mode:pss"]), ("p256", []),
                       ("bp384", ["-md", "sha384"])]:
    key = label.split("-")[0]
    write(f"openssl-{label}.p7s", openssl(
        "cms", "-sign", "-binary", "-in", OUT + "content.txt", "-signer", OUT + key + ".pem", "-inkey",
        OUT + key + ".key", "-certfile", OUT + "ca.pem", "-outform", "DER", "-cades", *options))
# A time-stamp token of OpenSSL.
config = (f"[tsa]\ndefault_tsa=t\n[t]\nserial={OUT}serial\ncrypto_device=builtin\nsigner_cert={OUT}tsa.pem\n"
          f"certs={OUT}ca.pem\nsigner_key={OUT}tsa.key\nsigner_digest=sha256\ndefault_policy=1.2.3.4.1\n"
          "digests=sha256,sha512\naccuracy=secs:1\ness_cert_id_chain=no\ness_cert_id_alg=sha256\n")
write("tsa.cnf", config.encode())
write("serial", b"01\n")
openssl("ts", "-query", "-data", OUT + "content.txt", "-sha256", "-cert", "-out", OUT + "openssl.tsq")
openssl("ts", "-reply", "-config", OUT + "tsa.cnf", "-queryfile", OUT + "openssl.tsq", "-out", OUT + "openssl.tsr")
for temporary in ["tsa.cnf", "serial", "serial.old"]:
    if os.path.exists(OUT + temporary):
        os.remove(OUT + temporary)
print(len(os.listdir(OUT)), "files")
