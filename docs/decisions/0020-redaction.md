# ADR 0020: Applying redactions

Date: 2026-12-15. Status: accepted.

**A new file, never an update.** An incremental update would keep the marked content in an earlier revision.
`Document::apply_redactions` copies only the objects that are still reachable into a new file. Signatures cannot
survive that, so signed files need `remove_signatures`. Encrypted files need new passwords (`encrypt`) or
`decrypt`.

**Content is removed, not covered.** The content streams are interpreted with exact positions and written anew:

- Text: every glyph whose box (advance width, ascent and descent of the font) touches a mark. The rest stays where it
  was. Neighbouring glyphs whose boxes overlap a mark are removed too.
  A small part of the box (at most 5 % of the font size) may be marked without that, as fonts have room there. The boxes of
  Type 3 glyphs are exact, so that this does not apply to them.
- Images with a mask of another size: the samples of both are divided until neither is coarser than the other. Otherwise, one
  sample of a coarse mask could hide much more than the mark.
- Paths: fills are cut with polygon geometry, lines are cut where their width would reach the mark. Dashes continue
  behind the gap. Clipping paths are only used, not removed.
- Images: the samples under a mark are overwritten, with the soft mask and masks. Whole samples are
  removed. Images that Telchar cannot decode (damaged data, unsupported features; until ADR 0022 all with image filters) are an error, or go as a whole with
  `remove_undecodable_images`.
- Shadings: types 1 to 3 are clipped, meshes are data like images and go as a whole.
- Forms and patterns are copied if one use is marked and another one is not. Type 3 glyphs that were removed and are not
  shown anywhere else go with their resources, as they can be pictures of whole words.

**What else goes.** `ActualText`, `Alt`, `E` and `Phoneme` of marked content and structure elements that
lose content; annotations under the marks, and fields that have no widget left; XFA; thumbnails of changed pages;
PostScript XObjects; resources that nothing uses any more.

**When in doubt, an error.** Fonts whose widths or encodings are not known give `Unsupported`, because positions would be
guessed. The result is either a file in which everything marked is gone, or no file.

**A search instead of a promise.** The removed text can also be elsewhere: in the outline, in metadata, in names. Telchar does not
change these places, because the marks say nothing about them, but `RedactionReport` names them
(`traces`), together with streams that could not be searched (`unsearched`). Embedded files and text in images are not
searched.

**What can still be inferred.** The width of the gap shows how long the text was, and the subset of a font and its
ToUnicode CMap still list the characters of the removed text. The positions of neighbours show their
sizes. Whoever needs more has to make the marks larger.

**Not supported:** the standard fonts Symbol and ZapfDingbats without widths (other CMaps: ADR 0031). What other cells of a pattern show outside of a mark stays; if the painted area is not known exactly (lines, glyphs), only cells that seem to be completely visible there. Miter joins that
reach into a mark from outside are not considered. Paths that are filled and stroked are drawn in two steps after a cut, which is visible
with transparency. Empty `Link` and `Form` elements may remain.

**Checked without Telchar.** `tools/verify_redaction.py` looks for the marked text in all streams of the example and with MuPDF,
PDFium, pypdf and pdfminer. Then it lets MuPDF put random marks on all other examples (and on
any given files), applies them, and compares characters, their positions and the pixels of both engines with the
unmarked page.
