"""Independent check of the collection and wrapper examples with pypdf and
MuPDF (development tool only). The readers list and extract the files; the
rules of 12.3.5, 7.11.6 and 7.6.7 are checked here on the objects that pypdf
reads, because the readers do not interpret them.

usage: python -I tools/verify_collections.py
"""
import io

import fitz
from pypdf import PdfReader

COLLECTION = "examples/output/collection.pdf"
WRAPPER = "examples/output/wrapper.pdf"


def name_tree(node):
    node = node.get_object()
    names = node.get("/Names", [])
    for key, value in zip(names[::2], names[1::2]):
        yield key, value
    for kid in node.get("/Kids", []):
        yield from name_tree(kid)


def folders_of(ref, parent, path, out):
    """Follows Child and Next, and returns the paths by ID."""
    while ref is not None:
        folder = ref.get_object()
        assert folder["/Type"] == "/Folder" and folder["/ID"] not in out
        if parent is None:
            assert "/Parent" not in folder and "/Next" not in folder
        else:
            assert folder.raw_get("/Parent").idnum == parent.idnum
        here = f"{path}/{folder['/Name']}" if path else folder["/Name"]
        out[folder["/ID"]] = (here, folder)
        if "/Child" in folder:
            folders_of(folder.raw_get("/Child"), ref, here, out)
        ref = folder.raw_get("/Next") if "/Next" in folder else None
    return out


def check_collection():
    reader = PdfReader(COLLECTION)
    root = reader.trailer["/Root"]
    collection = root["/Collection"]
    schema = {k: v.get_object() for k, v in collection["/Schema"].items() if k != "/Type"}
    order = sorted(schema, key=lambda k: schema[k]["/O"])
    assert order == ["/name", "/state", "/version", "/received", "/modified", "/size"], order
    subtypes = [schema[k]["/Subtype"] for k in order]
    assert subtypes == ["/F", "/S", "/N", "/D", "/ModDate", "/Size"], subtypes
    assert schema["/size"]["/V"].value is False and schema["/state"]["/E"].value is True
    assert collection["/View"] == "/C" and collection["/Navigator"]["/Layout"] == ["/Tree", "/D"]
    assert collection["/Sort"]["/S"] == ["/modified", "/name"]
    assert [a.value for a in collection["/Sort"]["/A"]] == [False, True]
    assert (collection["/Split"]["/Direction"], collection["/Split"]["/Position"]) == ("/V", 35)

    folders = folders_of(collection.raw_get("/Folders"), None, "", {})
    paths = {number: path for number, (path, _) in folders.items()}
    assert paths == {0: "Project", 1: "Project/Plans", 2: "Project/Mails", 3: "Project/Mails/2025"}, paths
    low, high = folders[0][1]["/Free"]
    assert not any(low <= number <= high for number in folders)
    assert folders[1][1]["/CI"]["/state"] == "open"

    files = dict(name_tree(root["/Names"]["/EmbeddedFiles"]))
    assert collection["/D"] in files
    where = {}
    for key, specification in files.items():
        number, name = key[1:].split(">", 1)
        specification = specification.get_object()
        assert key[0] == "<" and specification["/UF"] == name
        where[f"{paths[int(number)]}/{name}"] = specification
    expected = ["Project/Costs.csv", "Project/Mails/2025/Grüße.txt", "Project/Mails/Lunch.txt",
                "Project/Plans/Schedule.pdf"]
    assert sorted(where) == expected, sorted(where)
    item = where["Project/Mails/Lunch.txt"]["/CI"]
    assert (item["/state"]["/P"], item["/state"]["/D"]) == ("✓ ", "answered")
    assert item["/received"].startswith("D:20260705090000")
    assert where["Project/Plans/Schedule.pdf"]["/CI"]["/version"] == 3

    doc = fitz.open(COLLECTION)
    # PyMuPDF garbles names with PDFDocEncoding letters outside of ASCII, which
    # pypdf reads correctly; those are only counted here.
    names = doc.embfile_names()
    assert len(names) == len(files)
    assert [n for n in names if n.isascii()] == [str(k) for k in files if str(k).isascii()], names
    data = {name.split(">", 1)[1]: doc.embfile_get(index) for index, name in enumerate(names)}
    assert "Frohes Fest!".encode() in data.values()
    assert data["Lunch.txt"] == b"Let's have lunch on Friday!"
    inner = fitz.open(stream=data["Schedule.pdf"])
    assert "Everything will be ready" in inner[0].get_text()
    thumb = int(doc.xref_get_key(where["Project/Plans/Schedule.pdf"].indirect_reference.idnum, "Thumb")[1].split()[0])
    pixmap = fitz.Pixmap(doc, thumb)
    assert (pixmap.width, pixmap.height, pixmap.pixel(3, 3)) == (32, 45, (70, 160, 90))


def check_wrapper():
    reader = PdfReader(WRAPPER)
    assert not reader.is_encrypted
    root = reader.trailer["/Root"]
    files = list(name_tree(root["/Names"]["/EmbeddedFiles"]))
    assert len(files) == 1
    key, specification = files[0]
    collection = root["/Collection"]
    assert (collection["/D"], collection["/View"]) == (key, "/H")
    assert [f.idnum for f in root["/AF"]] == [specification.idnum]
    specification = specification.get_object()
    assert specification["/AFRelationship"] == "/EncryptedPayload"
    assert specification["/EP"]["/Subtype"] == "/Standard" and "Standard" in specification["/UF"]
    data = specification["/EF"]["/F"].get_data()
    inner = PdfReader(io.BytesIO(data))
    assert inner.is_encrypted and inner.decrypt("wrong") == 0 and inner.decrypt("secret") != 0
    assert "This page was encrypted." in inner.pages[0].extract_text()
    doc = fitz.open(WRAPPER)
    assert "This document is protected" in doc[0].get_text()


check_collection()
check_wrapper()
assert not fitz.TOOLS.mupdf_warnings()
print("collection, folders, files and the encrypted payload are correct")
