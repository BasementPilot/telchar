"""Generates certificates and revocation data for long-term signatures with
`telchar sign --long-term` (development tool, not part of the build).

The certificates name addresses of a test server on 127.0.0.1, port 47811,
which `crates/telchar-cli/tests/sign.rs` starts: OCSP for the signer and the
time-stamp authority, a revocation list of the root for the CA. Uses the
`cryptography` package. All keys are for tests only and worthless.

Run from the repository root: python -I tools/make_long_term_fixtures.py
"""
import datetime
import os

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509 import ocsp
from cryptography.x509.oid import AuthorityInformationAccessOID, ExtendedKeyUsageOID, NameOID

OUT = "tests/fixtures/pki/long-term/"
SERVER = "http://127.0.0.1:47811/"
os.makedirs(OUT, exist_ok=True)
PEM, DER = serialization.Encoding.PEM, serialization.Encoding.DER
URL = x509.UniformResourceIdentifier


def date(year):
    return datetime.datetime(year, 1, 1)


def write(name, data):
    with open(OUT + name, "wb") as f:
        f.write(data.replace(b"\r\n", b"\n") if name.endswith((".key", ".pem")) else data)


def name(common):
    return x509.Name([x509.NameAttribute(NameOID.ORGANIZATION_NAME, "Telchar Test"),
                      x509.NameAttribute(NameOID.COMMON_NAME, common)])


def usage(*names):
    fields = ["digital_signature", "content_commitment", "key_encipherment", "data_encipherment", "key_agreement",
              "key_cert_sign", "crl_sign", "encipher_only", "decipher_only"]
    return x509.KeyUsage(**{f: f in names for f in fields})


def issue(file, common, key, serial, issuer=None, issuer_key=None, ca=False, purpose=None, extra=()):
    signer = issuer_key or key
    b = (x509.CertificateBuilder().subject_name(name(common)).issuer_name(issuer.subject if issuer else name(common))
         .public_key(key.public_key()).serial_number(serial).not_valid_before(date(2020)).not_valid_after(date(2120))
         .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), False)
         .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(signer.public_key()), False))
    if ca:
        b = b.add_extension(x509.BasicConstraints(True, None), True).add_extension(usage("key_cert_sign", "crl_sign"), True)
    else:
        b = b.add_extension(usage("digital_signature", "content_commitment"), True)
    if purpose:
        b = b.add_extension(x509.ExtendedKeyUsage([purpose]), True)
    for extension in extra:
        b = b.add_extension(extension, False)
    cert = b.sign(signer, hashes.SHA256())
    write(file, cert.public_bytes(PEM))
    return cert


def ocsp_at(path):
    return x509.AuthorityInformationAccess([x509.AccessDescription(AuthorityInformationAccessOID.OCSP, URL(SERVER + path))])


keys = {label: ec.generate_private_key(ec.SECP256R1()) for label in ["root", "ca", "signer", "tsa"]}
for label in ["signer", "tsa"]:
    write(f"{label}.key", keys[label].private_bytes(PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
root = issue("root.pem", "Long-term Root", keys["root"], 1, ca=True)
points = x509.CRLDistributionPoints([x509.DistributionPoint([URL(SERVER + "root.crl")], None, None, None)])
ca = issue("ca.pem", "Long-term CA", keys["ca"], 2, root, keys["root"], ca=True, extra=[points])
signer = issue("signer.pem", "Long-term Signer", keys["signer"], 3, ca, keys["ca"], extra=[ocsp_at("signer")])
tsa = issue("tsa.pem", "Long-term TSA", keys["tsa"], 4, ca, keys["ca"], purpose=ExtendedKeyUsageOID.TIME_STAMPING,
            extra=[ocsp_at("tsa")])

crl = x509.CertificateRevocationListBuilder().issuer_name(root.subject).last_update(date(2026)).next_update(date(2046))
write("root.crl", crl.sign(keys["root"], hashes.SHA256()).public_bytes(DER))
for label, cert in [("signer", signer), ("tsa", tsa)]:
    b = ocsp.OCSPResponseBuilder().add_response(
        cert=cert, issuer=ca, algorithm=hashes.SHA1(), cert_status=ocsp.OCSPCertStatus.GOOD, this_update=date(2026),
        next_update=date(2046), revocation_time=None, revocation_reason=None)
    b = b.responder_id(ocsp.OCSPResponderEncoding.HASH, ca)
    write(f"{label}.ocsp", b.sign(keys["ca"], hashes.SHA256()).public_bytes(DER))
print("wrote", OUT)
