"""Independent check of documents put together from others (development tool
only).

    cargo build -p telchar-cli
    python -I tools/verify_assembly.py [<file.pdf>...]

Without arguments, for examples/output/assembled.pdf and all examples; else
for the given files. `telchar assemble` makes a new file from each one: its
pages with even numbers in the reverse order, all pages of forms.pdf, and the
pages again. Then

1. qpdf finds no error in the structure of the file, and pypdf opens it in
   strict mode with the right number of pages;
2. MuPDF draws each page like the page that it comes from, with the same text;
   where output intents moved to the pages, which MuPDF does not read there,
   Telchar draws them alike;
3. the links of each page are the same, and lead to the same pages (MuPDF),
   apart from those whose page is missing;
4. the outline has the items of the documents whose pages are there;
5. each page has the same form fields as before, and fields with the same name
   only where both come from one field (pypdf);
6. the parent tree of the structure gives each marked content of a page the
   same types of elements as before (pypdf).

TELCHAR names another program than target/debug/telchar.
"""
import glob
import io
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

import fitz
import pypdf

sys.stdout.reconfigure(encoding="utf-8")
fitz.TOOLS.mupdf_display_errors(False)
TOOL = os.path.abspath(os.environ.get("TELCHAR") or "target/debug/telchar" + (".exe" if os.name == "nt" else ""))
QPDF = shutil.which("qpdf") or next(iter(pathlib.Path("C:/Program Files").glob("qpdf*/bin/qpdf.exe")), None)
SECOND = "examples/output/form-filled.pdf"


def types(reader, page):
    """The types of the parents of each content item of a page."""
    root = reader.trailer["/Root"].get("/StructTreeRoot")
    root = root and root.get_object()
    number = page.get("/StructParents")
    if root is None or number is None or "/ParentTree" not in root:
        return []

    def find(node):
        numbers = node.get("/Nums", [])
        for key, value in zip(numbers[::2], numbers[1::2]):
            if key == number:
                return value.get_object()
        for kid in node.get("/Kids", []):
            found = find(kid.get_object())
            if found is not None:
                return found
        return None

    def empty(value):
        return value is None or isinstance(value.get_object(), pypdf.generic.NullObject)

    def path(element):
        out = []
        element = element.get_object()
        while not empty(element) and "/S" in element:
            out.append(re.sub(r"_\d+$", "", element["/S"]))
            element = element["/P"].get_object() if "/P" in element else None
        return out[0]

    found = find(root["/ParentTree"])
    return [] if empty(found) else [None if empty(e) else path(e) for e in found]


def widgets(page):
    """The full names of the fields on a page, and their values."""
    out = []
    for annotation in page.get("/Annots", []) or []:
        annotation = annotation.get_object()
        if annotation is None or annotation.get("/Subtype") != "/Widget":
            continue
        names, node, value = [], annotation, None
        while node is not None:
            if "/T" in node:
                names.append(str(node["/T"]))
            value = node.get("/V") if value is None else value
            node = node["/Parent"].get_object() if "/Parent" in node else None
        is_signature = value is not None and hasattr(value.get_object(), "get") and "/ByteRange" in value.get_object()
        out.append((".".join(reversed(names)), None if value is None or is_signature else str(value)))
    return out


def bare(name):
    """A field name without the number that makes it unique."""
    root, dot, rest = name.partition(".")
    return re.sub(r"_\d+$", "", root) + dot + rest


def links(page):
    return [link for link in page.get_links() if link["kind"] != fitz.LINK_NONE]


def goal(document, link):
    """The page to which a link leads, if it is one of the document."""
    if link["kind"] not in (fitz.LINK_GOTO, fitz.LINK_NAMED):
        return None
    if document.xref_get_key(link["xref"], "A/S")[1] == "/Named":
        # The next page, for example.
        return None
    # PyMuPDF has some numbers from 0, and some as text and from 1.
    page = link.get("page", -1)
    page = int(page) - 1 if isinstance(page, str) else page
    return page if page >= 0 else None


def drawn(path, page, folder):
    """A picture of a page by Telchar, which reads output intents of pages."""
    picture = os.path.join(folder, "page.png")
    if os.path.exists(picture):
        os.remove(picture)
    command = [TOOL, "render", path, "--page", str(page + 1), "--dpi", "40", "--output", picture]
    subprocess.run(command, capture_output=True, timeout=600, check=True)
    return fitz.Pixmap(picture).samples


def leads_nowhere(document, link):
    """Whether a link goes to a destination that the document does not have;
    Telchar removes it."""
    # MuPDF gives actions such as NextPage either kind.
    named = document.xref_get_key(link["xref"], "A/S")[1] == "/Named"
    return link["kind"] in (fitz.LINK_GOTO, fitz.LINK_NAMED) and not named and goal(document, link) is None


def open_all(path, strict=False):
    # From memory, so that Windows can delete the file.
    data = pathlib.Path(path).read_bytes()
    return fitz.open(stream=data, filetype="pdf"), pypdf.PdfReader(io.BytesIO(data), strict=strict)


def compare(path, folder, checks):
    try:
        document, reader = open_all(path)
    except (fitz.FileDataError, pypdf.errors.PdfReadError, NotImplementedError) as error:
        # Newer kinds of encryption.
        return f"not compared: {error}"
    if document.needs_pass or not document.page_count:
        return "not compared: " + ("encrypted" if document.needs_pass else "no pages")
    second, second_reader = open_all(SECOND)
    count = document.page_count
    chosen = list(range(0, count, 2))[::-1]
    target = os.path.join(folder, "new.pdf")
    if os.path.exists(target):
        os.remove(target)
    selection = ",".join(str(i + 1) for i in chosen)
    command = [TOOL, "assemble", f"{path}={selection}", SECOND, path, "--output", target, "--remove-signatures", "--decrypt"]
    run = subprocess.run(command, capture_output=True, timeout=600)
    if run.returncode:
        return "refused: " + run.stderr.decode("utf-8", "replace").strip()
    if QPDF:
        result = subprocess.run([QPDF, "--check", target], capture_output=True, timeout=600)
        old = subprocess.run([QPDF, "--check", path], capture_output=True, timeout=600)
        assert result.returncode <= old.returncode, (path, result)
    # MuPDF only knows output intents of the document, not of pages (PDF 2.0).
    moved = b"output intents differ" in run.stdout
    fitz.TOOLS.set_icc(not moved)
    (document, _), (second, _) = open_all(path), open_all(SECOND)
    new, new_reader = open_all(target, strict=True)
    groups = [(document, reader, chosen), (second, second_reader, list(range(second.page_count))), (document, reader, list(range(count)))]
    assert new.page_count == len(new_reader.pages) == sum(len(pages) for _, _, pages in groups), path
    has_signatures = b"/ByteRange" in open(path, "rb").read()
    start = 0
    names = set()
    for old, old_reader, pages in groups:
        place = {page: start + i for i, page in enumerate(pages)}
        group_names = set()
        for page, index in place.items():
            before, after = old[page], new[index]
            where = (path, page + 1, index + 1)
            assert before.rect == after.rect and before.rotation == after.rotation, where
            if not has_signatures:
                one, other = before.get_pixmap(dpi=40).samples, after.get_pixmap(dpi=40).samples
                if one != other:
                    # Without profiles, MuPDF still blends in another space.
                    most = max(abs(a - b) for a, b in zip(one, other))
                    if moved and most > 8:
                        most = max(abs(a - b) for a, b in zip(drawn(path, page, folder), drawn(target, index, folder)))
                    assert moved and most <= 8, ("picture", most, *where)
            # The looks of signatures are removed with them.
            assert has_signatures or before.get_text() == after.get_text(), ("text", *where)
            checks["pages"] += 1

            kept = [link for link in links(before) if not leads_nowhere(old, link)]
            kept = [link for link in kept if goal(old, link) is None or goal(old, link) in place]
            found = links(after)
            assert len(kept) == len(found), ("links", *where, kept, found)
            for one, other in zip(kept, found):
                assert one["kind"] == other["kind"] and one["from"] == other["from"], ("link", *where, one, other)
                if goal(old, one) is not None:
                    assert place[goal(old, one)] == goal(new, other), ("link", *where, one, other)
                assert one.get("uri") == other.get("uri"), ("link", *where)
                checks["links"] += 1

            one, other = widgets(old_reader.pages[page]), widgets(new_reader.pages[index])
            assert [bare(n) for n, _ in one] == [bare(n) for n, _ in other], ("fields", *where, one, other)
            for (_, value), (name, new_value) in zip(one, other):
                assert value == new_value or new_value == "/Off", ("value", *where, name, value, new_value)
                group_names.add(name)
                checks["fields"] += 1

            one, other = types(old_reader, old_reader.pages[page]), types(new_reader, new_reader.pages[index])
            if other or not any("logical structure" in line for line in run.stdout.decode("utf-8").splitlines()):
                one = [t and re.sub(r"_\d+$", "", t) for t in one]
                assert [a for a in one if a] == [b for b in other if b], ("structure", *where, one, other)
                checks["structure"] += len(other)
        assert not names & {n for n in group_names if n}, ("names", path, names & group_names)
        names |= {n for n in group_names if n}
        start += len(pages)

    # All items of the whole documents are there in the same order.
    titles = [title for _, title, _ in new.get_toc()]
    for old in (second, document):
        rest = iter(titles)
        for title in [title for _, title, page in old.get_toc() if page > 0]:
            assert title in rest, ("outline", path, title, titles)
            checks["outline"] += 1
    return None


def main():
    files = sys.argv[1:] or sorted(glob.glob("examples/output/*.pdf"))
    checks = dict.fromkeys(["pages", "links", "fields", "structure", "outline"], 0)
    refused = []
    with tempfile.TemporaryDirectory() as folder:
        for path in files:
            result = compare(path, folder, checks)
            if result:
                refused.append((path, result))
    for path, reason in refused:
        print(f"{path}: {reason}")
    # An encrypted document in another one, and those with a password.
    is_expected = [os.path.basename(p) == "wrapper.pdf" or "encrypted" in p for p, _ in refused]
    assert sys.argv[1:] or all(is_expected), refused
    print(f"{len(files) - len(refused)} files:", ", ".join(f"{n} {what}" for what, n in checks.items()), "" if QPDF else "(without qpdf)")
    print("assembly ok")


main()
