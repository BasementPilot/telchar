"""Independent check of the document-data example (development tool only):
XMP with an XML parser, entries with pypdf, the file with qpdf if it is
installed, and the pages and the template with MuPDF and, if it is installed,
PDFium.

usage: python -I tools/verify_document_data.py
"""
import json
import pathlib
import shutil
import subprocess
import xml.etree.ElementTree as ET

import pymupdf
import pypdf
from pypdf.generic import ArrayObject, NameObject, NumberObject

PATH = "examples/output/document-data.pdf"
QPDF = shutil.which("qpdf") or next(iter(pathlib.Path("C:/Program Files").glob("qpdf*/bin/qpdf.exe")), None)
RDF = "{http://www.w3.org/1999/02/22-rdf-syntax-ns#}"
DC = "{http://purl.org/dc/elements/1.1/}"
XMP = "{http://ns.adobe.com/xap/1.0/}"
OWN = "{https://example.org/ns/catalogue/}"
LANG = "{http://www.w3.org/XML/1998/namespace}lang"


def packet(stream):
    """The properties of a metadata stream, by qualified name."""
    stream = stream.get_object()
    stream = getattr(stream, "stream", stream)
    assert (stream["/Type"], stream["/Subtype"]) == ("/Metadata", "/XML")
    assert "/Filter" not in stream, "readable for programs that do not know PDF (14.3.2)"
    data = stream.get_data()
    assert data.startswith(b"<?xpacket begin=") and data.rstrip().endswith(b"?>")
    found = {}
    for description in ET.fromstring(data.decode("utf-8")).iter(RDF + "Description"):
        if description.get(RDF + "about") is not None:
            for child in description:
                assert child.tag not in found, child.tag
                found[child.tag] = child
    return found


def alternatives(element):
    return {item.get(LANG): item.text for item in element.find(RDF + "Alt")}


def names(tree):
    """All entries of a name tree; the limits are right."""
    tree = tree.get_object()
    found = []
    for kid in tree.get("/Kids", []):
        part = names(kid)
        assert list(kid.get_object()["/Limits"]) == [part[0][0], part[-1][0]]
        found += part
    entries = tree.get("/Names", [])
    return found + list(zip(entries[::2], entries[1::2]))


def entries():
    reader = pypdf.PdfReader(PATH)
    root = reader.trailer["/Root"]
    assert reader.xmp_metadata.dc_title == {"x-default": "Catalogue <2026> & more"}
    assert reader.xmp_metadata.dc_creator == ["BasementPilot"]
    xmp = packet(root.raw_get("/Metadata"))
    size = xmp[OWN + "Size"]
    size = size.find(RDF + "Description") if size.find(RDF + "Description") is not None else size
    assert {c.tag.removeprefix(OWN): c.text for c in size} == {"Width": "148", "Height": "210", "Unit": "mm"}
    editors = [
        (item.find(f".//{RDF}value").text, item.find(f".//{OWN}Role").text)
        for item in xmp[OWN + "Editors"].find(RDF + "Bag")
    ]
    assert editors == [("Jane Example", "text"), ("Jörg Muster", "images")], editors
    assert xmp[XMP + "CreateDate"].text == "2026-12-15T09:00:00Z"
    assert reader.metadata["/CreationDate"].startswith("D:20261215090000"), "14.3.4: the same date"
    assert root["/Lang"] == "en-GB"

    # 14.3.2: objects with metadata of their own.
    first, second = reader.pages
    assert alternatives(packet(first["/Metadata"])[DC + "description"]) == {"x-default": "The cover"}
    images = [x.get_object() for x in first["/Resources"]["/XObject"].values()]
    images = [x for x in images if x["/Subtype"] == "/Image"]
    assert alternatives(packet(images[0]["/Metadata"])[DC + "title"]) == {"x-default": "Test chart", "de": "Testtafel"}
    font = next(iter(first["/Resources"]["/Font"].values())).get_object()
    program = font["/DescendantFonts"][0].get_object()["/FontDescriptor"]["/FontFile2"].get_object()
    assert alternatives(packet(program["/Metadata"])[DC + "rights"]) == {"x-default": "SIL OFL 1.1"}

    # 14.5: private data with dates.
    for owner, private in ((root, {"/Columns": 2}), (first, {"/Grid": [12, 8]})):
        piece = owner["/PieceInfo"]["/ACME_Layout"]
        assert piece["/LastModified"].startswith("D:20261215090000") and piece["/Private"] == private
    assert first["/LastModified"] == first["/PieceInfo"]["/ACME_Layout"]["/LastModified"]

    # 7.12: a direct dictionary.
    extension = root.raw_get("/Extensions").raw_get("/ACME")
    if isinstance(extension, list):
        (extension,) = extension
    assert (extension["/BaseVersion"], extension["/ExtensionLevel"]) == ("/2.0", 3)
    assert extension["/URL"] == "https://example.org/pdf-extension"

    # 7.7.4, 12.7.7: named objects.
    tree = root["/Names"]
    pages = [(name, page.idnum) for name, page in names(tree["/Pages"])]
    assert pages == [("Cover", first.indirect_reference.idnum), ("First article", second.indirect_reference.idnum)]
    ((name, template),) = names(tree["/Templates"])
    template = template.get_object()
    assert (name, template["/Type"]) == ("Article", "/Template") and "/Parent" not in template
    assert second["/TemplateInstantiated"] == "/Article"
    ((name, banner),) = names(tree["/AP"])
    assert (name, banner.get_object()["/Subtype"]) == ("Banner", "/Form")
    assert "/ACME_Layout" in banner.get_object()["/PieceInfo"]

    # 7.11.4.3: related files.
    ((name, spec),) = names(tree["/EmbeddedFiles"])
    spec = spec.get_object()
    for key in ("/F", "/UF"):
        related = spec["/RF"][key]
        files = {n: s.get_object().get_data() for n, s in zip(related[::2], related[1::2])}
        assert list(files) == ["chart.eps", "chart.C", "chart.M", "chart.Y", "chart.K"]
        assert files["chart.M"] == b"%!PS plate M\n" and files["chart.eps"] == spec["/EF"][key].get_object().get_data()


def with_template():
    """The file with the template as third page, as a program would use it."""
    writer = pypdf.PdfWriter(clone_from=PATH)
    ((_, template),) = names(writer._root_object["/Names"]["/Templates"])
    page, tree = template.get_object(), writer._root_object["/Pages"]
    page[NameObject("/Type")] = NameObject("/Page")
    page[NameObject("/Parent")] = tree.indirect_reference
    tree[NameObject("/Kids")] = ArrayObject([*tree["/Kids"], template])
    tree[NameObject("/Count")] = NumberObject(3)
    path = pathlib.Path("target/document-data-template.pdf")
    writer.write(path)
    return path


def pages():
    with pymupdf.open(PATH) as doc:
        assert doc.page_count == 2, "a template is not a page"
        assert "À bientôt" in doc[0].get_text()
        assert doc.embfile_get("chart") == b"%!PS main file\n"
        assert doc[1].get_links()[0]["nameddest"] == "cover"
        assert "cover" in doc.resolve_names()
    path = with_template()
    with pymupdf.open(path) as doc:
        assert doc.page_count == 3 and doc[2].get_text().split("\n")[0] == "Article"
        # Below the headings, both are the same.
        area = pymupdf.Rect(0, 85, 420, 595)
        one, two = (doc[i].get_pixmap(clip=area).samples for i in (1, 2))
        assert one == two and len(set(one)) > 10
        assert len(doc[2].get_links()) == 1
    try:
        import pypdfium2
    except ImportError:
        return
    doc = pypdfium2.PdfDocument(path)
    one, two = (doc[i].render(scale=1).to_pil().crop((0, 85, 420, 595)).tobytes() for i in (1, 2))
    assert one == two and len(doc) == 3
    doc.close()


def qpdf():
    if QPDF is None:
        return "not installed"
    run = subprocess.run([QPDF, "--check", PATH], capture_output=True, text=True, check=False)
    assert run.returncode == 0, run.stdout + run.stderr
    run = subprocess.run([QPDF, "--json=2", "--json-key=attachments", "--json-key=pages", PATH], capture_output=True, check=True)
    found = json.loads(run.stdout)
    assert list(found["attachments"]) == ["chart"] and len(found["pages"]) == 2
    return "ok"


entries()
pages()
print("document data ok; qpdf:", qpdf())
