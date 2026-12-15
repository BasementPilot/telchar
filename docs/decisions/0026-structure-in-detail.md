# ADR 0026: Structure in detail

Date: 2026-12-15. Status: accepted.

**One table for attributes.** `attribute_rules` lists every standard attribute with its owner, the values it can have,
whether it is inherited and its default. The writer uses it to refuse wrong values, the reader to report them, and
`StructureTree::attribute_value` to find the value that applies: the element's own, then its classes, then that of the
nearest ancestor if the attribute is inherited, then the default. Attributes of owners that PDF does not define are not
examined. `TPadding` is an integer or an array of integers in Table 379, unlike `Padding`, and Telchar follows that.

**A class that does not exist counts as an empty one** when reading, as the errata say. When writing it is an error,
because it can only be a mistake.

**Revision numbers are read, not written.** `R` and 14.7.6.3 are deprecated in PDF 2.0. New files do not need them.

**A form XObject with content items is painted once.** 14.7.5.2 does not allow a content item to occur several times, so
`DocumentBuilder` counts where such a form is painted. It also refuses to paint it within a content item or an artifact,
where its items would belong to two elements. A form that is painted several times can be tagged as a whole, as before.
Appearances of annotations cannot have content items; WTPDF 8.9.2.1 forbids them as well.

**`PronunciationLexicon`, not `PronunciationLexicons`.** Table 354 and the text of 14.9.6 name the key differently. The
table is the definition.

**Property lists with references are resources** (14.6.2). `begin_marked_content` refuses them, `begin_properties` writes
them. The tag `AF` is only written with files, so that a program cannot associate something else by accident.

**Marked content, `q` and `Q`.** Errata to 14.6.1 add `q`/`Q` and `BX`/`EX` to the operators with which marked content is
properly nested. `ContentBuilder` enforces this. Files of other programs often break the rule, even the published
standard itself, which is a PDF 1.7 file. So `check_mark_nesting` is a check of its own, `Document::check` applies it to
files of PDF 2.0 only, and nothing that edits files depends on it.

**Annotations in existing structures.** `Annotator::add_tagged` takes the element that the annotation belongs to. If that
is an `Annot` element, the annotation becomes a part of it; otherwise it gets an `Annot` element as the last child. The
nesting rules of Annex L are applied to the new element, but older faults of the file do not prevent the change. The parent
tree gets another leaf and is not written anew. Removing an annotation rebuilds the parent tree, and removes its `Annot`
element if nothing is left in it and nothing refers to it. Signed documents are refused: what a verifier accepts as an
added annotation does not include changes of the structure (ADR 0007).

**WTPDF: only what is certain.** A data cell without header cells is allowed, so a table is only reported if its header
cells apply to no data cell at all, or if `Headers` is used in some of the cells that need it. Fonts are examined with the
codes that the content really shows, including forms and appearances, and text that is invisible does not need an embedded
font. Glyph names that are not in Telchar's short list are not reported. veraPDF 1.30 was run on about 40 valid and faulty
files: it reported nothing that Telchar missed, except faults that follow from another one that was reported. In two cases
Telchar applies a rule that veraPDF does not check (`Formula` without description, `Ref` of continued lists).

**Tests.** pypdf and pdfminer read the example and follow the parent tree into the form XObject; MuPDF shows the chart;
veraPDF accepts the declared variant for both conformance levels. 45,000 damaged files were checked, and 30,000 of them
edited, without a panic and without an edit that made a correct file wrong.
