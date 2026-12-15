"""Writes PDF files that are signed by OpenSSL instead of Telchar, in all
formats of ISO 32000-2 12.8.3 and 12.8.5, to tests/fixtures/pki/signed-*.pdf.

Development only. Usage: python -I tools/make_signed_fixtures.py
Needs the keys of tools/make_pki_fixtures.py and the OpenSSL command.
"""
import hashlib
import pathlib
import subprocess
import tempfile

PKI = pathlib.Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "pki"
SPACE = 6000


def openssl(*arguments, data):
    with tempfile.TemporaryDirectory() as folder:
        source, target = pathlib.Path(folder) / "in", pathlib.Path(folder) / "out"
        source.write_bytes(data)
        words = [str(source) if a == "IN" else str(target) if a == "OUT" else str(a) for a in arguments]
        subprocess.run(["openssl", *words], check=True, capture_output=True)
        return target.read_bytes()


def cms(*extra, data):
    return openssl("cms", "-sign", "-binary", "-outform", "DER", "-in", "IN", "-out", "OUT", "-signer", PKI / "rsa.pem",
                   "-inkey", PKI / "rsa.key", "-certfile", PKI / "ca.pem", *extra, data=data)


def pkcs1(data):
    value = openssl("dgst", "-sha1", "-sign", PKI / "rsa.key", "-out", "OUT", "IN", data=data)
    return b"\x04\x82" + len(value).to_bytes(2, "big") + value


def timestamp(data):
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        (folder / "serial").write_text("01\n")
        (folder / "tsa.cnf").write_text(
            "[tsa]\ndefault_tsa = t\n[t]\nserial = " + (folder / "serial").as_posix() + "\n"
            "default_policy = 1.2.3.4\ndigests = sha256\nsigner_digest = sha256\ness_cert_id_alg = sha256\n")
        request = openssl("ts", "-query", "-data", "IN", "-sha256", "-cert", "-out", "OUT", data=data)
        return openssl("ts", "-reply", "-config", folder / "tsa.cnf", "-queryfile", "IN", "-signer", PKI / "tsa.pem",
                       "-inkey", PKI / "tsa.key", "-chain", PKI / "ca.pem", "-token_out", "-out", "OUT", data=request)


def pem_to_der(name):
    return openssl("x509", "-in", "IN", "-outform", "DER", "-out", "OUT", data=(PKI / name).read_bytes())


def document(entries):
    """A file with one empty page whose only field is signed."""
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Annots [4 0 R] >>",
        b"<< /Type /Annot /Subtype /Widget /FT /Sig /T (Signature) /Rect [0 0 0 0] /F 132 /P 3 0 R /V 5 0 R >>",
        b"<< /Filter /Adobe.PPKLite " + entries + b" /ByteRange [0 " + b" " * 30 + b"] /Contents <"
        + b"0" * (2 * SPACE) + b"> >>",
    ]
    out, offsets = bytearray(b"%PDF-2.0\n%\xe2\xe3\xcf\xd3\n"), []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number, body)
    start = len(out)
    out += b"xref\n0 6\n0000000000 65535 f\r\n" + b"".join(b"%010d 00000 n\r\n" % o for o in offsets)
    digest = hashlib.sha256(entries).hexdigest()[:32].encode()
    out += b"trailer\n<< /Size 6 /Root 1 0 R /ID [<%s> <%s>] >>\nstartxref\n%d\n%%%%EOF\n" % (digest, digest, start)
    gap = out.index(b"/Contents <") + 10
    end = gap + 2 * SPACE + 2
    numbers = b"%d %d %d" % (gap, end, len(out) - end)
    at = out.index(b"/ByteRange [0 ") + 14
    out[at:at + len(numbers)] = numbers
    return out, gap, end


def write(name, entries, sign):
    out, gap, end = document(entries)
    value = sign(bytes(out[:gap] + out[end:]))
    assert len(value) <= SPACE, len(value)
    out[gap + 1:gap + 1 + 2 * len(value)] = value.hex().encode()
    (PKI / f"signed-{name}.pdf").write_bytes(out)
    print(f"signed-{name}.pdf: {len(value)} bytes of signature")


write("detached", b"/Type /Sig /SubFilter /adbe.pkcs7.detached", lambda d: cms("-md", "sha256", data=d))
write("cades", b"/Type /Sig /SubFilter /ETSI.CAdES.detached", lambda d: cms("-cades", "-md", "sha256", data=d))
write("sha1", b"/Type /Sig /SubFilter /adbe.pkcs7.sha1",
      lambda d: cms("-nodetach", "-md", "sha256", data=hashlib.sha1(d).digest()))
chain = b" ".join(b"<%s>" % pem_to_der(n).hex().encode() for n in ["rsa.pem", "ca.pem"])
write("pkcs1", b"/Type /Sig /SubFilter /adbe.x509.rsa_sha1 /Cert [" + chain + b"]", pkcs1)
write("timestamp", b"/Type /DocTimeStamp /SubFilter /ETSI.RFC3161", timestamp)
