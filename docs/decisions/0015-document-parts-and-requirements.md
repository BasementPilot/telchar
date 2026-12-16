# ADR 0015: Document parts and requirements

Date: 2026-12-15. Status: accepted.

**Parts are added top-down and refer to pages by index.** `add_part` takes the parent, so the
result is always a tree with one root. Pages may be added before or after the parts. Whether
every page belongs to exactly one part, in page order, is only known at the end and
checked by `finish`.

**`DParts` is written with one inner array.** The standard gives the inner arrays no meaning;
the reader accepts any number of them.

**Keys of the metadata are XML names, not just name tokens, when writing.** 14.12.4.2 asks for
name tokens (Nmtoken), which may begin with a digit. Names that are valid element names are the
safe subset for the production systems that turn them into XML. The reader
accepts all name tokens.

**Reading fails if the hierarchy is ambiguous** (a part with two parents, with pages and parts,
pages in reverse), and reports everything else through `check`. The `Parent` entries are checked but not used.

**An action cannot go to a group.** 12.6.4.5 goes to the `Start` page, which groups do not have.

**The requirement `Encryption` is read, not written** (until ADR 0030)**.** It needs a complete encryption
dictionary with all its parameters. For the same reason there is no `DigSig` dictionary for the
requirements about signatures, which is optional. Vendors' requirements and extensions as
versions are read only, too.

**Requirements are not evaluated.** `requirements` lists them with their penalties. What is
supported depends on the program that uses Telchar, which adds up the penalties (12.11.3).
