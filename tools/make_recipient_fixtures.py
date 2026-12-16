"""Generates tests/fixtures/encryption/pyhanko-*.pdf (development tool).

The files are encrypted by pyHanko, independently of Telchar, for the holders
of certificates in tests/fixtures/pki. Printing and copying are the only
permissions of the recipient, except in "several".

Run from the repository root: python -I tools/make_recipient_fixtures.py
"""
import io

from asn1crypto import pem, x509
from pyhanko.pdf_utils import generic, writer
from pyhanko.pdf_utils.crypt import CryptFilterConfiguration, PubKeySecurityHandler, SecurityHandlerVersion as V
from pyhanko.pdf_utils.crypt.permissions import PubKeyPermissions as P
from pyhanko.pdf_utils.crypt.pubkey import (
    DEFAULT_CRYPT_FILTER, PubKeyAdbeSubFilter, PubKeyAESCryptFilter, RecipientEncryptionPolicy,
    SimpleEnvelopeKeyDecrypter)
from pyhanko.pdf_utils.reader import PdfFileReader

PKI = "tests/fixtures/pki/"
OUT = "tests/fixtures/encryption/pyhanko-"
CONTENT = b"0.2 0.4 0.6 rg 10 10 80 80 re f % secret content"
TITLE = "Geheime Übersicht"
PRINT_AND_COPY = P.ALLOW_PRINTING | P.ALLOW_CONTENT_EXTRACTION | P.ALLOW_ASSISTIVE_TECHNOLOGY | P.ALLOW_HIGH_QUALITY_PRINTING
PRINT_AND_COPY |= P.TOLERATE_MISSING_PDF_MAC


def certificate(name):
    return x509.Certificate.load(pem.unarmor(open(PKI + name + ".pem", "rb").read())[2])


def document():
    n = generic.NameObject
    w = writer.PdfFileWriter(stream_xrefs=False)
    content = w.add_object(generic.StreamObject(stream_data=CONTENT))
    box = generic.ArrayObject([generic.NumberObject(v) for v in (0, 0, 100, 100)])
    page = generic.DictionaryObject({n("/Type"): n("/Page"), n("/MediaBox"): box, n("/CropBox"): box,
                                     n("/Contents"): content, n("/Resources"): generic.DictionaryObject()})
    w.insert_page(generic.DictionaryObject(page))
    info = generic.DictionaryObject({n("/Title"): generic.pdf_string(TITLE)})
    w.set_info(w.add_object(info))
    metadata = generic.StreamObject({n("/Type"): n("/Metadata"), n("/Subtype"): n("/XML")}, stream_data=b"<xmp/>")
    w.root[n("/Metadata")] = w.add_object(metadata)
    return w


def save(name, handler, *, replace=None, key="to-rsa", change=lambda w: None):
    w = document()
    w._assign_security_handler(handler)
    change(w)
    out = io.BytesIO()
    w.write(out)
    data = out.getvalue()
    if replace:
        assert data.count(replace[0]) == 1
        data = data.replace(*replace)
    with open(OUT + name + ".pdf", "wb") as f:
        f.write(data)
    # pyHanko has to read it as well.
    source = KEYS[key]
    reader = PdfFileReader(io.BytesIO(data), strict=False)
    reader.decrypt_pubkey(SimpleEnvelopeKeyDecrypter.load(PKI + source, PKI + key + ".pem"))
    assert reader.trailer["/Info"]["/Title"] == TITLE, name
    print(name, len(data))


KEYS = {"to-rsa": "rsa.key", "to-p256": "p256.key", "to-p384": "p384.key"}


def build(certificates=("to-rsa",), **options):
    options.setdefault("perms", PRINT_AND_COPY)
    options.setdefault("pdf_mac", False)
    return PubKeySecurityHandler.build_from_certs([certificate(c) for c in certificates], **options)


s4 = {"use_crypt_filters": False}
save("s4-rc4-40", build(version=V.RC4_40, keylen_bytes=5, **s4))
save("s4-rc4-128", build(version=V.RC4_LONGER_KEYS, **s4))
save("s3-rc4-128", build(version=V.RC4_LONGER_KEYS, **s4), replace=(b"adbe.pkcs7.s4", b"adbe.pkcs7.s3"))
save("rc4-128", build(version=V.RC4_OR_AES128, use_aes=False))
save("aes-128", build(version=V.RC4_OR_AES128))
save("aes-128-plain-metadata", build(version=V.RC4_OR_AES128, encrypt_metadata=False))
save("aes-256", build())
save("aes-256-plain-metadata", build(encrypt_metadata=False))
save("aes-256-oaep", build(policy=RecipientEncryptionPolicy(prefer_oaep=True)))
save("aes-256-mac", build(pdf_mac=True))
save("aes-256-gcm", build(version=V.AES_GCM))
# pyHanko looks for keyEncipherment also with elliptic curves, which RFC 5753
# 7.1 does not ask for.
any_usage = RecipientEncryptionPolicy(ignore_key_usage=True)
several = build(("to-p256",), policy=any_usage)
several.add_recipients([certificate("to-rsa"), certificate("to-p384")], perms=P.allow_everything(), policy=any_usage)
save("several", several, key="to-p256")


# One stream has a filter with other recipients.
def special(w):
    stream = generic.StreamObject({generic.pdf_name("/Special"): generic.BooleanObject(True)},
                                  stream_data=b"for p384 only")
    stream.add_crypt_filter(name=generic.pdf_name("/Other"), handler=w.security_handler)
    w.add_object(stream)


default = PubKeyAESCryptFilter(keylen=32, acts_as_default=True)
other = PubKeyAESCryptFilter(keylen=32)
filters = CryptFilterConfiguration({DEFAULT_CRYPT_FILTER: default, generic.pdf_name("/Other"): other},
                                   default_stream_filter=DEFAULT_CRYPT_FILTER, default_string_filter=DEFAULT_CRYPT_FILTER)
both = PubKeySecurityHandler(V.AES256, PubKeyAdbeSubFilter.S5, 32, crypt_filter_config=filters)
default.add_recipients([certificate("to-rsa"), certificate("to-p384")], perms=PRINT_AND_COPY, policy=any_usage)
other.add_recipients([certificate("to-p384")], policy=any_usage)
save("two-filters", both, change=special, key="to-p384")
