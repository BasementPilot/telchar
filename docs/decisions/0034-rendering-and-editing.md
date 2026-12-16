# ADR 0034: Rendering pages, as the basis for editing them in place

Date: 2026-12-16. Status: proposed, nothing of it is implemented. Replaces the decision in the implementation plan to
leave rendering to viewers. Extends ADR 0001 and 0020.

## Goal

1. Images of pages in any resolution: thumbnails, previews at 100 %, proofs.
2. Editing in place: a person selects text, an image or a drawing in the preview, changes it there, and sees the result
   at once.

The second goal decides the architecture. A renderer that only returns pixels would have to be written again for it.

## Decisions

**A scene between the file and the pixels.** The content of a page is interpreted once into a `Scene`: a list of items
(text, path, image, shading, group) in painting order, with their geometry on the page and their complete graphics
state. Everything else uses it: the rasterizer, hit testing, selection, search and editing. What is seen and what is
selected can therefore never disagree.

**Every item knows where it comes from:** the content stream, the path of forms through which it was painted, the
operation, and for a glyph the bytes of its string. Without that, a click could not lead to a change of the file. It is
part of the first milestone because it cannot be added later at a reasonable cost.

**The scene owns its data** and is `Send` and `Sync`, unlike `Document`. An application can render tiles in several
threads and keep the scene while the file changes.

**Two places.** The scene is the module `scene` of `telchar-document`, because it needs fonts, layers, colour spaces and
the code that finds glyphs for redactions. Pixels are a new crate, `telchar-render`, so that programs that only write
files do not carry it. No third-party crates, no `unsafe`, no GPU; the scene is public, so that an application can write
its own painter for a GPU.

**Coordinates have one type for each system** (page and device), with the conversion of a `Viewport`, because confusing
them is the typical error of editors.

**Telchar has no user interface.** It takes points, ranges and commands and returns pixels, carets, selection rectangles
and damaged areas. Windows, keyboard, input methods, clipboard and cursors belong to the application.

**Edits are commands on operations, not on pixels.** An `EditSession` holds the parsed operations of a page. A command
replaces some of them and returns the inverse command, which gives undo and redo, and the area of the page that has to be
painted again. Operations that are not concerned stay as they are, byte for byte as far as the serializer allows. The
code that cuts content for redactions (`redact_content`) shows that this works, and will use the scene later if that
makes it simpler.

**What an edit must not break silently.** These cases are an error or need an explicit choice of the caller:

| Case | Behaviour |
|---|---|
| The file is signed or certified | refused, unless the caller accepts that signatures become invalid; a copy without signatures is offered |
| The permissions forbid changes (7.6.4.2) | refused, as `Document::edit` does |
| A form XObject is used in several places | the caller chooses: change all of them, or copy it for this one |
| The character is not in the embedded subset | a font of the caller, or an error; never another font without saying so |
| The licence bits of the font forbid editing (`fsType`) | error |
| Text without known characters (no ToUnicode) | can be moved and deleted, not retyped |
| Tagged content | marks stay around the changed operations; `ActualText` of changed text has to be replaced or is removed |
| PDF/X-4 and WTPDF | not guaranteed after an edit; the checks can be run again |

**Deleted is not redacted.** An incremental update keeps the old content in the file. The session says so in its
documentation and can also write a new file without earlier revisions. Confidential text needs `apply_redactions`.

**Telchar edits lines, not paragraphs.** A PDF contains positioned glyphs, no paragraphs. In a line, Telchar can insert,
delete and replace text and move what follows it. Where lines break is the work of a layout engine (ADR 0001). For this,
the session accepts finished lines for an area: the application, or a layout library, computes them, Telchar replaces the old
ones.

**The main use is an editor in a browser, with a layout engine.** The document has a source. For each change, the
application changes the source and the layout engine builds the concerned pages again. Telchar does not decide how text
flows. It has three tasks: say which place in the source a click means, find out what differs between the old and the new
page, and paint that fast enough for typing.

- *Source identifiers:* whoever builds a page can name its content. The scene returns the name, and the position within
  the text, for a hit, and the caret for a position. Telchar does not interpret the names and knows nothing of other
  projects (ADR 0001). They exist only in the scene and are not written to the file.
- *Scenes without a file:* a scene can be made from a `PageBuilder`. Writing, compressing and reading a PDF for every key
  would be wasted time.
- *Comparing scenes:* Telchar finds the changed areas itself. A layout engine that had to report them could forget one,
  and old pixels would stay. It only says which pages it built again.
- *WebAssembly* is a target that is checked all the time, on one thread. The functions for JavaScript belong to the
  application, because they need `unsafe` attributes or a third-party crate.

**PDF files without a source** are the second use and come later: there, the content stream itself is changed, with the
limits above.

**Fonts that are not embedded** are supplied by the caller. Without them, text is painted with boxes of the right width
and the result contains a warning. Telchar does not look for system fonts by itself.

**The result states what is missing.** `Rendering` contains warnings for everything that was not painted exactly. A
picture that looks right but is not would be worse than none.

**Limits** for pixels, items, nesting and time, and a way to cancel: previews are made of files that nobody has checked.

## Alternatives

- *PDFium or MuPDF in Telchar:* excluded by rule 1 of AGENTS.md. Applications can use them today for previews.
- *A renderer without a scene:* faster to write, but useless for the second goal.
- *Editing only in the source:* leaves out every PDF that comes from elsewhere.
