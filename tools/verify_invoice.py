"""Independent check of electronic invoices (development tool only).

    cargo build -p telchar-cli
    python -I tools/verify_invoice.py [<file.pdf>...]

1. examples/output/invoice.pdf: pypdf finds the XML and the metadata that
   ZUGFeRD prescribes, the amounts of the XML are on the page (pdfminer), and
   veraPDF accepts the file as PDF/A-3u.
2. If spec/zugferd/ is there (it is not in the repository): the XML follows
   the schema and the business rules of its profile, and an XML with a wrong
   sum does not. The rules are XSLT 2, for which veraPDF contains Saxon.
3. For all samples in spec/zugferd/ and the given files, `telchar invoice`
   finds the same XML and profile as pypdf. The samples have no problems but
   attached files of the type PNG.

4. If Mustang is there, the validator of mustangproject.org for the whole file:
   it accepts the example, and files with the XML of one sample for each
   profile. It finds a wrong sum and wrong metadata, and `telchar invoice`
   reports the same metadata. PDF/A-4f, which the specification permits
   (BR-HYBRID-02), is the one thing that Mustang 2.27 rejects.

veraPDF is looked for in the variable VERAPDF, by default
~/verapdf/verapdf.bat or the program on the path, and Mustang in MUSTANG, by
default target/mustang/Mustang-CLI-*.jar. Download:
https://github.com/ZUGFeRD/mustangproject/releases (2.27.0 was used).
"""
import glob
import os
import re
import shutil
import subprocess
import sys
import tempfile

import lxml.etree as ET
import pypdf
from pdfminer.high_level import extract_text

TOOL = os.path.abspath("target/debug/telchar" + (".exe" if os.name == "nt" else ""))
HOME = os.path.expanduser("~/verapdf/verapdf.bat")
VERAPDF = os.environ.get("VERAPDF") or (HOME if os.path.exists(HOME) else shutil.which("verapdf"))
MUSTANG = os.environ.get("MUSTANG") or next(iter(glob.glob("target/mustang/Mustang-CLI-*.jar")), None)
EXAMPLE = "examples/output/invoice.pdf"
SCHEMA = "spec/zugferd/Schema/3_Factur-X_1.10.0_EN16931"
FX = "{urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#}"
RAM = "{urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100}"
NAMES = ("factur-x.xml", "xrechnung.xml")


def read(path):
    """The metadata about the invoice, and the attached files by object."""
    root = pypdf.PdfReader(path).trailer["/Root"]
    facts = {}
    for element in ET.fromstring(root["/Metadata"].get_data()).iter():
        if isinstance(element.tag, str) and element.tag.startswith(FX):
            facts[element.tag[len(FX):]] = element.text
        for key, value in element.attrib.items():
            if key.startswith(FX):
                facts[key[len(FX):]] = value
    files = {reference.idnum: reference.get_object() for reference in root["/AF"]}
    return facts, files


def ours(path, folder):
    """The output of `telchar invoice`, its messages, and the XML."""
    target = os.path.join(folder, "invoice.xml")
    run = subprocess.run([TOOL, "invoice", path, "--output", target], capture_output=True, timeout=600)
    assert run.returncode in (0, 1) and not run.stderr, (path, run)
    lines = run.stdout.decode("utf-8").splitlines()
    with open(target, "rb") as f:
        return lines, [line for line in lines if line.startswith(("problem: ", "warning: "))], f.read()


def schematron(xml, folder):
    """The identifiers of the business rules that the XML breaks."""
    source, result = os.path.join(folder, "in.xml"), os.path.join(folder, "out.xml")
    with open(source, "wb") as f:
        f.write(xml)
    jars = glob.glob(os.path.join(os.path.dirname(VERAPDF), "bin", "cli*.jar"))
    sheet = glob.glob(SCHEMA + "/_XSLT_*/*.xslt")[0]
    subprocess.run(["java", "-cp", jars[0], "net.sf.saxon.Transform", "-s:" + source, "-xsl:" + sheet, "-o:" + result],
                   check=True, capture_output=True, timeout=600)
    failed = ET.parse(result).iter("{http://purl.oclc.org/dsdl/svrl}failed-assert")
    return ["".join(f.itertext()).strip()[:90] for f in failed]


def example(folder):
    facts, files = read(EXAMPLE)
    assert facts == {"DocumentType": "INVOICE", "DocumentFileName": "factur-x.xml", "Version": "1.0",
                     "ConformanceLevel": "EN 16931"}, facts
    (file,) = files.values()
    stream = file["/EF"]["/F"]
    assert file["/F"] == file["/UF"] == "factur-x.xml" and file["/AFRelationship"] == "/Alternative"
    assert stream["/Subtype"] == "/text/xml" and stream["/Params"]["/ModDate"].startswith("D:2026")
    xml = stream.get_data()
    lines, messages, found = ours(EXAMPLE, folder)
    assert found == xml and not messages and "EN 16931" in lines[0], lines

    # The page shows what the XML says.
    words = extract_text(EXAMPLE).split()
    tree = ET.fromstring(xml)
    for name in ("LineTotalAmount", "ChargeAmount", "CalculatedAmount", "BasisAmount", "GrandTotalAmount", "IBANID"):
        values = [e.text for e in tree.iter(RAM + name)]
        assert values and all(any(v in w for w in words) for v in values), (name, values)

    run = subprocess.run([VERAPDF, "-f", "3u", "--format", "text", EXAMPLE], capture_output=True, text=True)
    assert run.stdout.startswith("PASS"), run.stdout
    if not os.path.isdir(SCHEMA):
        print("spec/zugferd/ is not here: the XML was not validated")
        return
    (path,) = glob.glob(SCHEMA + "/Factur-X_*_EN16931.xsd")
    schema = ET.XMLSchema(ET.parse(path))
    assert schema.validate(tree), schema.error_log
    assert schematron(xml, folder) == []
    total = tree.find(f".//{RAM}GrandTotalAmount").text.encode()
    wrong = schematron(xml.replace(b"<ram:GrandTotalAmount>" + total, b"<ram:GrandTotalAmount>1.00"), folder)
    assert any("BR-CO-15" in rule for rule in wrong), wrong
    print("the XML of the example follows the schema and the business rules of EN 16931")


def samples(paths, folder):
    profiles = {}
    for path in paths:
        facts, files = read(path)
        (file,) = [f for f in files.values() if f["/F"] in NAMES]
        lines, messages, found = ours(path, folder)
        assert found == file["/EF"]["/F"].get_data(), path
        assert re.match(rf"{facts['ConformanceLevel']} {re.escape(facts['Version'])}: {file['/F']}", lines[0]), lines
        # Two of them have attached pictures in the format PNG. The two small
        # profiles are no electronic invoices in Germany.
        is_small = facts["ConformanceLevel"] in ("MINIMUM", "BASIC WL")
        notes = [m for m in messages if "German VAT law" in m]
        assert bool(notes) == is_small, (path, messages)
        other = [m for m in messages if m not in notes and "image/png" not in m]
        assert not other, (path, other)
        profiles[facts["ConformanceLevel"]] = profiles.get(facts["ConformanceLevel"], 0) + 1
    print(f"{len(paths)} other files: {profiles}")


def mustang(path):
    """Whether Mustang accepts the PDF file and the XML, and why not."""
    run = subprocess.run(["java", "-jar", MUSTANG, "--no-notices", "--disable-file-logging", "--action", "validate",
                          "--source", path], capture_output=True, timeout=600)
    # The file names are in the encoding of the system.
    report = ET.fromstring(re.sub(rb"^<\?xml[^>]*\?>", b"", run.stdout.strip()).decode("cp1252"))
    valid = [report.find(f"{part}/summary").get("status") == "valid" for part in ("pdf", "xml")]
    errors = [" ".join("".join(e.itertext()).split()) for e in report.iter("error", "exception")]
    return valid, errors


def whole_files(folder):
    assert mustang(EXAMPLE) == ([True, True], []), mustang(EXAMPLE)
    # Faults in the metadata, without a change of the length.
    data = open(EXAMPLE, "rb").read()
    for right, wrong in [(b">EN 16931<", b">NONSENSE<"), (b"Version>1.0<", b"Version>9.9<"),
                         (b">INVOICE<", b">INVOIXE<"), (b"FileName>factur-x", b"FileName>faktur-x")]:
        assert right in data, right
        path = os.path.join(folder, "wrong.pdf")
        with open(path, "wb") as f:
            f.write(data.replace(right, wrong))
        valid, errors = mustang(path)
        assert valid == [False, True] and errors, (wrong, errors)
        # Between German parties, these are warnings (BR-FX-DE-03).
        messages = ours(path, folder)[1]
        assert any(m.startswith("warning: ZUGFeRD metadata: ") for m in messages), (wrong, messages)

    # New files with the XML of other programs.
    inputs = os.path.join(folder, "xml")
    os.mkdir(inputs)
    xml = next(iter(read(EXAMPLE)[1].values()))["/EF"]["/F"].get_data()
    with open(os.path.join(inputs, "sum.xml"), "wb") as f:
        f.write(re.sub(rb"(<ram:GrandTotalAmount>)[^<]*", rb"\g<1>1.00", xml))
    for path in sorted(glob.glob("spec/zugferd/Examples/**/*_fx.pdf", recursive=True)):
        facts, files = read(path)
        (file,) = [f for f in files.values() if f["/F"] in NAMES]
        with open(os.path.join(inputs, facts["ConformanceLevel"].replace(" ", "") + ".xml"), "wb") as f:
            f.write(file["/EF"]["/F"].get_data())
    subprocess.run(["cargo", "run", "-q", "-p", "telchar-document", "--example", "invoice_files", "--", inputs],
                   check=True, stdin=subprocess.DEVNULL)
    names = sorted(name[:-4] for name in os.listdir(inputs) if name.endswith(".xml"))
    for name in names:
        is_right = name != "sum"
        valid, errors = mustang(os.path.join(inputs, name + "-a3.pdf"))
        assert valid == [True, is_right] and bool(errors) != is_right, (name, errors)
        valid, errors = mustang(os.path.join(inputs, name + "-a4.pdf"))
        assert valid == [False, is_right] and "Not a PDF/A-3" in errors, (name, errors)
        assert len(errors) == 1 or not is_right, (name, errors)
    print(f"Mustang accepts the example and new files with the profiles {[n for n in names if n != 'sum']}")


def main():
    assert VERAPDF, "veraPDF was not found"
    with tempfile.TemporaryDirectory() as folder:
        example(folder)
        paths = sorted(glob.glob("spec/zugferd/Examples/**/*_fx.pdf", recursive=True)) + sys.argv[1:]
        if paths:
            samples(paths, folder)
        if MUSTANG:
            whole_files(folder)
        else:
            print("Mustang is not here: the files were not checked with it")
    print("invoice ok")


if __name__ == "__main__":
    main()
