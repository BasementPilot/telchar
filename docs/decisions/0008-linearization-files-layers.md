# ADR 0008: Linearization, attached files and layers

Date: 2026-12-15. Status: accepted.

**Linearization rewrites the numbers, not the document.** `FileWriter` builds
all objects as usual; with `set_linearized` they are then divided into the
parts of Annex F, renumbered, serialized once and measured. Only then are the
hint tables and both cross-reference sections written. References to objects
that do not exist become null, which is what they mean (7.3.10), so that they
cannot hit another object after renumbering.

**The recommended layout, and only that.** Catalog and document-level objects,
hint stream, first page, other pages, shared objects, everything else. There
is no overflow hint stream. Inherited page attributes are copied into the
pages (F.3.7), because page tree nodes are at the end.

**What a page needs is found by following references.** The search stops at
other pages, page tree nodes, the catalog, structure elements, document parts
and embedded files: they belong to the document, even if a link of the page
leads to them. This can add objects to a page that a viewer does not need to
paint it, but never misses one.

**Object streams only at the end.** Objects of pages stay uncompressed even
with `XrefMode::ObjectStreams`, so that hint tables give exact places. The
objects of part 9 are compressed for each category separately.

**Features without hint tables are refused** (until ADR 0030)**.** Article threads, thumbnail
images and renditions raise `Unsupported`; a file without their tables would
not be wrong, but the standard describes where their objects belong.

**A changed file is an ordinary file.** Updates and signatures append to the
file, so `L` no longer matches and `PdfFile::is_linearized` is false (F.3.3).
Nothing is checked then. Otherwise `check_file` compares the hint tables with
the places and references of all objects.

**Checked without Telchar.** No independent validator was available, so
`tools/verify_linearization.py` was written from Annex F. It parses both
sections and the hint tables itself and renders the first page from its byte
range alone.

**Files are objects, uses are separate.** `add_file` returns a `FileId`, which
can be listed in the name tree, associated with the document, pages, elements,
content and XObjects, and shown as an annotation, in any combination. Size and
checksum are always written. Associated files need a modification date and a
media type (14.13.2); the missing date is an error, because Telchar does not
read the clock. Names that come from documents are never used as paths; the
command-line tool cleans them and does not overwrite files.

**Encrypting only attached files.** `AuthEvent` stays `DocOpen`, as 7.6.4.1
demands for the standard security handler, so conforming readers ask for the
password on opening although only the files need it. Files of other writers
with `EFOpen` open without password as `Access::Locked`. MuPDF 1.27 ignores
`EFF` and returns the encrypted bytes of such files.

**Layers are conditions.** Content, XObjects and annotations belong to a layer
or to a `Visibility` condition. Conditions are written as simple membership
policies where these mean exactly the same, and as `VE` otherwise, for old
readers. The automatic states for printing, export, magnification and
language (`AS`) follow from the usage of the layers. Reading evaluates states
for a given `LayerContext`; nothing is applied without being asked.

**Not implemented at the time** (see ADR 0016, 0025, 0030)**:** portable collections (7.11.6), related files (`RF`),
unencrypted wrapper documents (7.6.7), overflow hint streams, and hint tables
for threads, thumbnails and renditions.
