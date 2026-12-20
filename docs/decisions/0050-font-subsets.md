# ADR 0050: Smaller embedded fonts

Date: 2026-12-20. Status: accepted. Extends ADR 0043.

**`Document::optimize` keeps only the glyphs in use.** Many programs embed whole fonts, which are often most of a file. All
pages and appearances are followed, and the codes that they show with a font say which glyphs it needs. Equal programs in
different streams are one.

**Subsets of the same font become one program,** if they have the same name without the tag, belong to Type 0 fonts with
TrueType outlines, and every glyph that both have is the same. This happens when files of one program are merged.
Subsets whose glyphs were numbered anew do not fit together and stay apart.

**A font stays whole if it is not certain what it shows,** or if somebody will type with it:

- fonts in the resources of a form (`DR`),
- fonts in resources of content that no page shows, such as templates and private data,
- all fonts if content cannot be read, or if it names a font that its own resources lack,
- fonts with codes whose glyph is unclear, damaged programs, and licences that forbid subsets (`fsType`),
- OpenType programs (Table 124), which are for typing, and Type 1 programs (`FontFile`).

**The result is compared before it is used.** For every code that is shown, the old and the new program have to give the same
outline and the same width; otherwise the old one stays, as it does if the new one is not smaller. Glyphs of TrueType programs keep their numbers.
Viewers find the glyphs of simple TrueType fonts in different ways, so every glyph that one of them could choose stays,
with its codes, and with its name if the codes are not enough.

**Names and lists.** Each new program has a new tag, in the descriptor and in all fonts (9.9.2). `CharSet` and `CIDSet`
are optional and have to be complete, so they go; only files that claim PDF/A-1, which requires them, get new ones.

**It is the default,** because nothing looks different. Other programs may not be able to change the text any more;
`OptimizeOptions::keep_fonts` and `--keep-fonts` are for files whose text is still to be edited.

**Checked** with `tools/verify_optimize.py`: the examples and 243 files of other programs have the same pixels and the same text
in MuPDF. For 42 of them, veraPDF finds no new faults; a missing `CIDSet` in PDF/A-1 was found this way.

**Not done:** Type 1 programs, joining subsets with CFF outlines or of simple fonts, and deciding whether a font with other
glyph numbers is the same.
