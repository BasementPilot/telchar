# ADR 0012: CFF subsets and vertical writing

Date: 2026-12-15. Status: accepted. Replaces what ADR 0004 says about CFF fonts.

**Every CFF font is embedded as a new CID-keyed font** (`CIDFontType0C`), whether its
glyphs had names or CIDs. The charset of that font maps CIDs to glyphs, so Telchar
chooses the CIDs: they are the character codes, with `Identity-H` and the character
collection Adobe-Identity-0. Characters that share a glyph get a copy of the glyph
each. The embedded encoding CMap, which several programs do not understand, is gone.

**Charstrings are copied, subroutines too.** Telchar runs each charstring to find the
subroutines it calls; others become empty, because their numbers have to remain. Hints
are kept. Only an accented character made of two other glyphs (`endchar` with four
operands) is replaced by its outline without hints, because the parts are named
glyphs, which CID-keyed fonts do not have.

**`FontMatrix` is added if the font has none and not 1000 units per em.** Within an
OpenType font, programs take the units from `head`, which the embedded font lacks.

**Fonts that forbid subsetting** are embedded with all glyphs and without a tag.

**Both writing modes share one font.** The CIDFont has the metrics for both; two Type 0
fonts with `Identity-H` and `Identity-V` refer to it. Vertical text gets the glyphs of
the feature `vert`. Turning Latin text and laying out columns is left to the caller
(ADR 0001).

**Fonts without vertical metrics** get an advance of one em, with the middle between
ascender and descender in the middle of the em.

**`W2` also lists glyphs whose width is not `DW`,** although their position vector is
the default (9.7.4.3). The Windows PDF engine otherwise uses half of `DW`.
