"""Checks the example edited.pdf with other programs (development tool): the
changes of attached files, collection, viewports, parts and requirements.

Run from the repository root: python -I tools/verify_edited.py
"""
import io
import subprocess
import sys

import fitz
from pypdf import PdfReader

PATH = "examples/output/edited.pdf"
failed = False


def check(name, ok):
    global failed
    failed |= not ok
    print("ok  " if ok else "FAIL", name)


data = open(PATH, "rb").read()
first = data.index(b"%%EOF") + 6
before, after = (PdfReader(io.BytesIO(d), strict=True) for d in (data[:first], data))
old, new = before.trailer["/Root"], after.trailer["/Root"]
check("the first revision is complete", sorted(before.attachments) == ["<1>garden.txt", "<1>house.txt"])
check("pypdf finds the files in their folders", sorted(after.attachments) == ["<1>garden.txt", "<2>house.txt"])
check("  with their data", after.attachments["<1>garden.txt"] == [b"Notes: new\n"]
      and after.attachments["<2>house.txt"] == [b"Notes: house.txt\n"])


def folders(folder, depth=0):
    while folder is not None:
        folder = folder.get_object()
        yield depth, folder["/ID"], folder["/Name"]
        if "/Child" in folder:
            yield from folders(folder["/Child"], depth + 1)
        folder = folder.get("/Next")


collection = new["/Collection"]
check("the folders are renamed and added",
      sorted(folders(collection["/Folders"])) == [(0, 0, "Files"), (1, 1, "Old drafts"), (1, 2, "Final")])
check("  as the same objects", collection.raw_get("/Folders").idnum == old["/Collection"].raw_get("/Folders").idnum)
check("the collection has another field", sorted(collection["/Schema"]) == ["/Type", "/pages", "/state"])
check("  and begins with the moved file", collection["/D"] == "<2>house.txt")

specs = new["/Names"]["/EmbeddedFiles"]["/Names"]
items = {str(k): {a: b for a, b in v.get_object()["/CI"].items() if a != "/Type"}
         for k, v in zip(specs[::2], specs[1::2])}
check("the files have values for it", items == {"<1>garden.txt": {"/pages": 1}, "<2>house.txt": {"/state": "final"}})

views = [page["/VP"][0] for page in after.pages]
check("both pages have a viewport", all(v["/BBox"] == [40, 200, 380, 500] for v in views))
check("  with a scale", all(v["/Measure"]["/R"] == "1 cm = 1 m" for v in views) and "/VP" not in before.pages[0])

root = new["/DPartRoot"]["/DPartRootNode"]
parts = [p.get_object() for p in root["/DParts"][0]]
check("there are two document parts", [p["/DPM"]["/Customer"] for p in parts] == ["Ada", "Grace"])
check("  one for each page", [p["/Start"] for p in parts] == list(after.pages)
      and [page["/DPart"] for page in after.pages] == parts)
check("  the first is the object of the old part",
      root["/DParts"][0][0].idnum == old["/DPartRoot"].raw_get("/DPartRootNode").idnum)

first, second = new["/Requirements"]
check("the requirement is still there", first == old["/Requirements"][0] and first["/S"] == "/Collection")
check("  and one for encryption is new", second["/S"] == "/Encryption" and second["/Encrypt"]["/V"] == 5
      and not {"/O", "/U", "/OE", "/UE", "/P", "/Perms"} & set(second["/Encrypt"]))

doc = fitz.open(PATH)
check("MuPDF finds the files", sorted(doc.embfile_names()) == ["<1>garden.txt", "<2>house.txt"])
check("  and shows the same pages", [p.get_text().strip() for p in doc] == ["Plan of the house", "Plan of the garden"])
result = subprocess.run(["C:/Program Files/qpdf 12.2.0/bin/qpdf.exe", "--check", PATH], capture_output=True)
check("qpdf finds no errors", result.returncode == 0)
sys.exit(failed)
