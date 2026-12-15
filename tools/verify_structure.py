"""Independent verification of examples/output/structure.pdf (development tool only).

Reads with pypdf what tools/verify_tags.py does not look at: classes and
attributes, user properties, pronunciation, files associated with content,
MathML and the comments that were added to the finished file. Checks with
MuPDF that the chart, a form XObject with content items, is painted.

usage: python -I tools/verify_structure.py [<structure.pdf>]
"""
import sys
import xml.etree.ElementTree as ElementTree

PDF_2 = "http://iso.org/pdf2/ssn"
MATHML = "http://www.w3.org/1998/Math/MathML"


def items(value):
    value = value.get_object()
    return value if isinstance(value, list) else [value]


def data_of(specification):
    stream = specification["/EF"]["/F"].get_object()
    assert "/ModDate" in stream["/Params"], "no modification date"
    return stream["/Subtype"], stream.get_data()


def verify(path):
    import pymupdf
    from pypdf import PdfReader

    reader = PdfReader(path, strict=True)
    catalog = reader.trailer["/Root"]
    root = catalog["/StructTreeRoot"]
    assert catalog["/MarkInfo"]["/UserProperties"].value is True

    elements = []

    def walk(reference):
        e = reference.get_object()
        if isinstance(e, int) or "/S" not in e:
            return
        elements.append(e)
        for kid in items(e["/K"]) if "/K" in e else []:
            walk(kid)

    for kid in items(root["/K"]):
        walk(kid)

    def named(name, namespace=PDF_2):
        return [e for e in elements if e["/S"] == "/" + name and e["/NS"]["/NS"] == namespace]

    # Classes and attributes.
    body = items(root["/ClassMap"]["/body"])[0]
    assert (body["/O"], body["/SpaceAfter"], body["/LineHeight"]) == ("/Layout", 8, 16)
    members = [e for e in elements if "/C" in e]
    assert len(members) == 3 and all(e["/C"] == "/body" for e in members), members
    properties = [a for e in elements if "/A" in e for a in items(e["/A"]) if a["/O"] == "/UserProperties"]
    found = [(p["/N"], p["/V"], p.get("/F"), bool(p.get("/H"))) for p in properties[0]["/P"]]
    assert [f[0] for f in found] == ["Part number", "Weight", "Checked"], found
    assert found[0][1] == "X-4711" and found[1][2] == "2.5 kg" and found[2][3], found

    # Continued lists.
    first, second = named("L")
    attributes = items(second["/A"])[0]
    assert attributes["/ContinuedList"].value is True
    identifier = attributes["/ContinuedFrom"]
    assert first["/ID"] == identifier, (first["/ID"], identifier)
    assert first["/Ref"][0].get_object() == second and second["/Ref"][0].get_object() == first

    # Pronunciation: a word, and a lexicon that is well-formed XML.
    word = next(e for e in elements if "/Phoneme" in e)
    media, lexicon = data_of(root["/PronunciationLexicon"][0].get_object())
    lexicon = ElementTree.fromstring(lexicon)
    phonemes = [e.text for e in lexicon.iter() if e.tag.endswith("}phoneme")]
    assert media == "/application/pls+xml" and phonemes == [word["/Phoneme"]], phonemes

    # MathML: the file and the elements have the same parts.
    formula = named("Formula")[0]
    specification = formula["/AF"][0].get_object()
    assert specification["/AFRelationship"] == "/Supplement"
    mathml = ElementTree.fromstring(data_of(specification)[1])
    parts = [e["/S"][1:] for e in elements if e["/NS"]["/NS"] == MATHML]
    assert parts == [e.tag.split("}")[1] for e in mathml.iter()], parts

    # The chart: files associated with a part of its content.
    page = reader.pages[0]
    charts = [x.get_object() for x in page["/Resources"]["/XObject"].values()]
    chart = next(x for x in charts if "/StructParents" in x)
    lists = list(chart["/Resources"]["/Properties"].values())
    assert b"/AF /" in chart.get_data(), "no associated content"
    files = lists[0].get_object()
    files = files if isinstance(files, list) else files["/MCAF"]
    assert data_of(files[0].get_object())[1].startswith(b"year,pages"), files
    pixels = pymupdf.open(path)[0].get_pixmap()
    figure = next(a for a in items(named("Figure")[0]["/A"]) if "/BBox" in a)["/BBox"]
    for x, height in [(50, 60), (140, 90)]:
        for above, painted in [(height - 4, True), (height + 4, False)]:
            at = (round(float(figure[0]) + x), round(842 - float(figure[1]) - 24 - above))
            blue = all(abs(a - b) < 4 for a, b in zip(pixels.pixel(*at), (41, 97, 158)))
            assert blue == painted, (at, pixels.pixel(*at))

    # Comments were added by an incremental update, as parts of elements.
    data = open(path, "rb").read()
    assert data.count(b"startxref") == 2
    annotations = [a.get_object() for a in page["/Annots"]]
    assert sorted(a["/Subtype"] for a in annotations) == ["/Highlight", "/Text"]
    keys = sorted(a["/StructParent"] for a in annotations)
    assert root["/ParentTreeNextKey"] == keys[-1] + 1, keys
    parents = sorted(e["/P"]["/S"] for e in named("Annot"))
    assert parents == ["/Document", "/P"], parents
    print(f"ok   {path}: {len(elements)} elements, {len(members)} members of a class, {len(found)} user properties")


if __name__ == "__main__":
    verify(sys.argv[1] if len(sys.argv) > 1 else "examples/output/structure.pdf")
