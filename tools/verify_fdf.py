"""Independent check of the FDF example (development tool only).

MuPDF and pdfminer read the objects of the FDF file, pypdf and MuPDF the PDF
file with the imported data. Then the command line program imports an FDF file
that is written here, in the style of other programs.

usage: cargo build -p telchar-cli
       python -I tools/verify_fdf.py
"""
import io
import pathlib
import re
import subprocess
import tempfile

import fitz
from pdfminer.psparser import PSLiteral
from pdfminer.pdfparser import PDFParser
from pypdf import PdfReader

OUT = pathlib.Path("examples/output")
TOOL = pathlib.Path("target/debug/telchar")
FONT = "tests/fixtures/fonts/Inter-Regular.ttf"
VALUES = {
    "customer.name": "Zoë Müller",
    "customer.city": "Köln",
    "size": "M",
    "extras": ["Gift wrap", "Express"],
    "invoice": "/Yes",
    "notes": "Please ring twice.\nThe bell is quiet.",
}
fitz.TOOLS.mupdf_display_errors(False)
fitz.TOOLS.mupdf_display_warnings(False)


def text(value):
    if isinstance(value, list):
        return [text(v) for v in value]
    if isinstance(value, PSLiteral):
        return "/" + (value.name if isinstance(value.name, str) else value.name.decode())
    if value.startswith(b"\xfe\xff"):
        return value[2:].decode("utf-16-be")
    return value.decode("latin-1")  # enough for these texts


def fields(items, prefix=""):
    """The values by full name, from pdfminer's objects."""
    out = {}
    for item in items:
        name = prefix + text(item["T"])
        if "Kids" in item:
            out.update(fields(item["Kids"], name + "."))
        else:
            out[name] = text(item["V"]).replace("\r", "\n") if isinstance(item["V"], bytes) else text(item["V"])
    return out


def check_structure(data):
    assert data.startswith(b"%FDF-1.2\n") and data.endswith(b"\n%%EOF\n")
    assert b"startxref" not in data
    numbers = [int(n) for n in re.findall(rb"^(\d+) 0 obj", data, re.M)]
    assert len(numbers) == len(set(numbers)) > 3
    assert not re.search(rb"/Length \d+ \d+ R", data)


def check_fdf(data):
    check_structure(data)
    # pdfminer parses the object that contains the dictionary FDF.
    root = int(re.search(rb"trailer\s*<<\s*/Root (\d+) 0 R", data)[1])
    start = re.search(rb"^%d 0 obj" % root, data, re.M).end()
    parser = PDFParser(io.BytesIO(data[start:]))
    parser.fallback = True
    catalog = parse_object(parser)
    fdf = catalog["FDF"]
    assert fields(fdf["Fields"]) == VALUES
    assert text(fdf["F"]) == "fdf.pdf" and len(fdf["ID"]) == 2
    # MuPDF follows the references.
    with fitz.open(stream=data, filetype="pdf") as doc:
        annots = re.findall(r"(\d+) 0 R", doc.xref_get_key(root, "FDF/Annots")[1])
        assert len(annots) == 2
        get = lambda number, key: doc.xref_get_key(int(number), key)
        question, answer = annots
        assert get(question, "Subtype")[1] == "/Highlight" and get(answer, "Subtype")[1] == "/Text"
        assert get(question, "Page") == ("int", "0") and get(question, "Contents")[1] == "Also abroad?"
        # The answer has the name of the other annotation (Table 172).
        assert get(answer, "IRT")[0] == "string" and get(answer, "IRT") == get(question, "NM")
        assert get(question, "P")[0] == "null"
        appearance = int(get(question, "AP/N")[1].split()[0])
        assert doc.xref_stream(appearance)


def parse_object(parser):
    """The first complete object that pdfminer's stack parser returns."""
    from pdfminer.psparser import PSStackParser

    class Plain(PSStackParser):
        def do_keyword(self, pos, token):
            if token.name == b"endobj":
                self.add_results(*self.pop(1))
            elif token.name == b"R":
                (_, number), _ = self.pop(2)
                self.push((pos, number))

        def flush(self):
            self.add_results(*self.popall())

    return Plain(parser.fp).nextobject()[1]


def check_imported():
    reader = PdfReader(OUT / "fdf-imported.pdf")
    found = reader.get_fields()
    expected = VALUES | {"size": "Medium"}
    for name, value in expected.items():
        got = found[name]["/V"]
        got = got.replace("\r", "\n") if isinstance(got, str) else list(got)
        assert got == value, (name, got)
    annotations = [a.get_object() for a in reader.pages[0]["/Annots"]]
    question, answer = (a for a in annotations if a["/Subtype"] != "/Widget")
    assert answer.raw_get("/IRT").get_object() == question and "/Page" not in question
    assert question.raw_get("/P").get_object() == reader.pages[0]

    with fitz.open(OUT / "fdf.pdf") as before, fitz.open(OUT / "fdf-imported.pdf") as after:
        shown = [before[0].get_text(), after[0].get_text()]
        widgets = "".join(w.get_text() if hasattr(w, "get_text") else "" for w in after[0].widgets())
        for word in ["Zoë Müller", "Köln", "Medium", "The bell is quiet."]:
            assert word not in shown[0] and word in shown[1] + widgets, word
        # The fields look different now, and the text has a yellow background.
        for widget in after[0].widgets():
            images = [doc[0].get_pixmap(clip=widget.rect).samples for doc in (before, after)]
            assert images[0] != images[1], widget.field_name
        yellow = after[0].get_pixmap(clip=fitz.Rect(60, 842 - 755, 190, 842 - 743))
        assert yellow.color_topusage()[1] == bytes([255, 230, 77]) or yellow.color_topusage()[1][2] < 120


def run(*arguments):
    result = subprocess.run([TOOL, *arguments], capture_output=True, text=True, encoding="utf-8")
    assert result.returncode == 0, result.stderr
    return result.stdout + result.stderr


def check_other_file(folder):
    """Carriage returns, a cross-reference table with wrong offsets, UTF-8."""
    name = "Łukasz".encode("utf-8")  # no byte order mark
    data = folder / "other.fdf"
    data.write_bytes(
        b"%FDF-1.2\r%\xe2\xe3\xcf\xd3\r1 0 obj\r<</FDF<</Encoding/utf_8/F(fdf.pdf)/Fields[<</T(customer)/Kids"
        b"[<</T(name)/V(Lukas)>><</T(city)/V(K\xc3\xb6ln)>>]>><</T(size)/V(L)>><</T(invoice)/V/Yes>>"
        b"<</T(unknown)/V(" + name + b")>>]>>/Type/Catalog>>\rendobj\rxref\r0 1\r0000000000 65535 f \r"
        b"trailer\r<</Root 1 0 R>>\rstartxref\r99\r%%EOF\r"
    )
    output = folder / "imported.pdf"
    notes = run("import", OUT / "fdf.pdf", data, "--output", output)
    assert "no field unknown" in notes
    found = PdfReader(output).get_fields()
    values = [found[n]["/V"] for n in ("customer.name", "customer.city", "size", "invoice")]
    assert values == ["Lukas", "Köln", "Large", "/Yes"], values
    assert run("check", output).strip() == "no problems found"
    exported = folder / "exported.fdf"
    run("export", OUT / "fdf-imported.pdf", "--output", exported)
    check_structure(exported.read_bytes())


def check_encodings(folder):
    """Values that Python encodes, among them letters of the example's font."""
    cases = {"Shift_JIS": ("cp932", "Привет"), "BigFive": ("cp950", "αβγ"), "GBK": ("gbk", "Мüé"), "UHC": ("cp949", "Ωß")}
    for name, (codec, value) in cases.items():
        data, output = folder / f"{name}.fdf", folder / f"{name}.pdf"
        encoded = value.encode(codec).hex().encode()
        data.write_bytes(
            b"%%FDF-1.2\n1 0 obj<</FDF<</Encoding/%s/Fields[<</T(notes)/V<%s>>>]>>>>endobj\ntrailer<</Root 1 0 R>>\n%%%%EOF"
            % (name.encode(), encoded)
        )
        run("import", OUT / "fdf.pdf", data, "--output", output, "--font", FONT)
        assert PdfReader(output).get_fields()["notes"]["/V"] == value, name


check_fdf((OUT / "fdf-data.fdf").read_bytes())
check_imported()
with tempfile.TemporaryDirectory() as folder:
    check_other_file(pathlib.Path(folder))
    check_encodings(pathlib.Path(folder))
print("the FDF file and the documents agree")
