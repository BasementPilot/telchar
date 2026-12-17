# ADR 0030: Changing existing files, templates with fields, hybrid files, all hint tables

Date: 2026-12-16. Status: accepted. Extends ADR 0008, 0009, 0015 to 0018, 0025, 0028 and 0029, and settles what these left
out for existing files.

## Form fields on templates (12.7.7)

**Fields of a template are not in the form.** A template is no page, so its fields are not in `Fields`; only the widgets
lead to them. All widgets of such a field are on one template. `check` examines these fields like others.

**A page gets copies.** If the form has a field of the same name, the new ones are placed below a new field
`P<page>_<template>`, which is the naming that 12.7.7 describes. With `rename(false)`, the widgets belong to the existing
field and show its value, provided that type, options and flags agree. `DA` and `Q` stay with the field (Table 228); a
widget has its own only where they differ. Signature fields never get a second widget, and one
that is signed is not copied: the signature would not fit the new file. A field that could not be read afterwards is
refused, because it would make the whole form unreadable.

**Several templates on one page:** the later ones are drawn as form XObjects on top of the first, with the same rotation.
Such a page has no `TemplateInstantiated`, which can name only one.

**Templates of other files** are copied with everything that they need. Fonts of their form are merged under new names if
necessary. Optional content is not: the groups would need the configuration of the other file, so the content is always
visible.

**Form data** name templates, and sometimes other files. `import_pages` makes the pages and returns the data with the names
that the fields got; `FormFiller::import` then sets the values. Telchar opens no files by itself, so the caller supplies
them, and files that are missing are named.

**After signing,** a new field is permitted if it and its widgets equal those of the template in the signed revision except
for what filling in changes, its name is new, and no signature locks it. All widgets of the template have to be there, and
the page counts have to be right, because a reader could otherwise hide signed pages. Existing fields never get widgets in a
signed file. Pages are not added to signed files with document parts, because their hierarchy must not change.

An inserted page belongs to the document part of the page before it.

## `DocumentEditor`

**One editor, one incremental update.** `Document::edit` changes attached files, folders, the collection, viewports, document
parts and requirements. It uses the types and the code of `DocumentBuilder`, so that new and changed files follow the same
rules. What was not touched keeps its objects; without a change, the bytes stay the same.

**Signed files are refused,** because none of these changes is permitted after signing. So are files whose permissions forbid
modifying, unless they were opened by the owner.

**Folders keep their numbers,** because the names of files refer to them. Only empty folders can be removed. Unknown entries
of a collection are kept, except in the schema, the sorting and the like if the caller replaces the collection.

**Wrapper documents** (7.6.7) refuse changes of their attachments and collection, which the standard prescribes.

## Requirements (12.11)

`Requirement::encryption` describes the parameters of an `Encryption` without passwords, recipients and salts: whoever reads
the requirement learns the method, nothing else. Requirements of vendors need a prefix of four characters. Versions as
extensions dictionaries have exactly one extension.

## Hybrid-reference files (7.5.8.4)

**Hidden are objects that only newer features use:** those that are reachable only through the structure, layers,
collection, requirements or document parts. Old readers see them as free. If there are none, the file gets an ordinary
table. The last section has the subsection `0 0` and refers to the cross-reference stream.

Encryption is refused, because programs that need a cross-reference table cannot decrypt AES-256, and linearization is,
because Annex F and 7.5.8.4 cannot both decide the place of the sections.

## Linearized files (Annex F)

**Threads, thumbnails and renditions have their hint tables,** also empty ones where Table F.2 requires them. Beads are with
their page. An overflow hint stream is written on request only.

**Columns begin at byte boundaries.** F.4.1 does not say so. All files of Adobe's programs that were examined do it, and qpdf
expects it. Without this, qpdf reports errors in files that follow the text.

**What other programs do differently** is not reported: content offsets that are all 0, and annotations in object streams
that are missing from the list of a page.

**What qpdf reports although it is right:** it does not count a bead as an object of its page, and it computes the shared
objects for a document that opens at page 1. Variants that open there pass without a report.
