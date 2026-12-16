# ADR 0034: Rendering pages to images

Date: 2026-12-16. Status: proposed, nothing of it is implemented. Replaces the decision in the implementation plan to
leave rendering to viewers. Extends ADR 0001.

## Goal

Data in, image out: Telchar gets a page and returns its picture in any resolution, for thumbnails, previews at 100 % and
proofs. It has to be fast enough for an editor in a browser, which shows the page again after each key. The same page
becomes the PDF file, so that preview and print agree.

## Decisions

**A small interface.** In essence two calls; the names can still change:

```
render(page, options)           -> image
render_changes(old, new, image) -> the changed areas, painted into the image
```

A page is one of a file, or a `PageBuilder` that was never written to a file: writing, compressing and reading a PDF for
every key would be wasted time. Options are the size (dpi, scale, or fit into a frame), the page box and the background.

**Telchar finds what has changed.** A layout engine that had to report changed areas could forget one, and old pixels
would stay.

**The editor is not part of Telchar.** The layout engine places the text, so it knows where each character is. Clicks,
carets, selection, undo, line breaks and the way back to the source belong to it and to the application.

**A list of items inside.** The content is interpreted once into a list of what is painted, with positions and colours.
Painting and comparing use it. It stays private until somebody needs it.

**A new crate,** `telchar-render`, so that programs that only write files do not carry it. No third-party crates, no
`unsafe`, no GPU.

**WebAssembly** is checked all the time, on one thread. Functions that JavaScript can call need `#[unsafe(no_mangle)]` or a
third-party crate such as `wasm-bindgen`. Both are excluded here (AGENTS.md, rules 1 and 2), so this thin layer belongs to
the application.

**The result states what is missing:** a list of warnings for everything that was not painted exactly. Fonts that are not
embedded are supplied by the caller; without them there are boxes of the right width and a warning.

**Limits** for pixels, items, nesting and time, because previews are also made of files that nobody has checked.

## Alternatives

- *PDFium or MuPDF in Telchar:* excluded by rule 1 of AGENTS.md. Applications can use them today for previews.
- *A public scene with the origin of each item, hit testing, carets and commands that edit content streams:* planned
  first, and dropped. It would repeat what the layout engine knows. Only editing PDF files from other programs, which have
  no source, would need it.
