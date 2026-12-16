"""Checks the encrypted examples with other implementations (development tool).

- encrypted.pdf (AES-256-CBC): MuPDF and pypdf open it with both passwords,
  refuse a wrong one and find the expected contents and permissions.
- encrypted-gcm.pdf (AES-256-GCM): neither supports ISO/TS 32003. This tool
  contains its own implementation of the password algorithms, decrypts every
  string and stream with the AES-GCM of the `cryptography` package, writes a
  plain file and compares its rendering with that of encrypted.pdf.
- encrypted-recipients.pdf (certificates, 7.6.5): pyHanko opens it with both
  keys, checks the MAC and finds the expected permissions and contents.
  OpenSSL decrypts the CMS objects, from which this tool derives the file
  encryption key, which has to decrypt a string.

With file names as arguments, only opens those with MuPDF and pypdf.

Run from the repository root: python -I tools/verify_encryption.py
"""
import hashlib
import io
import re
import subprocess
import sys

import fitz
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from pyhanko.pdf_utils.crypt import AuthStatus
from pyhanko.pdf_utils.crypt.permissions import PubKeyPermissions
from pyhanko.pdf_utils.crypt.pubkey import SimpleEnvelopeKeyDecrypter
from pyhanko.pdf_utils.reader import PdfFileReader
from pyhanko.pdf_utils.writer import copy_into_new_writer
from pypdf import PdfReader

OUT = "examples/output/"
TEXT = "Streng geheim"
failed = False


def check(name, ok):
    global failed
    failed |= not ok
    print("ok  " if ok else "FAIL", name)


def open_with_others(path, access):
    """`access` maps passwords to MuPDF's result: 2 user, 4 owner, 0 wrong."""
    for password, expected in access.items():
        fitz.TOOLS.reset_mupdf_warnings()
        doc = fitz.open(path)
        check(f"MuPDF {path} {password!r}: access {expected}", doc.authenticate(password) == expected)
        if expected:
            page = doc[0]
            check("  text", TEXT in page.get_text())
            check("  link", page.get_links()[0]["uri"] == "https://example.com/geheim")
            check("  outline", doc.get_toc()[0][1] == "Geheimes Kapitel")
            check("  no warnings or repair", not fitz.TOOLS.mupdf_warnings() and not doc.is_repaired)
            check("  metadata", "Encrypted example" in doc.get_xml_metadata())
        reader = PdfReader(path, strict=True)
        result = int(reader.decrypt(password))
        check(f"pypdf {path} {password!r}", result == {2: 1, 4: 2, 0: 0}[expected])
        if expected:
            check("  text", TEXT in reader.pages[0].extract_text())
            check("  outline", reader.outline[0].title == "Geheimes Kapitel")
    return doc


def aes_cbc(key, iv, data, encrypt):
    cipher = Cipher(algorithms.AES(key), modes.CBC(iv))
    c = cipher.encryptor() if encrypt else cipher.decryptor()
    return c.update(data) + c.finalize()


def hash_2b(password, salt, user):
    k = hashlib.sha256(password + salt + user).digest()
    n = 0
    while True:
        e = aes_cbc(k[:16], k[16:32], (password + k + user) * 64, True)
        k = [hashlib.sha256, hashlib.sha384, hashlib.sha512][int.from_bytes(e[:16], "big") % 3](e).digest()
        n += 1
        if n >= 64 and e[-1] <= n - 32:
            return k[:32]


def file_key(d, password, owner):
    o, u = d["O"], d["U"]
    entry, user, wrapped = (o, u, d["OE"]) if owner else (u, b"", d["UE"])
    if hash_2b(password, entry[32:40], user) != entry[:32]:
        return None
    return aes_cbc(hash_2b(password, entry[40:48], user), bytes(16), wrapped, False)


class Name(str):
    pass


class Ref(int):
    pass


TOKEN = re.compile(
    rb"\s*(?:(?P<ref>\d+) 0 R\b|(?P<dict><<)|(?P<end>>>|\])|(?P<array>\[)|<(?P<hex>[0-9A-Fa-f\s]*)>|(?P<lit>\()"
    rb"|/(?P<name>[^\s()<>\[\]{}/%]*)|(?P<word>[^\s()<>\[\]{}/%]+))"
)
ESCAPES = {b"n": b"\n", b"r": b"\r", b"t": b"\t", b"b": b"\b", b"f": b"\f"}


def literal(data, at):
    """The bytes of a literal string that starts after its parenthesis (7.3.4.2)."""
    out, depth = bytearray(), 1
    while True:
        c = data[at : at + 1]
        at += 1
        if c == b"\\":
            octal = re.compile(rb"[0-7]{1,3}").match(data, at)
            if octal:
                out.append(int(octal[0], 8) & 255)
                at = octal.end()
            else:
                c = data[at : at + 1]
                at += 1
                out += b"" if c == b"\n" else ESCAPES.get(c, c)
            continue
        depth += {b"(": 1, b")": -1}.get(c, 0)
        if depth == 0:
            return bytes(out), at
        out += c


def parse(data, at):
    """A PDF object and the position after it; enough for files of Telchar."""
    m = TOKEN.match(data, at)
    at = m.end()
    if m["ref"]:
        return Ref(m["ref"]), at
    if m["end"]:
        return None, at
    if m["dict"] or m["array"]:
        items = []
        while TOKEN.match(data, at)["end"] is None:
            item, at = parse(data, at)
            items.append(item)
        at = TOKEN.match(data, at).end()
        return (dict(zip(items[::2], items[1::2])) if m["dict"] else items), at
    if m["hex"] is not None:
        return bytes.fromhex(m["hex"].decode()), at
    if m["lit"]:
        return literal(data, at)
    if m["name"] is not None:
        return Name(m["name"].decode("latin-1")), at
    return m["word"], at  # numbers and keywords, unchanged


def serialize(o):
    if isinstance(o, dict):
        return b"<<" + b" ".join(b"/" + k.encode("latin-1") + b" " + serialize(v) for k, v in o.items()) + b">>"
    if isinstance(o, list):
        return b"[" + b" ".join(map(serialize, o)) + b"]"
    if isinstance(o, Name):
        return b"/" + o.encode("latin-1")
    if isinstance(o, Ref):
        return b"%d 0 R" % o
    return b"<" + o.hex().encode() + b">" if isinstance(o, String) else o


class String(bytes):
    """A decrypted string, as opposed to a number or keyword."""


def decrypt_gcm(path):
    data = open(path, "rb").read()
    table = int(data[data.rindex(b"startxref") + 9 :].split()[0])
    trailer, _ = parse(data, data.index(b"trailer", table) + 7)
    objects = {}
    for m in re.finditer(rb"(\d{10}) (\d{5}) n", data[table:]):
        at = int(m[1])
        head = re.compile(rb"(\d+) 0 obj").match(data, at)
        objects[int(head[1])] = head.end()
    d, _ = parse(data, objects[trailer["Encrypt"]])
    check("V 6, R 7, AESV4", (d["V"], d["R"], d["CF"]["StdCF"]["CFM"]) == (b"6", b"7", "AESV4"))
    keys = [file_key(d, b"user", False), file_key(d, b"owner", True)]
    check("both passwords give the same file key", keys[0] is not None and keys[0] == keys[1])
    check("a wrong password gives none", file_key(d, b"wrong", False) is None and file_key(d, b"user", True) is None)
    perms = Cipher(algorithms.AES(keys[0]), modes.ECB()).decryptor().update(d["Perms"])
    check("Perms", perms[8:12] == b"Tadb" and int.from_bytes(perms[:4], "little", signed=True) == int(d["P"]))

    gcm, vectors = AESGCM(keys[0]), []

    def open_sealed(blob):
        vectors.append(blob[:12])
        return gcm.decrypt(blob[:12], blob[12:], None)  # raises InvalidTag

    def walk(at):
        """Like parse, but decrypts strings."""
        m = TOKEN.match(data, at)
        if m["dict"] or m["array"]:
            items, at = [], m.end()
            while TOKEN.match(data, at)["end"] is None:
                item, at = walk(at)
                items.append(item)
            at = TOKEN.match(data, at).end()
            return (dict(zip(items[::2], items[1::2])) if m["dict"] else items), at
        value, at = parse(data, at)
        return (String(open_sealed(value)) if m["lit"] or m["hex"] is not None else value), at

    out, offsets = bytearray(b"%PDF-2.0\n"), {}
    for number, at in sorted(objects.items()):
        if number == trailer["Encrypt"]:
            continue
        offsets[number] = len(out)
        value, at = walk(at)
        out += b"%d 0 obj\n" % number
        start = re.compile(rb"\s*stream\r?\n").match(data, at)
        if start:
            stream = open_sealed(data[start.end() : start.end() + int(value["Length"])])
            value["Length"] = b"%d" % len(stream)
            out += serialize(value) + b"\nstream\n" + stream + b"\nendstream"
        else:
            out += serialize(value)
        out += b"\nendobj\n"
    start = len(out)
    out += b"xref\n0 1\n0000000000 65535 f \n"
    for number, offset in offsets.items():
        out += b"%d 1\n%010d 00000 n \n" % (number, offset)
    out += b"trailer\n<</Size %d/Root %d 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (max(objects) + 1, trailer["Root"], start)
    check(f"{len(vectors)} strings and streams are authentic", len(vectors) > 5)
    check("no initialization vector is repeated", len(set(vectors)) == len(vectors))
    return bytes(out)


if len(sys.argv) > 1:
    for path in sys.argv[1:]:
        open_with_others(path, {"user": 2, "owner": 4, "wrong": 0})
    sys.exit(failed)

doc = open_with_others(OUT + "encrypted.pdf", {"wrong": 0, "owner": 4, "user": 2})
check("permissions", bool(doc.permissions & fitz.PDF_PERM_PRINT) and not doc.permissions & fitz.PDF_PERM_MODIFY)
data = open(OUT + "encrypted.pdf", "rb").read()
check("metadata is readable without password", b"Encrypted example" in data)
check("contents are not", b"geheim" not in data.lower())
plain = decrypt_gcm(OUT + "encrypted-gcm.pdf")
other = fitz.open(stream=plain, filetype="pdf")
check("decrypted GCM file: text", TEXT in other[0].get_text())
check("same rendering", other[0].get_pixmap().samples == doc[0].get_pixmap().samples)

path, pki = OUT + "encrypted-recipients.pdf", "tests/fixtures/pki/"
data = open(path, "rb").read()
check("recipients: contents are not readable", b"geheim" not in data.lower() and b"Encrypted example" not in data)
for key, name, limited in [("rsa", "to-rsa", True), ("p256", "to-p256", False)]:
    reader = PdfFileReader(io.BytesIO(data))
    result = reader.decrypt_pubkey(SimpleEnvelopeKeyDecrypter.load(pki + key + ".key", pki + name + ".pem"))
    allowed = result.permission_flags
    check(f"pyHanko opens it with the {key} key", result.status in (AuthStatus.USER, AuthStatus.OWNER))
    # decrypt_pubkey fails if the MAC is wrong.
    check("  MAC", reader.security_handler.pdf_mac_enabled)
    check("  permissions", bool(allowed & PubKeyPermissions.ALLOW_PRINTING) and limited == (
        not allowed & PubKeyPermissions.ALLOW_ENCRYPTION_CHANGE) == (
        not allowed & PubKeyPermissions.ALLOW_MODIFICATION_GENERIC))
    out = io.BytesIO()
    copied = copy_into_new_writer(reader)
    copied.security_handler = copied._encrypt = None
    copied.write(out)
    other = fitz.open(stream=out.getvalue(), filetype="pdf")
    check("  same rendering", other[0].get_pixmap().samples == doc[0].get_pixmap().samples)

table = int(data[data.rindex(b"startxref") + 9 :].split()[0])
trailer, _ = parse(data, data.index(b"trailer", table) + 7)
at = {int(m[1]): m.end() for m in re.finditer(rb"(?m)^(\d+) 0 obj", data)}
d, _ = parse(data, at[trailer["Encrypt"]])
recipients = d["CF"]["DefaultCryptFilter"]["Recipients"]
for cms, key, name in [(recipients[0], "rsa", "to-rsa"), (recipients[1], "p256", "to-p256")]:
    command = ["openssl", "cms", "-decrypt", "-inform", "DER", "-inkey", pki + key + ".key", "-recip", pki + name + ".pem"]
    content = subprocess.run(command, input=cms, capture_output=True).stdout
    check(f"OpenSSL decrypts the object for {key}", len(content) == 24)
    file_key_ = hashlib.sha256(content[:20] + b"".join(recipients)).digest()
    for start in at.values():
        head, end = parse(data, start)
        stream = re.compile(rb"\s*stream\r?\n").match(data, end)
        if stream:
            break
    body = data[stream.end() : stream.end() + int(head["Length"])]
    text = aes_cbc(file_key_, body[:16], body[16:], False)
    check("  its seed gives the file encryption key", 1 <= text[-1] <= 16 and text.endswith(bytes([text[-1]]) * text[-1]))
sys.exit(failed)
