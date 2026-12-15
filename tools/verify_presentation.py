"""Independent check of the presentation example with MuPDF and pypdf
(development tool only): links, boundaries, steps, articles, thumbnails, and
the event of the calculated field.

usage: python -I tools/verify_presentation.py
"""
import fitz
from fitz import mupdf
from pypdf import PdfReader

PATH = "examples/output/presentation.pdf"


def play(page, catalog):
    """Goes forward through the steps of a page as 12.4.4.2 describes and
    returns the layers that are on after each step."""
    on = {str(g.get_object()["/Name"]): True for g in catalog["/OCProperties"]["/OCGs"]}
    states = []

    def run(action):
        while action is not None:
            action = action.get_object()
            if action["/S"] == "/SetOCGState":
                mode = None
                for item in action["/State"]:
                    if isinstance(item, str):
                        mode = item
                    else:
                        name = str(item.get_object()["/Name"])
                        on[name] = {"/ON": True, "/OFF": False, "/Toggle": not on[name]}[mode]
            else:
                assert action["/S"] == "/Trans" and action["/Trans"]["/S"] == "/Dissolve"
            action = action.get("/Next")

    node, previous = page["/PresSteps"], None
    while node is not None:
        node = node.get_object()
        assert (node.get("/Prev") and node["/Prev"].get_object()) == previous
        if "/NA" in node:
            run(node["/NA"])
        states.append("".join("x" if v else "-" for v in on.values()))
        previous, node = node, node.get("/Next")
    return states


def main():
    doc = fitz.open(PATH)
    assert (doc.pagemode, doc.pagelayout) == ("UseOutlines", "SinglePage")
    assert len(doc) == 4
    for number, page in enumerate(doc):
        assert page.trimbox.width == 480 and page.bleedbox.width == 498, (page.trimbox, page.bleedbox)
        # MuPDF resolves the named actions.
        targets = [link["page"] for link in page.get_links()]
        assert targets == [max(number - 1, 0), min(number + 1, 3)], targets
        xref = int(doc.xref_get_key(page.xref, "Thumb")[1].split()[0])
        image = fitz.Pixmap(doc, xref)
        corner = page.get_pixmap().pixel(1, 1)
        assert (image.width, image.height) == (48, 27)
        assert all(abs(a - b) <= 1 for a, b in zip(image.pixel(5, 5), corner)), (image.pixel(5, 5), corner)

    fields = {w.field_name: w for w in doc[3].widgets()}
    assert "getField" in fields["Total"].script_calc
    # getField() of this MuPDF version returns null, also for forms that MuPDF
    # itself made, so another program takes the place of the script. This shows
    # that MuPDF finds it (CO and AA) and runs it when a value changes.
    doc.xref_set_key(fields["Total"].xref, "AA/C/JS", "(event.value = 8 * 7;)")
    pdf = mupdf.pdf_document_from_fz_document(doc)
    mupdf.pdf_enable_js(pdf)
    ran = "scripts not run: MuPDF without ECMAScript"
    if mupdf.pdf_js_supported(pdf):
        root = mupdf.pdf_dict_gets(mupdf.pdf_trailer(pdf), "Root")
        listed = mupdf.pdf_dict_gets(mupdf.pdf_dict_gets(root, "AcroForm"), "Fields")
        mupdf.pdf_set_field_value(pdf, mupdf.pdf_array_get(listed, 0), "8", 0)
        mupdf.pdf_calculate_form(pdf)
        total = mupdf.pdf_field_value(mupdf.pdf_array_get(listed, 2))
        assert float(total) == 56, total
        ran = "calculation triggered"

    reader = PdfReader(PATH)
    catalog = reader.trailer["/Root"]
    preferences = catalog["/ViewerPreferences"]
    assert preferences == {"/FitWindow": True, "/DisplayDocTitle": True, "/PrintScaling": "/None"}, preferences
    assert catalog["/AA"]["/WP"]["/S"] == "/JavaScript"
    assert [p.get("/Trans", {}).get("/S") for p in reader.pages] == ["/Fade", "/Push", None, None]
    states = play(reader.pages[1], catalog)
    assert states == ["---", "x--", "xx-", "xxx", "xxx"], states

    thread = catalog["/Threads"][0].get_object()
    assert thread["/I"]["/Title"] == "A long story"
    pages = [p.indirect_reference.idnum for p in reader.pages]
    story, beads = [], []
    bead = first = thread.raw_get("/F")
    while not beads or bead.idnum != first.idnum:
        beads.append(bead)
        d = bead.get_object()
        assert d["/N"].raw_get("/V").idnum == bead.idnum and d.raw_get("/T").get_object() == thread
        number = pages.index(d.raw_get("/P").idnum)
        assert bead.idnum in [b.idnum for b in reader.pages[number]["/B"]]
        # The text in the rectangles of the beads, in order.
        page = doc[number]
        area = fitz.Rect(*map(float, d["/R"])) * page.transformation_matrix
        story += page.get_text(clip=area).split()
        bead = d.raw_get("/N")
    assert len(beads) == 3
    story = " ".join(story)
    assert story.startswith("A long story") and "on the right and ends on the next page" in story, story
    assert reader.outline[2].title == "Read the article"
    print(f"ok: 4 pages, {len(states)} steps, {len(beads)} parts of an article, {ran}")


if __name__ == "__main__":
    main()
