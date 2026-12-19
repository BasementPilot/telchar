"""Independent check of XFDF files (development tool only).

Apache PDFBox, which is in the Mustang program of tools/verify_invoice.py,
reads the XFDF file of the example, and what it understands is compared with
the annotations that MuPDF finds in the PDF file with the imported data.
PDFBox writes the data as XFDF and FDF file again, which the command line
program imports. Other XFDF files can be given: PDFBox and Telchar shall find
the same fields and annotations.

usage: cargo build -p telchar-cli; cargo run -p telchar --example xfdf
       python -I tools/verify_xfdf.py [<file.xfdf>...]

needs Java and target/mustang/Mustang-CLI-*.jar, see tools/verify_invoice.py
"""
import glob
import pathlib
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ElementTree

import fitz

OUT = pathlib.Path("examples/output").absolute()
TOOL = str(pathlib.Path("target/debug/telchar.exe" if sys.platform == "win32" else "target/debug/telchar").absolute())
FONT = str(pathlib.Path("tests/fixtures/fonts/Inter-Regular.ttf").absolute())
NAMESPACE = "{http://ns.adobe.com/xfdf/}"
fitz.TOOLS.mupdf_display_errors(False)
fitz.TOOLS.mupdf_display_warnings(False)

# Prints what PDFBox finds in an XFDF file, and writes it in both formats.
PROGRAM = """
import java.io.File;
import java.util.List;
import org.apache.pdfbox.Loader;
import org.apache.pdfbox.cos.*;
import org.apache.pdfbox.pdmodel.fdf.*;

public class ReadXfdf {
    static String hex(String text) {
        StringBuilder out = new StringBuilder();
        for (byte b : text.getBytes(java.nio.charset.StandardCharsets.UTF_8)) out.append(String.format("%02x", b));
        return out.toString();
    }

    static String show(COSBase base) {
        if (base instanceof COSObject) base = ((COSObject) base).getObject();
        if (base instanceof COSNumber) return String.format(java.util.Locale.ROOT, "%.3f", ((COSNumber) base).floatValue());
        if (base instanceof COSName) return ((COSName) base).getName();
        if (base instanceof COSString) return hex(((COSString) base).getString());
        if (base instanceof COSBoolean) return base == COSBoolean.TRUE ? "true" : "false";
        if (base instanceof COSArray) {
            StringBuilder out = new StringBuilder();
            for (COSBase item : (COSArray) base) out.append(out.length() > 0 ? "," : "").append(show(item));
            return "[" + out + "]";
        }
        if (base instanceof COSStream) {
            try (java.io.InputStream in = ((COSStream) base).createInputStream()) {
                return "stream:" + in.readAllBytes().length;
            } catch (java.io.IOException e) { return "bad stream"; }
        }
        if (base instanceof COSDictionary) {
            StringBuilder out = new StringBuilder();
            for (COSName key : new java.util.TreeSet<>(((COSDictionary) base).keySet()))
                out.append(out.length() > 0 ? ";" : "").append(key.getName()).append("=")
                    .append(show(((COSDictionary) base).getItem(key)));
            return "{" + out + "}";
        }
        return "?";
    }

    static void fields(List<FDFField> fields, String parent) throws Exception {
        if (fields == null) return;
        for (FDFField field : fields) {
            String name = parent + field.getPartialFieldName();
            if (field.getCOSValue() != null) System.out.println("field\\t" + hex(name) + "\\t" + show(field.getCOSValue()));
            fields(field.getKids(), name + ".");
        }
    }

    public static void main(String[] args) throws Exception {
        java.util.logging.LogManager.getLogManager().reset();
        for (int i = 0; i + 2 < args.length; i += 3) {
            System.out.println("file\\t" + i / 3);
            try (FDFDocument document = Loader.loadXFDF(new File(args[i]))) {
                FDFDictionary fdf = document.getCatalog().getFDF();
                if (fdf.getFile() != null) System.out.println("source\\t" + hex(fdf.getFile().getFile()));
                fields(fdf.getFields(), "");
                if (fdf.getAnnotations() != null)
                    for (FDFAnnotation annotation : fdf.getAnnotations()) {
                        System.out.print("annotation");
                        COSDictionary dict = annotation.getCOSObject();
                        for (COSName key : new java.util.TreeSet<>(dict.keySet()))
                            System.out.print("\\t" + key.getName() + "\\t" + show(dict.getItem(key)));
                        System.out.println();
                    }
                document.saveXFDF(new File(args[i + 1]));
                document.save(new File(args[i + 2]));
            }
        }
    }
}
"""
DISTANCE = 0.011  # PDFBox has single precision


def read_with_pdfbox(files, folder):
    """For each file: source, fields and annotations; and the two copies."""
    jars = glob.glob("target/mustang/Mustang-CLI-*.jar")
    assert jars, "target/mustang/ has no Mustang-CLI-*.jar"
    java = shutil.which("java")
    homes = sorted(glob.glob("C:/Program Files/Eclipse Adoptium/jdk-*/bin/java.exe"))
    program = folder / "ReadXfdf.java"
    program.write_text(PROGRAM, encoding="utf-8")
    arguments, copies = [], []
    for number, file in enumerate(files):
        copy = folder / f"{number}.xfdf", folder / f"{number}.fdf"
        copies.append(copy)
        arguments += [str(pathlib.Path(file).absolute()), *map(str, copy)]
    result = subprocess.run([homes[-1] if homes else java, "-cp", str(pathlib.Path(jars[-1]).absolute()), str(program),
                             *arguments], capture_output=True, encoding="utf-8")
    assert result.returncode == 0, ascii(result.stderr)
    unhex = lambda text: bytes.fromhex(text).decode("utf-8")
    found = []
    for line in result.stdout.splitlines():
        kind, *parts = line.split("\t")
        if kind == "file":
            found.append({"source": None, "fields": {}, "annotations": []})
        elif kind == "source":
            found[-1]["source"] = unhex(parts[0])
        elif kind == "field":
            values = parts[1].strip("[]").split(",")
            found[-1]["fields"][unhex(parts[0])] = [unhex(v) for v in values]
        else:
            found[-1]["annotations"].append(dict(zip(parts[::2], parts[1::2])))
    return found, copies


def telchar(*arguments):
    result = subprocess.run([TOOL, *map(str, arguments)], capture_output=True, encoding="utf-8")
    assert result.returncode == 0, ascii((arguments, result.stderr))
    return result.stderr


def fields_of(path):
    """The values in an XFDF file by full name, with Python's XML reader."""
    out = {}

    def walk(element, prefix):
        for field in element.findall(f"{NAMESPACE}field"):
            name = prefix + field.get("name")
            values = [value.text or "" for value in field.findall(f"{NAMESPACE}value")]
            if values:
                out[name] = values
            walk(field, name + ".")

    fields = ElementTree.parse(path).getroot().find(f"{NAMESPACE}fields")
    if fields is not None:
        walk(fields, "")
    return out


def numbers(text):
    return [float(v) for v in text.strip("[]").split(",") if v and v != "["]


def near(a, b, distance=DISTANCE):
    return len(a) == len(b) and all(abs(x - y) <= distance for x, y in zip(a, b))


def check_pdf(path, annotations):
    """Compares what PDFBox found with the PDF file."""
    doc = fitz.open(path)
    page = doc[0]
    height = page.mediabox.height
    found = [a for a in page.annots() if a.type[1] != "Popup"]
    assert [a.type[1] for a in found] == [a["Subtype"] if a["Subtype"] != "Polyline" else "PolyLine" for a in annotations]
    for annotation, expected in zip(found, annotations):
        what = annotation.type[1]
        entry = lambda key: doc.xref_get_key(annotation.xref, key)
        assert entry("AP/N")[0] == "xref", f"{what} has no appearance"
        rect = numbers(entry("Rect")[1].replace(" ", ","))
        # Telchar draws lines and text boxes with their own rectangle.
        assert near(rect, numbers(expected["Rect"]), 0.02), (what, rect, expected["Rect"])
        for key in ["QuadPoints", "Vertices", "L"]:
            values = entry(key)[1]
            if key in expected:
                assert near(numbers(values.replace(" ", ",")), numbers(expected[key])), (what, key)
            else:
                assert values == "null", (what, key)
        contents = bytes.fromhex(expected["Contents"]).decode() if "Contents" in expected else ""
        assert annotation.info["content"] == contents, what
        pixels = page.get_pixmap(clip=annotation.rect, matrix=fitz.Matrix(2, 2))
        assert len(set(pixels.samples)) > 4, f"{what} is not visible"
    doc.close()


def main():
    others = sys.argv[1:]
    data = OUT / "xfdf-data.xfdf"
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        found, copies = read_with_pdfbox([data, *others], folder)
        example = found[0]
        assert example["source"] == "xfdf.pdf"
        assert example["fields"] == {"reviewer.name": ["Zoë Müller"], "result": ["ok"], "copy": ["Yes"]}
        assert example["fields"] == fields_of(data)
        check_pdf(OUT / "xfdf-imported.pdf", example["annotations"])
        stamp = next(a for a in example["annotations"] if a["Subtype"] == "Stamp")
        assert "stream:" in stamp["AP"] and "BBox" not in stamp["AP"].split("N=")[0], stamp["AP"]
        line = next(a for a in example["annotations"] if a["Subtype"] == "Line")
        assert line["LE"] == "[Circle,ClosedArrow]", line
        square = next(a for a in example["annotations"] if a["Subtype"] == "Square")
        assert "S=D" in square["BS"] and "W=2.000" in square["BS"], square
        print(f"PDFBox reads {len(example['fields'])} fields and {len(example['annotations'])} annotations, "
              f"as MuPDF in the PDF file")

        # What PDFBox wrote again.
        for copy in copies[0]:
            result = folder / (copy.suffix[1:] + ".pdf")
            notes = telchar("import", OUT / "xfdf.pdf", copy, "--output", result, "--font", FONT)
            doc = fitz.open(result)
            values = {w.field_name: w.field_value for w in doc[0].widgets()}
            assert values == {"reviewer.name": "Zoë Müller", "result": "Accepted", "copy": "Yes"}, ascii(values)
            kinds = sorted(a.type[1] for a in doc[0].annots())
            doc.close()
            # PDFBox leaves annotations out of its XFDF files, and writes the
            # type PolyLine with another spelling, which MuPDF does not know.
            expected = [a["Subtype"] for a in example["annotations"] if a["Subtype"] != "Polyline"]
            expected = expected if copy.suffix == ".fdf" else []
            assert kinds == sorted(expected), (kinds, expected)
            print(f"Telchar reads the {copy.suffix} file of PDFBox: {len(kinds)} annotations {ascii(notes)}")

        # The program writes the same as the library.
        again = folder / "again.xfdf"
        notes = telchar("export", OUT / "xfdf-imported.pdf", "--output", again)
        assert fields_of(again) == fields_of(data) and not notes, notes
        assert subprocess.run([TOOL, "check", str(OUT / "xfdf-imported.pdf")], capture_output=True).returncode == 0

        for file, read in zip(others, found[1:]):
            assert read["fields"] == fields_of(file), file
            print(f"{file}: {len(read['fields'])} fields, {len(read['annotations'])} annotations")
    print("all as expected")


if __name__ == "__main__":
    main()
