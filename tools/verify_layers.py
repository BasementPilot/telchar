"""Independent check of the layers example with MuPDF (development tool only):
which layers it finds, and what a page looks like in different states.

usage: python -I tools/verify_layers.py
"""
import fitz

PATH = "examples/output/layers.pdf"
BLUE, ORANGE, GREEN, RED, WHITE = (217, 230, 255), (255, 230, 204), (0, 128, 0), (255, 0, 0), (255, 255, 255)


def switch(doc, *names):
    """Clicks on entries of the list of layers."""
    for entry in doc.layer_ui_configs():
        if entry["text"] in names:
            doc.set_layer_ui_config(entry["number"], 1)


def look(doc):
    """Colours of a room, of a detail, of the note, and the visible text."""
    page = doc[0]
    pixmap = page.get_pixmap()

    def color(x, y):
        return pixmap.pixel(x, 300 - y)

    def near(a, b):
        return all(abs(p - q) <= 2 for p, q in zip(a, b))

    room, detail, note = color(105, 105), color(65, 65), color(155, 145)
    text = page.get_text().split()
    grid = near(color(20, 5), (179, 179, 179)) or near(color(20, 5), (217, 217, 217)) or color(20, 5) != WHITE
    return near(room, BLUE), near(detail, GREEN), near(note, RED), grid, text


def main():
    doc = fitz.open(PATH)
    groups = {value["name"]: xref for xref, value in doc.get_ocgs().items()}
    assert list(groups) == ["Rooms", "Grid", "English", "Deutsch", "Draft mark", "Details"], groups
    assert {e["text"] for e in doc.layer_ui_configs() if e["on"]} == {"Rooms", "English"}
    entries = [(e["text"], e["type"], e["depth"]) for e in doc.layer_ui_configs()]
    assert ("Details", "checkbox", 1) in entries and ("Language", "label", 0) in entries, entries
    assert ("English", "radiobox", 1) in entries and ("Deutsch", "radiobox", 1) in entries, entries
    assert [c["name"] for c in doc.get_layers()] == ["Construction"]

    kitchen = ["Kitchen", "Living", "room"]
    assert look(doc) == (True, False, False, False, kitchen), look(doc)
    switch(doc, "Details", "Grid")
    assert look(doc) == (True, True, False, True, kitchen), look(doc)
    doc = fitz.open(PATH)
    # The choice of a language turns the other one off.
    switch(doc, "Rooms", "Deutsch", "Details")
    assert look(doc) == (False, False, True, False, ["Küche", "Wohnzimmer"]), look(doc)
    # The other configuration.
    doc = fitz.open(PATH)
    doc.switch_layer(0)
    room, detail, note, grid, text = look(doc)
    assert room and detail and grid and not note and text == ["Küche", "Wohnzimmer"], look(doc)
    print("ok   layers")


main()
