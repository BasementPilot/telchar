"""Checks the signed examples with other implementations (development tool).

- signed.pdf: OpenSSL checks both CAdES signatures, their time-stamps and the
  document time-stamp against the test root certificate; MuPDF and pypdf open
  the file and find the fields; every changed copy has to fail.
- signed-encrypted.pdf: the Ed25519 signature is checked with the
  `cryptography` package, because the CMS command of OpenSSL does not support
  it. The MAC of ISO/TS 32004 is checked with an implementation in this file,
  written from the text of the specification.

Run from the repository root: python -I tools/verify_signatures.py
"""
import hashlib
import hmac
import pathlib
import re
import subprocess
import sys
import tempfile

import fitz
from cryptography import x509
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes, keywrap
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from pypdf import PdfReader

OUT = pathlib.Path("examples/output")
PKI = pathlib.Path("tests/fixtures/pki")
TIME = "1796126400"  # 2026-12-01 12:00 UTC
ID_TIME_STAMP = "2a864886f70d010910020e"  # 1.2.840.113549.1.9.16.2.14
ID_MESSAGE_DIGEST = "2a864886f70d010904"  # 1.2.840.113549.1.9.4
ID_CONTENT_TYPE = "2a864886f70d010903"  # 1.2.840.113549.1.9.3
ID_PROTECTION = "2a864886f70d010934"  # 1.2.840.113549.1.9.52
ISO_32004 = "28" + "81fa04" + "01"  # 1.0.32004.1
failed = False


def check(name, ok):
    global failed
    failed |= not ok
    print("ok  " if ok else "FAIL", name)


class Der:
    """One DER value."""

    def __init__(self, data, at=0):
        self.tag = data[at]
        length, start = data[at + 1], at + 2
        if length & 0x80:
            count = length & 0x7F
            length, start = int.from_bytes(data[start : start + count], "big"), start + count
        self.content = data[start : start + length]
        assert len(self.content) == length
        self.encoded = data[at : start + length]

    def children(self):
        out, at = [], 0
        while at < len(self.content):
            out.append(Der(self.content, at))
            at += len(out[-1].encoded)
        return out


class Signed:
    """The parts of a SignedData with one signer."""

    def __init__(self, token):
        fields = Der(token).children()[1].children()[0].children()
        self.content = fields[2].children()
        self.certificates = [c.encoded for f in fields if f.tag == 0xA0 for c in f.children()]
        (signer,) = fields[-1].children()
        parts = signer.children()
        self.signed = next(p for p in parts if p.tag == 0xA0)
        self.value = next(p for p in parts if p.tag == 0x04).content
        self.unsigned = attributes(next((p for p in parts if p.tag == 0xA1), None))


def attributes(value):
    out = {}
    for a in value.children() if value else []:
        name, values = a.children()
        out[name.content.hex()] = [v.encoded for v in values.children()]
    return out


def signatures(pdf):
    """Data, Contents with padding and signature of all signatures in order."""
    out = []
    for m in re.finditer(rb"/ByteRange \[0 (\d+) (\d+) (\d+)\s*\]\s*/Contents <([0-9a-f]+)>", pdf):
        a, b, c = int(m[1]), int(m[2]), int(m[3])
        assert (pdf[a : a + 1], pdf[b - 1 : b], b - a - 2) == (b"<", b">", len(m[4]))
        contents = bytes.fromhex(m[4].decode())
        out.append((pdf[:a] + pdf[b : b + c], contents, Der(contents).encoded, b + c))
    return sorted(out, key=lambda s: s[3])


def openssl(arguments, **files):
    with tempfile.TemporaryDirectory() as folder:
        paths = {}
        for name, data in files.items():
            paths[name] = str(pathlib.Path(folder) / name)
            pathlib.Path(paths[name]).write_bytes(data)
        words = [paths.get(a[1:], a) if a.startswith("@") else a for a in arguments]
        return subprocess.run(["openssl", *words], capture_output=True).returncode == 0


def cms_verify(data, signature):
    return openssl(
        ["cms", "-verify", "-cades", "-binary", "-inform", "DER", "-in", "@sig", "-content", "@data", "-out", "@out",
         "-CAfile", str(PKI / "root.pem"), "-attime", TIME, "-purpose", "any"],
        data=data, sig=signature, out=b"")


def ts_verify(data, token):
    return openssl(
        ["ts", "-verify", "-token_in", "-in", "@token", "-data", "@data", "-CAfile", str(PKI / "root.pem"),
         "-untrusted", str(PKI / "ca.pem"), "-attime", TIME], data=data, token=token)


def flipped(data, at):
    return data[:at] + bytes([data[at] ^ 1]) + data[at + 1 :]


def signed():
    path = OUT / "signed.pdf"
    pdf = path.read_bytes()
    found = signatures(pdf)
    check("signed.pdf: three signatures, the last one covers the file", len(found) == 3 and found[-1][3] == len(pdf))
    records = set(re.findall(rb"/([0-9A-F]{40}) \d+ 0 R", pdf))
    for name, (data, contents, signature, _) in zip(["Author", "Partner"], found):
        check(f"OpenSSL verifies the signature of {name}", cms_verify(data, signature))
        check("  and rejects changed data", not cms_verify(flipped(data, 1000), signature))
        value = Signed(signature).value
        (token,) = Signed(signature).unsigned[ID_TIME_STAMP]
        check("OpenSSL verifies its time-stamp", ts_verify(value, token))
        check("  and rejects another signature value", not ts_verify(flipped(value, 9), token))
        check("VRI is named after the signature", hashlib.sha1(contents).hexdigest().upper().encode() in records)
    data, _, token, _ = found[2]
    check("OpenSSL verifies the document time-stamp", ts_verify(data, token))
    check("  and rejects changed data", not ts_verify(flipped(data, 1000), token))

    fitz.TOOLS.reset_mupdf_warnings()
    doc = fitz.open(path)
    page = doc[0]
    widgets = {w.field_name: w for w in page.widgets()}
    # MuPDF calls only fields with a value of Type Sig signed, not time-stamps.
    check("MuPDF finds the signed fields", {n: w.is_signed for n, w in widgets.items()}
          == {"Author": True, "Partner": True, "TimeStamp1": False})
    check("MuPDF shows the appearances", "Signed by the partner" in page.get_text())
    pixels = page.get_pixmap()
    near = all(abs(a - b) <= 1 for x in (225, 455) for a, b in zip(pixels.pixel(x, 235), (229.5, 242.25, 255)))
    check("  with their background", near)
    check("MuPDF reports no warnings or repair", not fitz.TOOLS.mupdf_warnings() and not doc.is_repaired)
    reader = PdfReader(path, strict=True)
    fields = reader.get_fields()
    check("pypdf finds the fields", {n: f["/FT"] for n, f in fields.items()} == dict.fromkeys(widgets, "/Sig"))
    check("pypdf finds the certification", "/DocMDP" in reader.trailer["/Root"]["/Perms"])


def hash_2b(password, salt, user=b""):
    """ISO 32000-2 algorithm 2.B"""
    k, n = hashlib.sha256(password + salt + user).digest(), 0
    while True:
        c = Cipher(algorithms.AES(k[:16]), modes.CBC(k[16:32])).encryptor()
        e = c.update((password + k + user) * 64) + c.finalize()
        k = [hashlib.sha256, hashlib.sha384, hashlib.sha512][int.from_bytes(e[:16], "big") % 3](e).digest()
        n += 1
        if n >= 64 and e[-1] <= n - 32:
            return k[:32]


def string(pdf, key):
    return bytes.fromhex(re.search(rb"/" + key + rb"\s*<([0-9A-Fa-f]+)>", pdf)[1].decode())


def check_mac(pdf, data, signature):
    """ISO/TS 32004 clause 6"""
    u, ue = string(pdf, b"U"), string(pdf, b"UE")
    assert hash_2b(b"user", u[32:40]) == u[:32]
    c = Cipher(algorithms.AES(hash_2b(b"user", u[40:48])), modes.CBC(bytes(16))).decryptor()
    file_key = c.update(ue) + c.finalize()

    cms = Signed(signature)
    (token,) = cms.unsigned[ISO_32004 + "02"]
    kind, content = Der(token).children()
    version, recipients, mac_algorithm, digest_algorithm, encapsulated, authenticated, mac = (
        content.children()[0].children())
    assert kind.content.hex() == "2a864886f70d0109100102" and version.content == b"\0"  # id-ct-authData
    (recipient,) = recipients.children()
    _, derivation, wrapping, wrapped = recipient.children()
    assert (recipient.tag, derivation.tag) == (0xA3, 0xA0)
    assert derivation.children()[0].content.hex() == ISO_32004 + "01"
    assert wrapping.children()[0].content.hex() == "60864801650304012d"  # AES-256 key wrap
    key = HKDF(hashes.SHA256(), 32, string(pdf, b"KDFSalt"), b"PDFMAC").derive(file_key)
    mac_key = keywrap.aes_key_unwrap(key, wrapped.content)
    assert mac_algorithm.children()[0].content.hex() == "2a864886f70d0209"  # HMAC with SHA-256
    assert digest_algorithm.children()[0].content.hex() == "608648016503040201"  # SHA-256
    expected = hmac.digest(mac_key, b"\x31" + authenticated.encoded[1:], "sha256")
    if expected != mac.content:
        return False
    inner = encapsulated.children()[1].children()[0].content
    values = attributes(authenticated)
    assert Der(values[ID_CONTENT_TYPE][0]).content.hex() == ISO_32004 + "00" == encapsulated.children()[0].content.hex()
    protection = b"\x30" + digest_algorithm.encoded[1:] + b"\xa2" + mac_algorithm.encoded[1:]
    assert Der(values[ID_PROTECTION][0]).content == protection
    if Der(values[ID_MESSAGE_DIGEST][0]).content != hashlib.sha256(inner).digest():
        return False
    number, data_digest, signature_digest = Der(inner).children()
    return (
        (number.content, signature_digest.tag) == (b"\0", 0x80)
        and data_digest.content == hashlib.sha256(data).digest()
        and signature_digest.content == hashlib.sha256(cms.value).digest())


def check_ed25519(data, signature):
    cms = Signed(signature)
    key = x509.load_der_x509_certificate(cms.certificates[0]).public_key()
    digest = Der(attributes(cms.signed)[ID_MESSAGE_DIGEST][0]).content
    try:
        key.verify(cms.value, b"\x31" + cms.signed.encoded[1:])
    except InvalidSignature:
        return False
    return digest == hashlib.sha512(data).digest()  # RFC 8419


def encrypted():
    path = OUT / "signed-encrypted.pdf"
    pdf = path.read_bytes()
    ((data, _, signature, end),) = signatures(pdf)
    check("signed-encrypted.pdf: the signature covers the file", end == len(pdf))
    check("cryptography verifies the Ed25519 signature", check_ed25519(data, signature))
    check("  and the digest of changed data differs", not check_ed25519(flipped(data, 500), signature))
    check("the MAC follows ISO/TS 32004", check_mac(pdf, data, signature))
    check("  and does not fit changed data", not check_mac(pdf, flipped(data, 500), signature))
    check("the reason is encrypted", b"secret" not in pdf)
    doc = fitz.open(path)
    check("MuPDF opens it", doc.authenticate("user") == 2 and "Streng geheim" in doc[0].get_text())
    check("MuPDF finds the signature", [w.is_signed for w in doc[0].widgets()] == [True])


signed()
encrypted()
sys.exit(failed)
