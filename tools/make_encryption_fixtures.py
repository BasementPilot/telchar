"""Generates tests/fixtures/encryption (development tool).

The files are encrypted by pypdf and MuPDF, independently of Telchar, with
the user password "user" and the owner password "owner" unless noted. Printing
and copying are the only permissions.

Run from the repository root: python -I tools/make_encryption_fixtures.py
"""
import io
import os

import fitz
from pypdf import PdfReader, PdfWriter
from pypdf.constants import UserAccessPermissions as P
from pypdf.generic import ArrayObject, ByteStringObject, DecodedStreamObject, NameObject, NumberObject

OUT = "tests/fixtures/encryption/"
CONTENT = b"0.2 0.4 0.6 rg 10 10 80 80 re f % secret content"
TITLE = "Geheime Übersicht"


def document():
    writer = PdfWriter()
    page = writer.add_blank_page(100, 100)
    stream = DecodedStreamObject()
    stream.set_data(CONTENT)
    page[NameObject("/Contents")] = writer._add_object(stream)
    page[NameObject("/CropBox")] = ArrayObject(NumberObject(n) for n in (0, 0, 100, 100))
    writer.add_metadata({"/Title": TITLE})
    return writer


def with_pypdf(name, algorithm, user="user", owner="owner", identifier=True):
    writer = document()
    if not identifier:
        writer._compute_document_identifier = lambda: ByteStringObject(b"")
    allowed = P.PRINT | P.EXTRACT | P.R7 | P.R8 | P.EXTRACT_TEXT_AND_GRAPHICS | P.PRINT_TO_REPRESENTATION
    for bit in range(13, 33):
        allowed |= 1 << (bit - 1)
    writer.encrypt(user, owner, permissions_flag=P(allowed), algorithm=algorithm)
    out = io.BytesIO()
    writer.write(out)
    data = out.getvalue()
    if not identifier:
        # The key was derived from an empty identifier; now hide the entry.
        assert data.count(b"/ID ") == 1
        data = data.replace(b"/ID ", b"/XX ")
    with open(OUT + f"pypdf-{name}.pdf", "wb") as f:
        f.write(data)


def with_mupdf(name, method, user="user", owner="owner"):
    plain = io.BytesIO()
    document().write(plain)
    permissions = fitz.PDF_PERM_PRINT | fitz.PDF_PERM_COPY | fitz.PDF_PERM_PRINT_HQ | fitz.PDF_PERM_ACCESSIBILITY
    fitz.open(stream=plain.getvalue(), filetype="pdf").save(
        OUT + f"mupdf-{name}.pdf", encryption=method, user_pw=user, owner_pw=owner, permissions=permissions
    )


os.makedirs(OUT, exist_ok=True)
for name, algorithm in [("rc4-40", "RC4-40"), ("rc4-128", "RC4-128"), ("aes-128", "AES-128"), ("aes-256", "AES-256")]:
    with_pypdf(name, algorithm)
for name, method in [
    ("rc4-40", fitz.PDF_ENCRYPT_RC4_40),
    ("rc4-128", fitz.PDF_ENCRYPT_RC4_128),
    ("aes-128", fitz.PDF_ENCRYPT_AES_128),
    ("aes-256", fitz.PDF_ENCRYPT_AES_256),
]:
    with_mupdf(name, method)
# No user password, and a password that SASLprep would change.
with_pypdf("no-user-password", "AES-256", user="")
with_pypdf("unprepared-password", "AES-256", user="Ⅸ pässe")
# An earlier file without file identifier, on which the key would depend.
with_pypdf("no-id", "AES-128", identifier=False)

for name in sorted(os.listdir(OUT)):
    reader = PdfReader(OUT + name)
    for password in ("user", "", "Ⅸ pässe"):
        if reader.decrypt(password):
            break
    assert reader.pages[0].get_contents().get_data().strip() == CONTENT, name
    assert reader.metadata.title == TITLE, name
    e = reader.trailer["/Encrypt"]
    print(name, os.path.getsize(OUT + name), {k: e[k] for k in ("/V", "/R", "/P")}, e.get("/CF"), e.get("/Length"))
