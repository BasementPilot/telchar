# ADR 0018: Forms data format

Date: 2026-12-15. Status: accepted.

**FDF files have a reader of their own.** They look like PDF files, but the cross-reference table
is optional and often missing or wrong. `FdfFile` therefore reads the objects one after another,
and ignores a table. What the standard forbids is an error: objects with the same number, other
generations than 0, and indirect stream lengths. Encrypted files are refused.

**An import changes everything or nothing.** Form data come from outside. All fields are checked
before the first one changes. Fields that the form does not have are reported and do not fail,
since forms differ between versions. Fields whose value stays the same may be locked by a
signature.

**Actions never come from form data.** Scripts, actions, icons, options, rich text and pages from
templates are not applied, but named in the result (`ignored`). Actions and layers of annotations are dropped.
Otherwise a file with a few values could change what a trusted document does.

**Flags are more than filling in.** An import changes them only if the document is not signed and
modifying it is permitted. Flags cannot change the type of a field.

**Telchar does not decide whether data belong to a document.** `Fdf::is_from` compares the file
identifiers. A mismatch is normal if the form was saved by a program that creates new identifiers,
thus it is no error. The command line program mentions it.

**Choice fields export their export values** (12.7.5.4), while `V` in the document has the text of the option.
The import looks for export values first, then for texts. If two options have the same export value, the first
one is selected.

**Passwords are not exported**, and neither are the contents of files that a field names, because
the library never reads files by itself.

**Replies need names.** `IRT` is the name of the other annotation in FDF files (Table 172).
Annotations that are answered and have none get one on export. On import, annotations whose name is on the page
already are skipped, so importing twice does not duplicate those.
