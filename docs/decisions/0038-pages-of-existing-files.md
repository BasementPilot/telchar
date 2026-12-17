# ADR 0038: Putting pages of existing documents together

Date: 2026-12-17. Status: accepted.

**One operation.** Merging, splitting and reordering are the same thing: a new document from pages of others.
`DocumentAssembly::append` adds the chosen pages of a document in any order, `finish` writes the file.
`Document::with_pages` is the short form for one document. A page that shall be there twice is appended twice; within
one selection it can only be once, as links to it would not know which one is meant.

**A new file, not an update.** Pages that are left out are really missing, with everything that only they use. So
nothing of them stays hidden in the file. The price is that signatures cannot stay valid: signed documents are refused
unless `remove_signatures` permits to remove them. In the same way, encryption is never lost unnoticed: the new file gets
one, or `decrypt` permits to do without. The permission to assemble (Table 22) is respected.

**What belongs to the pages comes with them**: resources, annotations, form fields with their hierarchy, outline items,
named destinations, page labels, layers with their states, articles, the structure with the parent tree, attached files,
named scripts, output intents. Objects that are equal, such as fonts of two files from one program, are written once.

**What would lead nowhere is removed**, not left as a link to nothing: links, outline items and actions whose page is
missing. An outline item stays if an item below it has a goal.

**What is ambiguous gets a new name.** Form fields with one name share one value, so the field of a second document gets
another name, also in the actions that name it. The same holds for named destinations, attached files, and structure types
that have another role in each document.

**Some things exist once in a document.** The first document decides about metadata, language, viewer preferences and how
the file opens, unless `set_metadata` is called. Output intents that differ go to the pages (PDF 2.0).

**Claims are removed.** Whether the new file follows PDF/A, PDF/X, PDF/UA or WTPDF is open, so the identification in the
metadata goes. `MarkInfo` says that the file is tagged only if all documents are.

**The notes say what is missing or has changed.** `Assembled::notes` is for persons. Damaged parts that are not needed
for the pages, such as an outline that cannot be read, are left out with a note; a damaged page is an error, and then
the assembly cannot be used any more, so that no half document gets into a file.

**Refused:** pages that XFA generates, and wrappers of encrypted documents, whose content is the document inside.

**How it was tested:** `tools/verify_assembly.py` makes a new file from each example (some pages in the reverse order, a
form, and the example again) and compares each page with the one it comes from: picture, text, links and their goals
(MuPDF), fields, values and the types of the structure elements (pypdf), and the file with qpdf. `check` reports nothing new in 243 files
of other programs, whose pages look the same before and after in the pictures of Telchar (local test, not in the repository).
