"""Checks seed values, details of signatures and changes after signing with
other implementations (development tool).

- signed-rules.pdf: OpenSSL checks the signature, its time-stamp and the one
  in the record of the validation data; `cryptography` reads the revocation
  lists in the signature. pyHanko reads the seed values, finds that the
  signature follows them, and trusts it. MuPDF shows the page that was made
  from a template.
- Files that pyHanko makes: fields with seed values, signatures that follow
  them or not, a signature policy. Telchar reads and checks them.

Run from the repository root after `cargo build -p telchar-cli`:
python -I tools/verify_signing_rules.py
"""
import dataclasses
import datetime
import hashlib
import io
import logging
import pathlib
import subprocess
import sys
import tempfile

import fitz
from asn1crypto import algos, cms as asn1_cms, pem, tsp, x509
from cryptography import x509 as c_x509
from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
from pyhanko.pdf_utils.reader import PdfFileReader
from pyhanko.sign import fields, signers
from pyhanko.sign.ades.api import CAdESSignedAttrSpec
from pyhanko.sign.ades.cades_asn1 import SignaturePolicyId, SignaturePolicyIdentifier
from pyhanko.sign.validation import validate_pdf_signature
from pyhanko_certvalidator import ValidationContext

logging.disable(logging.CRITICAL)
OUT = pathlib.Path("examples/output")
PKI = pathlib.Path("tests/fixtures/pki")
CLI = pathlib.Path("target/debug/telchar")
TIME = datetime.datetime(2026, 12, 1, 12, tzinfo=datetime.timezone.utc)
failed = False

# The names of hash functions are names (Table 237), but pyHanko 0.34 writes
# and expects strings.
read_seeds = fields.SigSeedValueSpec.from_pdf_object.__func__


def from_pdf_object(cls, pdf_dict):
    spec = read_seeds(cls, pdf_dict)
    methods = spec.digest_methods and [m.lstrip("/") for m in spec.digest_methods]
    return dataclasses.replace(spec, digest_methods=methods)


fields.SigSeedValueSpec.from_pdf_object = classmethod(from_pdf_object)
STRINGS = "DigestMethod shall be an array of names"


def check(name, ok):
    global failed
    failed |= not ok
    print("ok  " if ok else "FAIL", name)


def certificate(name):
    return x509.Certificate.load(pem.unarmor((PKI / f"{name}.pem").read_bytes())[2])


def openssl(arguments, **files):
    with tempfile.TemporaryDirectory() as folder:
        paths = {}
        for name, data in files.items():
            paths[name] = str(pathlib.Path(folder) / name)
            pathlib.Path(paths[name]).write_bytes(data)
        words = [paths.get(a[1:], a) if a.startswith("@") else a for a in arguments]
        return subprocess.run(["openssl", *words], capture_output=True).returncode == 0


def telchar(command, pdf, *more):
    with tempfile.TemporaryDirectory() as folder:
        path = pathlib.Path(folder) / "file.pdf"
        path.write_bytes(pdf)
        return subprocess.run([CLI, command, path, *more], capture_output=True, encoding="utf-8").stdout


def ts_verify(data, token):
    return openssl(
        ["ts", "-verify", "-token_in", "-in", "@token", "-data", "@data", "-CAfile", str(PKI / "root.pem"),
         "-untrusted", str(PKI / "ca.pem"), "-attime", str(int(TIME.timestamp()))], data=data, token=token)


def context(lists=()):
    return ValidationContext(
        trust_roots=[certificate("root")], other_certs=[certificate("ca")], moment=TIME, allow_fetching=False,
        crls=list(lists), revocation_mode="soft-fail")


def example():
    path = OUT / "signed-rules.pdf"
    pdf = path.read_bytes()
    reader = PdfFileReader(io.BytesIO(pdf))
    (signature,) = reader.embedded_signatures
    a, b, c, d = signature.sig_object["/ByteRange"]
    contents = bytes(signature.pkcs7_content)
    data = pdf[a : a + b] + pdf[c : c + d]
    end = ["-CAfile", str(PKI / "root.pem"), "-attime", str(int(TIME.timestamp())), "-purpose", "any"]
    arguments = ["cms", "-verify", "-binary", "-inform", "DER", "-in", "@sig", "-content", "@data", "-out", "@out", *end]
    der = asn1_cms.ContentInfo.load(contents).dump()
    check("OpenSSL verifies the signature", openssl(arguments, data=data, sig=der, out=b""))
    check("  and rejects changed data", not openssl(arguments, data=data[:-1], sig=der, out=b""))

    signer = asn1_cms.ContentInfo.load(contents)["content"]["signer_infos"][0]
    attributes = {a["type"].dotted: a["values"] for a in signer["signed_attrs"]}
    archival = attributes["1.2.840.113583.1.1.8"][0]
    lists = [c_x509.load_der_x509_crl(item.dump()) for item in archival["crl"]]
    names = {"Telchar Test CA", "Telchar Test Root"}
    common = c_x509.NameOID.COMMON_NAME
    check("cryptography reads the revocation lists in the signature",
          {one.issuer.get_attributes_for_oid(common)[0].value for one in lists} == names)
    policy = attributes["1.2.840.113549.1.9.16.2.15"][0].chosen
    check("the signature names its policy", policy["sig_policy_id"].dotted == "1.3.6.1.4.1.99999.2"
          and policy["sig_policy_hash"]["digest"].native == hashlib.sha256(b"The rules of the example").digest())
    unsigned = {a["type"].native: a["values"] for a in signer["unsigned_attrs"]}
    value = signer["signature"].native
    check("OpenSSL verifies its time-stamp", ts_verify(value, unsigned["signature_time_stamp_token"][0].dump()))

    dss = reader.root["/DSS"]
    key = hashlib.sha1(contents).hexdigest().upper()
    record = dss["/VRI"]["/" + key]
    check("the record states its time", record["/TU"] == "D:20261201110000Z")
    stamp = record["/TS"].data
    check("OpenSSL verifies its time-stamp", ts_verify(value, stamp))
    info = asn1_cms.ContentInfo.load(stamp)["content"]["encap_content_info"]["content"].parsed
    check("  which has that time", isinstance(info, tsp.TSTInfo) and info["gen_time"].native.hour == 11)

    seeds = signature.seed_value_spec
    flags = fields.SigSeedValFlags
    expected = (
        flags.SUBFILTER | flags.DIGEST_METHOD | flags.V | flags.REASONS | flags.ADD_REV_INFO)
    check("pyHanko reads the flags of the seed values", seeds.flags == expected)
    check("  formats, hash functions and reasons",
          seeds.subfilters == [fields.SigSeedSubFilter.ADOBE_PKCS7_DETACHED]
          and [m.upper() for m in seeds.digest_methods] == ["SHA256", "SHA384", "SHA512"]
          and seeds.reasons == ["Ich beantrage die Aufnahme", "I apply for membership"])
    check("  type, time-stamp and attestations",
          seeds.seed_signature_type.mdp_perm == fields.MDPPerm.FILL_FORMS and seeds.timestamp_required
          and seeds.timestamp_server_url == "https://example.org/tsa"
          and seeds.legal_attestations == ["The note does not change the application."])
    check("  and the certificate", [c.dump() for c in seeds.cert.issuers] == [certificate("root").dump()]
          and seeds.cert.subject_dn.native == {"organization_name": "Telchar Test"}
          and seeds.cert.key_usage[0].must_have_set() == {"digital_signature"})
    status = validate_pdf_signature(signature, context(), context())
    check("pyHanko verifies and trusts the signature", status.intact and status.valid and status.trusted)
    check("  and its time-stamp", status.timestamp_validity.valid and status.timestamp_validity.trusted)
    check("  which follows the seed values", status.seed_value_ok)
    legal = reader.root["/Legal"]
    check("the legal attestation has the numbers",
          (legal["/Annotations"], legal["/Attestation"]) == (2, "The note does not change the application."))

    doc = fitz.open(path)
    check("MuPDF shows the page from the template", [p.get_text().split("\n")[0] for p in doc]
          == ["Aufnahmeantrag", "Anlage"] and not doc.is_repaired)
    text = telchar("signatures", pdf, "--trust", PKI / "root.pem")
    check("Telchar trusts the signature", "valid: yes" in text and "trusted: yes" in text)


def key_pair(name):
    return signers.SimpleSigner.load(str(PKI / f"{name}.key"), str(PKI / f"{name}.pem"),
                                     ca_chain_files=[str(PKI / "ca.pem")])


def sign(pdf, spec, signer="rsa", policy=None, strict=True, **details):
    """Adds a field with seed values; then signs it, unless they forbid it."""
    out = IncrementalPdfFileWriter(io.BytesIO(pdf))
    fields.append_signature_field(out, fields.SigFieldSpec("Feld", seed_value_dict=spec, box=(10, 10, 90, 40)))
    buffer = io.BytesIO()
    out.write(buffer)
    attributes = CAdESSignedAttrSpec(signature_policy_identifier=policy) if policy else None
    meta = signers.PdfSignatureMetadata(field_name="Feld", cades_signed_attr_spec=attributes,
                                        validation_context=context(), **details)
    if not strict:
        # Without the check, as a program that does not know seed values.
        signers.PdfSigner._retrieve_seed_value_spec, kept = (
            lambda *_: None, signers.PdfSigner._retrieve_seed_value_spec)
    try:
        result = signers.sign_pdf(IncrementalPdfFileWriter(io.BytesIO(buffer.getvalue())), meta, key_pair(signer))
    finally:
        if not strict:
            signers.PdfSigner._retrieve_seed_value_spec = kept
    return result.getvalue()


def foreign():
    doc = fitz.open()
    doc.new_page(width=300, height=200)
    base = doc.tobytes()
    flags, cert_flags = fields.SigSeedValFlags, fields.SigCertConstraintFlags
    usage = fields.SigCertKeyUsage.from_sets(must_have={"digital_signature"}, forbidden={"key_cert_sign"})
    subject = certificate("rsa").subject
    spec = fields.SigSeedValueSpec(
        flags=flags.SUBFILTER | flags.DIGEST_METHOD | flags.REASONS,
        subfilters=[fields.SigSeedSubFilter.PADES],
        digest_methods=["SHA384", "SHA256"],
        reasons=["Geprüft", "Freigegeben"],
        seed_signature_type=fields.SeedSignatureType(fields.MDPPerm.ANNOTATE),
        cert=fields.SigCertConstraints(
            flags=cert_flags.ISSUER | cert_flags.SUBJECT_DN | cert_flags.KEY_USAGE | cert_flags.SUBJECT,
            issuers=[certificate("root")], subject_dn=subject, key_usage=[usage],
            subjects=[certificate("rsa"), certificate("p256")]),
    )
    digest = algos.DigestInfo({"digest_algorithm": {"algorithm": "sha256"}, "digest": bytes(32)})
    policy = SignaturePolicyIdentifier(
        {"signature_policy_id": SignaturePolicyId({"sig_policy_id": "1.2.3.4", "sig_policy_hash": digest})})
    good = dict(certify=True, docmdp_permissions=fields.MDPPerm.ANNOTATE, md_algorithm="sha384",
                subfilter=fields.SigSeedSubFilter.PADES)
    follows = sign(base, spec, policy=policy, reason="Geprüft", **good)
    found = telchar("check", follows)
    others = [line for line in found.splitlines() if "signature field" in line and STRINGS not in line]
    check("Telchar finds that a signature of pyHanko follows the seed values", STRINGS in found and not others)
    text = telchar("signatures", follows, "--trust", PKI / "root.pem")
    check("  and trusts it", "trusted: yes" in text)
    for name, options, expected in [
        ("another reason", dict(reason="Egal", **good), "the reason shall be"),
        ("another hash function", dict(reason="Geprüft", **{**good, "md_algorithm": "sha512"}), "the hash function"),
        ("another format",
         dict(reason="Geprüft", **{**good, "subfilter": fields.SigSeedSubFilter.ADOBE_PKCS7_DETACHED}), "the format"),
        ("another type", dict(reason="Geprüft", **{**good, "certify": False}), "a certification signature with P 3"),
        ("another signer", dict(reason="Geprüft", signer="p384", **good), "not one of the listed ones"),
    ]:
        found = telchar("check", sign(base, spec, strict=False, **options))
        check(f"  and reports {name}", expected in found)


example()
foreign()
sys.exit(failed)
