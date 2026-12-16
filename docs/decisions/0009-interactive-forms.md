# ADR 0009: Interactive forms

Date: 2026-12-15. Status: accepted.

**Fields and widgets are separate.** `DocumentBuilder::add_field` creates the
field with its value, `PageBuilder::add_widget` shows it. Names with periods
create the non-terminal fields. A field with one widget is written as one
merged dictionary, others with `Kids`. Everything is written when the document
is finished, because only then the options of radio buttons are known.

**Every widget has an appearance.** `NeedAppearances` is deprecated and never
written. Marks of check boxes and radio buttons are vector paths, so no
symbol font is needed. Values that cannot be shown, because the font lacks a
character or the field does not scroll, are errors when the widget is added.

**Fonts for typing.** Viewers use the font of `DR` when somebody types. Such a
font therefore contains the whole repertoire of `WinAnsiEncoding` and is
written as a simple font, which all viewers can handle. Fonts with CFF
outlines are complete OpenType programs (`FontFile3` with the subtype
`OpenType`): Acrobat Reader reports files with bare CFF programs as form
fonts as damaged. Further characters need a Type 0 font. The licence of the font has
to permit editing (`fsType`), not only embedding for preview and print.

**States have readable names where possible.** If all options of a button field
are printable ASCII, they name the appearance states. Otherwise the names are
numbers and `Opt` holds the texts (Table 230). Two buttons with the same
option are only accepted with `RadiosInUnison`.

**`V` of choice fields is the text that is shown,** as 12.7.5.4 says, and `I` is
always written. Many programs write the export value instead; reading accepts
both and prefers the option that `I` names.

**Filling in is an incremental update.** It checks `MaxLen`, options, password
fields, the permissions of encrypted files, and signatures with their locks.
Signed files stay valid as far as their signatures permit forms to be filled
in. The flag `ReadOnly` restricts users, not programs, and is not enforced.

**New text replaces the marked content `Tx`** of the existing appearance
(12.7.4.3); background and border are kept. Deviation: the standard appends
the new text if there is no such marked content. If the old appearance shows
text without marking it, both texts would be visible on top of each other, so
Telchar draws the whole appearance anew from `MK` and `BS`.

**`DA` never changes.** If the font of the field lacks a character, the caller can
supply a fallback font. It is only added to the resources of that appearance.

**What is not done is refused or reported.** Forms that are
also defined with XFA raise `Unsupported`; XFA can be removed on request. Rich text: ADR 0019.
Scripts are never run; `FieldInfo::has_scripts` tells that they exist.

**Checked without Telchar.** `tools/verify_forms.py` reads and renders the example
with pypdf and MuPDF, lets both fill in a form of Telchar, and lets Telchar
fill in a form that MuPDF created. veraPDF validates the tagged form against
WTPDF. The Windows PDF engine serves as a second renderer.
