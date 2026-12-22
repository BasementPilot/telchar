# From glyphs to the text and back

For editors and forms: which part of a text a glyph belongs to, and what is
copied from the PDF file. `ShapedRun::left_to_right` gives the glyphs of a run
in the order in which they are shown, with

- `x` and `y`, the place from the start of the run, in font units,
- `text`, the bytes of the source text that the cluster of the glyph stands for,
- `characters`, what the glyph itself stands for.

The tables below come from the example:

```sh
cargo run -p telchar --example glyph_map -- <font.ttf> <text>...
```

The numbers of glyphs and the places depend on the version of the font.

## Order

`ShapedRun::clusters` and the glyphs in each cluster are in the order of the
text. In a run from right to left, **both** have to be turned around to get the
order from left to right. `left_to_right` does that. The result has the order and the
places of HarfBuzz. Only the clusters turned around would put a letter before
its marks. Marks have places relative to the pen, which the letter moves, so they
would be in the wrong place.

Several glyphs are in one cluster if they cannot be told apart in the text: a
ligature with marks, or marks that the font wants in another order than the text
has them. Marks in the same order as in the text have clusters of their own.

### U+05E9 U+05B8 U+05C1 U+05DC U+05D5 U+05B9 U+05DD (Noto Sans Hebrew)

| Glyph | x | y | Bytes | Characters |
|---:|---:|---:|---|---|
| 23 | 0 | 0 | 12..14 | U+05DD |
| 46 | 766 | 0 | 10..12 | U+05B9 |
| 124 | 674 | 0 | 8..10 | U+05D5 |
| 55 | 975 | 0 | 6..8 | U+05DC |
| 79 | 1724 | 0 | 2..6 | U+05B8 |
| 100 | 2036 | 0 | 2..6 | U+05C1 |
| 96 | 1497 | 0 | 0..2 | U+05E9 |

The vowel sign and the dot of the first letter are one cluster (2..6).

### U+0645 U+064F U+062D U+064E U+0645 U+064E U+0651 U+062F (Noto Sans Arabic)

| Glyph | x | y | Bytes | Characters |
|---:|---:|---:|---|---|
| 215 | 0 | 0 | 14..16 | U+062F |
| 292 | 652 | 104 | 10..14 | U+064E |
| 1163 | 660 | -96 | 10..14 | U+0651 |
| 774 | 532 | 0 | 8..10 | U+0645 |
| 292 | 1104 | -106 | 6..8 | U+064E |
| 420 | 1110 | 0 | 4..6 | U+062D |
| 236 | 1877 | -100 | 2..4 | U+064F |
| 772 | 1747 | 0 | 0..2 | U+0645 |

### U+0627 U+0644 U+0633 U+064E U+0651 U+0644 U+064E U+0627 U+0645 U+064F (Noto Sans Arabic)

| Glyph | x | y | Bytes | Characters |
|---:|---:|---:|---|---|
| 236 | 89 | -76 | 18..20 | U+064F |
| 770 | 0 | 0 | 16..18 | U+0645 |
| 292 | 744 | 256 | 10..16 | |
| 705 | 484 | 0 | 10..16 | U+0644 U+064E U+0627 |
| 292 | 1332 | 74 | 6..10 | U+064E |
| 1163 | 1340 | -126 | 6..10 | U+0651 |
| 1085 | 1083 | 0 | 4..6 | U+0633 |
| 668 | 1933 | 0 | 2..4 | U+0644 |
| 46 | 2193 | 0 | 0..2 | U+0627 |

Glyph 705 is a ligature of two letters with a mark between them in the text. It
stands for all three characters, and the glyph of the mark for none.

## Selecting

A cluster is selected as a whole: all glyphs whose `text` overlaps the selection
belong to it. If the run is a part of a longer text or of a field, add
the byte at which it begins. Text with both directions is divided into runs first
(`telchar_fonts::bidi`).

## Copying from the PDF file

`draw_text` and `draw_shaped_text` write `characters` for each glyph into the
`ToUnicode` CMap of the font, and `ActualText` where that is not enough.
`Document::page_text` reads all characters of the three words again. Marks on
the same letter can come back in the order of the font:

| Text | Read again |
|---|---|
| U+05E9 **U+05B8 U+05C1** U+05DC … | U+05E9 **U+05C1 U+05B8** U+05DC … |
| … U+0645 **U+064E U+0651** U+062F | … U+0645 **U+0651 U+064E** U+062F |
| … U+0633 **U+064E U+0651** U+0644 … | … U+0633 **U+0651 U+064E** U+0644 … |

Both are the same text for Unicode (canonically equivalent), but their bytes
differ. Compare such text after normalization (NFC or NFD), and keep the source
text of a field instead of reading it from the page.

Other programs decide themselves in which order they return marks, and some put
spaces or new lines at them (ADR 0040). So test copying in the viewers that
matter.
