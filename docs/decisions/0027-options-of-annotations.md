# ADR 0027: Options of annotations

Date: 2026-12-16. Status: accepted.

**One type for borders.** `BorderStyle` serves widgets, annotations and links, and its dashes are an array of any length
(Table 168). `BS` is written, except for round corners, which only `Border` can express; `BS` would take precedence, so the
two are never written together. Beveled, inset and underlined borders are made of sides, so only rectangles, text boxes and
links have them; the tables of the other types mention only the width and the dashes. Annotations that show no border say
so with `Border [0 0 0]`, because the default without an entry is a line of width 1.

**Curves are written twice.** `Path` (PDF 2.0) has the exact path. `Vertices` and `InkList` have the same path as short
straight lines, for programs that do not know `Path`. The errata allow both: readers ignore them if there is a path. The
published text said that `Vertices` shall not be present; the check for that is gone. A `Path` is one connected line, so a
drawing of several lines needs `InkList` alone or several annotations.

**Blend modes: the appearance by default, `BM` on request.** The errata to 12.5.2 remove `BM` from the entries that readers
ignore if there is an appearance, so a conforming reader applies both the entry and a blend mode in the appearance. Writing
both would blend twice. PDFium, MuPDF and the Windows PDF engine ignore `BM` (tested 2026-12-16). `with_blend_mode` therefore
puts the mode into the appearance, where everybody sees it, and `AnnotationBlend::Entry` writes `BM` instead.

**Links can be visible.** 12.5.2 exempts links from having an appearance, but then their border depends on the viewer. A link
with a border gets an appearance as well, drawn around each of its areas. MuPDF does not draw links at all.

**Own appearances replace the drawing, not the entries.** Rectangles, points and colours are still written, so that programs
can list and edit the annotation. An own icon is a name together with a form XObject. The Windows PDF engine draws an icon of
its own for all notes.

**No additional actions for other annotations.** 12.6.3 speaks of "selected types of annotations", and the only tables with the
entry `AA` are those of widgets (Table 191) and screen annotations (Table 190). Widgets have them, screen annotations have
them since ADR 0032. Telchar does not write `AA` elsewhere. It reads them everywhere, and reports the events `Fo`
and `Bl` outside of widgets (Table 197).

**Projection annotations** are written with their common entries and an optional appearance. Their external data
(`ExData` with `3DM`) belongs to 3D measurements (ADR 0032).

**Tests.** pypdf and PDFium read the entries, borders, points and all three appearances; PDFium, MuPDF and the Windows engine
draw the page, and the curves are compared with `Path`. veraPDF accepts the declared variant for both conformance levels.
22,000 damaged files were read and edited without a panic. Not tested: how a viewer switches between the normal, rollover and
down appearance, and `ListMode`, for which no viewer is available here. Layers that depend on zoom and language were tried with
the three engines; all of them ignore those categories.
