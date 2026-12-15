# ADR 0010: Annotations

Date: 2026-12-15. Status: accepted.

**One type for all markup.** `Annotation` has the entries that all annotations
share and an `AnnotationKind` for the rest. `PageBuilder::add_annotation` writes
it into new pages, `Document::annotate` adds it to existing files. Links, file
attachments without markup and widgets keep their own functions.

**Every visible annotation has an appearance** (12.5.5). Nothing depends on how
a viewer would draw it. `Rect` is computed from the drawing, so that nothing
is clipped. Popup windows and state replies are not drawn on the page: states
have an empty rectangle and the flag `Hidden`.

**Opacity and blend mode are part of the appearance.** Highlights are multiplied
with the page; a transparent annotation is composited as one transparency
group, so that its parts do not show through each other. `CA` is written as
well, for programs that draw the appearance anew. `BM` is not written, because
12.5.2 and 12.5.5 disagree about whether it applies to existing appearances.

**`QuadPoints` are written counterclockwise,** as Table 182 says. Many programs use
another order, line by line. Reading recognizes it and returns the corners in
the order of the standard.

**Colours of text boxes.** `C` is the background of a text box. The border, the
callout line and the text have the colour of the text.

**Fonts.** `DA` of text boxes and redactions refers to fonts of `DR` in the
interactive form dictionary, as for form fields (ADR 0009). A document
without fields then has a form dictionary with empty `Fields`.

**Text that does not fit is an error,** not clipped text.

**Redaction annotations only mark.** Nothing is removed from the content, and the
text below stays in the file and readable. The documentation says so at the
type. Applying redactions: ADR 0020.

**Adding is an incremental update.** It respects the permissions of encrypted
files and the certification level of signed ones. In tagged documents the new
annotations are artifacts, unless `Annotator::add_tagged` adds them to the
structure (ADR 0026).

**Removing takes along what depends on the annotation:** its window, replies and
the members of its group. Widgets are refused. Annotations that belong to the
structure tree are removed from it as well (ADR 0026).

Rich text came later (ADR 0019).

**Not created:** measurements (`Measure`), curved paths
(`Path`), screen, projection, 3D and rich media annotations, and the deprecated
types (sound, movie, trap network).

**Checked without Telchar.** `tools/verify_annotations.py` reads the examples with
pypdf and MuPDF, checks colours, checks that every annotation changes the page
only inside of its rectangle, and lets Telchar read annotations that MuPDF
added. veraPDF validates the tagged example against WTPDF. The Windows PDF
engine serves as a second renderer.
