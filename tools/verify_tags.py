"""Independent verification of tagged PDF output (development tool only).

Walks the structure tree with pypdf, independently of Telchar, and checks
with the text extracted by pdfminer.six which marked content belongs to which
element, that every content item is used exactly once and that the parent
tree leads back to its element.

usage: python -I tools/verify_tags.py <file.pdf>...
"""
import sys


def content_by_mcid(path):
    """(page number, mcid) -> text, read by pdfminer.six. Content items of form
    XObjects have the object number of the form in place of the page."""
    from pdfminer.converter import PDFLayoutAnalyzer
    from pdfminer.pdfinterp import PDFPageInterpreter, PDFResourceManager
    from pdfminer.pdfpage import PDFPage
    from pdfminer.pdftypes import stream_value
    from pdfminer.psparser import literal_name

    found = {}

    class Device(PDFLayoutAnalyzer):
        page = 0
        stack = []
        forms = []

        def begin_tag(self, tag, props=None):
            mcid = props.get("MCID") if isinstance(props, dict) else None
            self.stack.append(None)
            if mcid is not None:
                key = (self.forms[-1] if self.forms else self.page, mcid)
                assert key not in found, f"MCID used twice: {key}"
                found[key] = ""
                self.stack[-1] = key

        def end_tag(self):
            self.stack.pop()

        def render_char(self, matrix, font, fontsize, scaling, rise, cid, ncs, graphicstate):
            items = [m for m in self.stack if m is not None]
            if items:
                found[items[-1]] += font.to_unichr(cid)
            return font.char_width(cid) * fontsize * scaling

    class Interpreter(PDFPageInterpreter):
        def do_Do(self, name):
            form = stream_value(self.xobjmap[literal_name(name)])
            owner = "StructParents" in form.attrs
            if owner:
                device.forms.append(f"form {form.objid}")
            super().do_Do(name)
            if owner:
                device.forms.pop()

    manager = PDFResourceManager()
    device = Device(manager)
    interpreter = Interpreter(manager, device)
    with open(path, "rb") as f:
        for i, page in enumerate(PDFPage.get_pages(f)):
            device.page, device.stack = i, []
            interpreter.process_page(page)
            assert not device.stack, "unbalanced marked content"
    return found


def flatten(node):
    node = node.get_object()
    if "/Nums" in node:
        nums = node["/Nums"]
        return {int(nums[i]): nums[i + 1] for i in range(0, len(nums), 2)}
    out = {}
    for kid in node["/Kids"]:
        out.update(flatten(kid))
    return out


def verify(path):
    from pypdf import PdfReader

    reader = PdfReader(path, strict=True)
    catalog = reader.trailer["/Root"]
    assert catalog["/MarkInfo"]["/Marked"], "Marked is not true"
    root = catalog["/StructTreeRoot"]
    pages = {p.indirect_reference.idnum: i for i, p in enumerate(reader.pages)}
    parents = flatten(root.raw_get("/ParentTree"))
    texts = content_by_mcid(path)
    used, links = set(), set()

    def walk(ref, parent, depth):
        e = ref.get_object()
        assert e.raw_get("/P").idnum == parent, f"wrong P in {ref}"
        kids = e.get("/K", [])
        kids = kids if isinstance(kids, list) else [e.raw_get("/K")]
        notes = [f"{k[1:]}={e[k]!r}" for k in ("/Alt", "/Lang", "/ActualText", "/T") if k in e]
        print("  " * depth + e["/S"][1:], *notes)
        for kid in kids:
            value = kid.get_object()
            if isinstance(value, int) or value.get("/Type") == "/MCR":
                mcid = value if isinstance(value, int) else value["/MCID"]
                holder = e if isinstance(value, int) or "/Pg" not in value else value
                page = pages[holder.raw_get("/Pg").idnum]
                stream = None if isinstance(value, int) or "/Stm" not in value else value.raw_get("/Stm")
                key = (f"form {stream.idnum}" if stream else page, int(mcid))
                assert key in texts, f"no marked content {key}"
                assert key not in used, f"content item used twice: {key}"
                used.add(key)
                owner = stream.get_object() if stream else reader.pages[page]
                back = parents[owner["/StructParents"]].get_object()[mcid]
                assert back.idnum == ref.idnum, f"parent tree is wrong for {key}"
                where = f"page {page + 1}" + (f", {key[0]}" if stream else "")
                print("  " * (depth + 1) + f"[{where}] {texts[key]!r}")
            elif value.get("/Type") == "/OBJR":
                annotation = value["/Obj"]
                assert parents[annotation["/StructParent"]].idnum == ref.idnum, "parent tree is wrong for an annotation"
                links.add(value.raw_get("/Obj").idnum)
                print("  " * (depth + 1) + f"[{annotation['/Subtype'][1:]}] {annotation.get('/Contents')!r}")
            else:
                walk(kid, ref.idnum, depth + 1)

    top = root.raw_get("/K")
    for kid in top if isinstance(top, list) else [top]:
        walk(kid, catalog.raw_get("/StructTreeRoot").idnum, 0)
    assert used == set(texts), f"content items missing from the structure: {set(texts) - used}"
    annotations = {a.idnum: a.get_object() for p in reader.pages for a in p.get("/Annots", [])}
    tagged = {number for number, a in annotations.items() if "/StructParent" in a}
    assert tagged == links, "annotations missing from the structure"
    artifacts = sorted(a["/Subtype"][1:] for number, a in annotations.items() if number not in tagged)
    if artifacts:
        print("annotations that are artifacts:", ", ".join(artifacts))
    print(f"ok   {path}: {len(used)} content items, {len(links)} annotations")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    for p in sys.argv[1:]:
        verify(p)
