"""Independent check of interactive forms (development tool only).

- pypdf and MuPDF read the fields and values of the forms example;
- MuPDF shows the values at the right places, and differently after filling;
- MuPDF and pypdf fill in a form that Telchar created, and Telchar reads it;
- Telchar fills in a form that MuPDF created, and both read it.

usage: python -I tools/verify_forms.py   (after `cargo build -p telchar-cli`)
"""
import os
import subprocess
import sys
import tempfile

import fitz
import pypdf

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


def main():
    read()
    with tempfile.TemporaryDirectory() as folder:
        filled_by_others(folder)
        forms_of_others(folder)
    print("ok   forms")


if __name__ == "__main__":
    sys.exit(main())
