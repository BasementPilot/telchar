"""Independent check of interactive forms (development tool only).

- pypdf and MuPDF read the fields and values of the forms example;
- MuPDF shows the values at the right places, and differently after filling;
- MuPDF and pypdf fill in a form that Telchar created, and Telchar reads it;
- Telchar fills in a form that MuPDF created, and both read it;
- it fills in fields with Symbol, ZapfDingbats, a Type 3 font and Type 0 fonts
  whose characters only the font program or an embedded CMap tells.

usage: python -I tools/verify_forms.py   (after `cargo build -p telchar-cli`)
"""
import os
import subprocess
import sys
import tempfile

import fitz
import pypdf
import pypdf.generic as G

EMPTY, FILLED = "examples/output/form.pdf", "examples/output/form-filled.pdf"
CLI = os.path.abspath("target/debug/telchar" + (".exe" if os.name == "nt" else ""))
VALUES = {
    "person.name": "Zoë Müller",
    "person.address.city": "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch, Anglesey",
    "person.address.postcode": "80331",
    "person.address.country": "Germany",
    "days": ["Tuesday", "Friday"],
    "amount": "1,234.50",
    "ticket": "/week",
    "news": "/Yes",
}


def telchar(*args, ok=(0,)):
    result = subprocess.run([CLI, *args], capture_output=True, text=True, encoding="utf-8")
    assert result.returncode in ok, (args, result.stdout, result.stderr)
    return result.stdout


def words(path, rect):
    """The text of a page inside of a rectangle, without spaces."""
    doc = fitz.open(path)
    return "".join(doc[0].get_text(clip=rect).split())


def widgets(path):
    doc = fitz.open(path)
    return [(w.field_name, w.field_type_string, w.field_value, w.rect) for w in doc[0].widgets()]


def read():
    fields = pypdf.PdfReader(FILLED).get_fields()
    for name, value in VALUES.items():
        assert fields[name].get("/V") == value, (name, fields[name].get("/V"))
    kinds = {name: kind for name, kind, _, _ in widgets(FILLED)}
    assert kinds == {
        "person.name": "Text", "person.address.city": "Text", "person.address.postcode": "Text",
        "person.address.country": "ComboBox", "days": "ListBox", "notes": "Text", "amount": "Text",
        "ticket": "RadioButton", "news": "CheckBox", "submit": "Button", "reset": "Button", "signature": "Signature",
    }, kinds
    shown = {name: rect for name, kind, _, rect in widgets(FILLED) if kind in ("Text", "ComboBox", "ListBox")}
    for name, rect in shown.items():
        text = words(FILLED, rect)
        if name == "days":
            assert text == "MondayTuesdayWednesdayThursdayFriday", text
        elif name == "notes":
            assert text.startswith("Vegetarian.Arrives") and text.endswith("bicycle."), text
            assert words(EMPTY, rect) == "None."
        else:
            assert text == VALUES[name].replace(" ", ""), (name, text)
            assert words(EMPTY, rect) == "", name
    # Exactly the pixels of the selected radio button and the check box change.
    before, after = (fitz.open(p)[0].get_pixmap(dpi=144) for p in (EMPTY, FILLED))
    for name, kind, _, rect in widgets(FILLED):
        if kind in ("RadioButton", "CheckBox"):
            x, y = (int(v * 2) for v in ((rect.x0 + rect.x1) / 2, (rect.y0 + rect.y1) / 2))
            area = [(x + i, y + j) for i in range(-8, 9) for j in range(-8, 9)]
            dark = [sum(sum(p.pixel(*at)) < 450 for at in area) for p in (before, after)]
            state = {(190): (True, False), (280): (False, True), (370): (False, False)}.get(round(rect.x0))
            if kind == "CheckBox":
                state = (False, True)
            assert tuple(n > 10 for n in dark) == state, (name, rect, dark)


def filled_by_others(folder):
    """Other programs use the fonts and appearance strings of the form."""
    path = os.path.join(folder, "mupdf.pdf")
    doc = fitz.open(EMPTY)
    for widget in doc[0].widgets():
        if widget.field_name == "person.name":
            widget.field_value = "Änne Ö"
            widget.update()
    doc.save(path)
    assert "person.name (text): Änne Ö" in telchar("fields", path)

    path = os.path.join(folder, "pypdf.pdf")
    writer = pypdf.PdfWriter(clone_from=EMPTY)
    writer.update_page_form_field_values(writer.pages[0], {"person.name": "pypdf"}, auto_regenerate=False)
    writer.write(path)
    assert "person.name (text): pypdf" in telchar("fields", path)


def forms_of_others(folder):
    """A form that MuPDF made, with standard fonts and without Telchar's habits."""
    path, output = os.path.join(folder, "made.pdf"), os.path.join(folder, "made-filled.pdf")
    doc = fitz.open()
    page = doc.new_page(width=300, height=300)

    def add(name, kind, top, **entries):
        widget = fitz.Widget()
        widget.field_name, widget.field_type = name, kind
        widget.rect = fitz.Rect(20, top, 220, top + 25)
        for key, value in entries.items():
            setattr(widget, key, value)
        page.add_widget(widget)

    add("text", fitz.PDF_WIDGET_TYPE_TEXT, 20, text_font="Helv", text_fontsize=12, field_value="old")
    add("times", fitz.PDF_WIDGET_TYPE_TEXT, 60, text_font="TiRo", text_fontsize=0, field_value="")
    add("combo", fitz.PDF_WIDGET_TYPE_COMBOBOX, 100, choice_values=["one", "two"], field_value="one")
    add("check", fitz.PDF_WIDGET_TYPE_CHECKBOX, 140, field_value=False)
    doc.save(path)
    telchar("fill", path, "text=Größe", "times=Roman", "combo=two", "check=on", "--output", output)
    found = {name: (value, rect) for name, _, value, rect in widgets(output)}
    assert [found[n][0] for n in ("text", "times", "combo")] == ["Größe", "Roman", "two"], found
    assert found["check"][0] in ("Yes", "On", True), found
    for name, text in (("text", "Größe"), ("times", "Roman"), ("combo", "two")):
        assert words(output, found[name][1]) == text, (name, words(output, found[name][1]))
    # The command does not overwrite files.
    telchar("fill", path, "text=x", "--output", output, ok=(2,))


def special_fonts(folder):
    """pypdf gives the fields other fonts, MuPDF reads the text of the result."""
    path, output = os.path.join(folder, "fonts.pdf"), os.path.join(folder, "fonts-filled.pdf")
    writer = pypdf.PdfWriter(clone_from=EMPTY)
    form = writer.root_object["/AcroForm"]
    fonts = form["/DR"]["/Font"]
    name, array, number = G.NameObject, G.ArrayObject, G.NumberObject

    def dictionary(**entries):
        return G.DictionaryObject({name("/" + key): value for key, value in entries.items()})

    def stream(data):
        out = G.StreamObject()
        out.set_data(data)
        return writer._add_object(out)

    def simple(subtype, **entries):
        return dictionary(Type=name("/Font"), Subtype=name("/" + subtype), **entries)

    with open("tests/fixtures/fonts/Inter-Regular.ttf", "rb") as file:
        program = stream(file.read())
    descriptor = dictionary(Type=name("/FontDescriptor"), FontName=name("/Inter"), Flags=number(4), FontFile2=program)
    descendant = simple(
        "CIDFontType2", BaseFont=name("/Inter"), FontDescriptor=writer._add_object(descriptor), DW=number(600),
        CIDToGIDMap=name("/Identity"), CIDSystemInfo=dictionary(
            Registry=G.TextStringObject("Adobe"), Ordering=G.TextStringObject("Identity"), Supplement=number(0)),
    )
    silent = simple("Type0", BaseFont=name("/Inter"), Encoding=name("/Identity-H"),
                    DescendantFonts=array([writer._add_object(descendant)]))
    # One byte for each letter, and other codes than those of the characters.
    inter = fitz.Font(fontfile="tests/fixtures/fonts/Inter-Regular.ttf")
    cids = "".join(f"<{0x61 + i:02X}> {inter.has_glyph(0x41 + i)}\n" for i in range(26))
    cmap = "/CIDInit /ProcSet findresource begin begincmap /CMapType 1 def 1 begincodespacerange <00> <FF> "
    cmap += f"endcodespacerange 26 begincidchar\n{cids}endcidchar endcmap end"
    unicode = "/CIDInit /ProcSet findresource begin begincmap 1 begincodespacerange <00> <FF> endcodespacerange "
    unicode += "1 beginbfrange <61> <7A> <0041> endbfrange endcmap end"
    mapped = G.DictionaryObject(silent)
    mapped[name("/Encoding")] = stream(cmap.encode())
    mapped[name("/Encoding")].get_object()[name("/Type")] = name("/CMap")
    mapped[name("/ToUnicode")] = stream(unicode.encode())
    glyph = stream(b"600 0 0 0 500 700 d1 0 0 500 700 re f")
    encoding = dictionary(Type=name("/Encoding"), Differences=array([number(1), name("/A"), name("/Euro")]))
    type3 = simple(
        "Type3", FontBBox=array(map(number, (0, 0, 500, 700))), Encoding=encoding, Resources=dictionary(),
        FontMatrix=array([G.FloatObject(0.001), number(0), number(0), G.FloatObject(0.001), number(0), number(0)]),
        CharProcs=dictionary(A=glyph, Euro=glyph), FirstChar=number(1), LastChar=number(2),
        Widths=array([number(600), number(600)]),
    )
    cases = {
        "person.name": ("Sy", simple("Type1", BaseFont=name("/Symbol")), "αβΓ≤∞"),
        "person.address.city": ("Za", simple("Type1", BaseFont=name("/ZapfDingbats")), "✔✖➜"),
        "person.address.postcode": ("T3", type3, "A€A"),
        "notes": ("Silent", silent, "Größe"),
        "amount": ("Mapped", mapped, "HALLO"),
    }
    for annotation in writer.pages[0]["/Annots"]:
        widget, full = annotation.get_object(), ""
        node = widget
        while node is not None:
            full = ".".join(filter(None, [node.get("/T"), full]))
            node = node["/Parent"].get_object() if "/Parent" in node else None
        if full in cases:
            key, font, _ = cases[full]
            fonts[name("/" + key)] = writer._add_object(font)
            widget[name("/DA")] = G.TextStringObject(f"0 g /{key} 12 Tf")
            for old in ("/AP", "/MaxLen"):
                widget.pop(old, None)
            if "/Ff" in widget:
                widget[name("/Ff")] = number(widget["/Ff"] & 1 << 12)
    writer.write(path)
    telchar("fill", path, *(f"{field}={text}" for field, (_, _, text) in cases.items()), "--output", output)
    rects = {w.field_name: w.rect for w in fitz.open(output)[0].widgets()}
    # Without ToUnicode, MuPDF does not tell the characters; the codes count.
    # Those of ZapfDingbats are in the order of Unicode (Annex D.6): 21 is
    # U+2701, and D8 is U+2798.
    codes = {
        "Za": lambda c: bytes([ord(c) - 0x2701 + 0x21 if ord(c) < 0x2760 else ord(c) - 0x2798 + 0xD8]),
        "Silent": lambda c: inter.has_glyph(ord(c)).to_bytes(2, "big"),
    }
    contents = [a.get_object()["/AP"]["/N"].get_object() for a in pypdf.PdfReader(output).pages[0]["/Annots"]]
    for field, (key, _, text) in cases.items():
        if key not in codes:
            assert words(output, rects[field]) == text, (field, text, words(output, rects[field]))
            continue
        content, = [s for s in contents if hasattr(s, "get_data") and f"/{key} ".encode() in s.get_data()]
        shown = [o for o, operator in G.ContentStream(content, None).operations if operator == b"Tj"]
        assert shown[0][0].original_bytes == b"".join(map(codes[key], text)), (field, shown)
    # Characters that a font lacks are not left out silently.
    message = subprocess.run([CLI, "fill", path, "amount=a", "--output", output + "2"], capture_output=True, text=True)
    assert message.returncode != 0 and not os.path.exists(output + "2")


def main():
    read()
    with tempfile.TemporaryDirectory() as folder:
        filled_by_others(folder)
        forms_of_others(folder)
        special_fonts(folder)
    print("ok   forms")


if __name__ == "__main__":
    sys.exit(main())
