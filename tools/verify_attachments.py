"""Independent check of the attachments example (development tool only).

pypdf and MuPDF read the embedded files, their parameters, associations and
annotations; hashlib checks the checksums. In the second file only the
attachments are encrypted: pypdf has to find everything else readable without
decryption.

usage: python -I tools/verify_attachments.py
"""
import hashlib
import zlib

import fitz
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from pypdf import PdfReader
from pypdf._encryption import AlgV5
from pypdf.generic import StreamObject

CSV = b"Q1,120\nQ2,180\nQ3,90\nQ4,240\n"
NOTES = "Alle Werte in tausend Euro.\n".encode()
FILES = {"chart.csv": ("chart.csv", CSV), "notes": ("Erläuterungen.txt", NOTES)}


def names(tree):
    items = tree.get("/Names", [])
    yield from zip(items[::2], items[1::2])
    for kid in tree.get("/Kids", []):
        yield from names(kid.get_object())


def plain(path):
    reader = PdfReader(path, strict=True)
    catalog = reader.trailer["/Root"]
    found = {}
    for name, value in names(catalog["/Names"]["/EmbeddedFiles"]):
        found[name] = spec = value.get_object()
        stream = spec["/EF"]["/F"].get_object()
        filename, data = FILES[name]
        assert spec["/UF"] == filename and spec["/Type"] == "/Filespec"
        assert stream.get_data() == data and stream["/Params"]["/Size"] == len(data)
        assert stream["/Params"]["/CheckSum"].original_bytes == hashlib.md5(data).digest()
        assert stream["/Params"]["/ModDate"].startswith("D:20260701120000")
    assert found.keys() == FILES.keys()
    assert found["chart.csv"]["/AFRelationship"] == "/Data" and found["notes"]["/AFRelationship"] == "/Supplement"
    assert found["chart.csv"]["/EF"]["/F"]["/Subtype"] == "/text/csv"
    assert [f.get_object() for f in catalog["/AF"]] == [found["notes"]]
    figures = [o for o in map(reader.get_object, range(1, reader.trailer["/Size"]))
               if isinstance(o, dict) and o.get("/S") == "/Figure"]
    assert [f.get_object() for f in figures[0]["/AF"]] == [found["chart.csv"]]

    doc = fitz.open(path)
    assert sorted(doc.embfile_names()) == sorted(FILES)
    for name, (filename, data) in FILES.items():
        assert doc.embfile_get(name) == data
        # PyMuPDF returns the UTF-8 bytes of names as if they were Latin-1.
        assert doc.embfile_info(name)["ufilename"].encode("latin-1").decode() == filename
    page = doc[0]
    annotations = list(page.annots())
    assert [a.type[1] for a in annotations] == ["FileAttachment"] * 2
    assert [a.get_file() for a in annotations] == [CSV, NOTES]
    # The icons are drawn: hiding the annotations changes their places only.
    with_icons, without = page.get_pixmap(), page.get_pixmap(annots=False)
    changed = [(x, y) for y in range(with_icons.height) for x in range(with_icons.width)
               if with_icons.pixel(x, y) != without.pixel(x, y)]
    rects = [a.rect for a in annotations]
    for rect in rects:
        assert sum(rect.contains(fitz.Point(*p)) for p in changed) > 20, "icon"
    assert all(any((r + (-1, -1, 1, 1)).contains(fitz.Point(*p)) for r in rects) for p in changed)


def encrypted(path):
    reader = PdfReader(path, strict=True)
    encrypt = reader.trailer["/Encrypt"]
    assert encrypt["/StmF"] == encrypt["/StrF"] == "/Identity" and encrypt["/EFF"] == "/StdCF"
    assert encrypt["/EncryptMetadata"].value is False
    reader._encryption = None  # Read the file as it is.
    hidden = 0
    for number in range(1, reader.trailer["/Size"]):
        value = reader.get_object(number)
        if isinstance(value, StreamObject):
            raw = value._data
            if value.get("/Type") == "/EmbeddedFile":
                assert len(raw) % 16 == 0 and not raw.startswith(b"x")
                hidden += 1
            elif value.get("/Filter") == "/FlateDecode":
                zlib.decompress(raw)
    assert hidden == len(FILES)
    assert b"Quarterly report" in reader.trailer["/Root"]["/Metadata"].get_object().get_data()

    doc = fitz.open(path)
    assert doc.needs_pass and not doc.authenticate("wrong") and doc.authenticate("geheim")
    assert not doc.is_repaired
    assert doc[0].get_text().startswith("Quarterly report")
    # MuPDF 1.27 ignores EFF and returns the encrypted bytes. The password
    # algorithm is therefore that of pypdf, the cipher that of `cryptography`.
    key = AlgV5.verify_user_password(6, b"geheim", *(encrypt[k].original_bytes for k in ("/U", "/UE")))
    for name, value in names(reader.trailer["/Root"]["/Names"]["/EmbeddedFiles"]):
        stream = value.get_object()["/EF"]["/F"].get_object()
        assert doc.embfile_get(name) == stream._data
        decryptor = Cipher(algorithms.AES(key), modes.CBC(stream._data[:16])).decryptor()
        padded = decryptor.update(stream._data[16:]) + decryptor.finalize()
        data = padded[:-padded[-1]]
        if stream.get("/Filter") == "/FlateDecode":
            data = zlib.decompress(data)
        assert data == FILES[name][1]


plain("examples/output/attachments.pdf")
encrypted("examples/output/attachments-encrypted.pdf")
print("ok   attachments")
