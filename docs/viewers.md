# Behaviour of viewers

What Adobe Acrobat Reader 26.3 (64-bit, Windows) does with the example files,
tested by hand for M39. It does not decide what is right, the standard does;
but files should also work there.

## Works as intended

- Layers: the language of the system chooses a layer, `ListMode`, groups of which one is visible.
- Fields: typing, comb fields, lists, check boxes, radio buttons, reset; rollover and down appearances and
  captions of buttons. `telchar check` reports nothing for the saved file.
- Layers that depend on the zoom, and layers that are only printed.
- Submitting as FDF, HTML with `POST`, XFDF and PDF; importing FDF.
- Blend modes of annotations, `Invert` and `Outline` highlighting of links.
- Presentations: steps (`PresSteps`) with their transitions, forward and back, if the pages have no transitions.
- Collections: columns, values, order, folders, initial document.
- Opening files with AES-256-CBC, also with integrity protection or with only the attached files encrypted.
- Signatures: certification, a second signature, time-stamps and validation data. The signatures are intact and
  the document unchanged; the signers are "unknown" because the certificates are test certificates.
- Printing: watermarks with `FixedPrint` and printer's marks; alternate images for printing are in the output
  (tested with "Microsoft Print to PDF"), although the preview shows the other version.
- Links to pages and named destinations of other files, to embedded files and back to the file around them.
- Sound in renditions, once the user trusts the document: playing, pause, continue, stop, a section of a clip and a
  selector that chooses it. Checked with the volume level of Acrobat, which follows the tones of the example.
- Measuring with the scale in the file, also free distances; positions on maps that are described with `WKT`.

## Differences, and what Telchar does

| Acrobat | Consequence |
|---|---|
| reports an error on pages with inline images of 16 bits per component | note at `InlineImage`; XObjects work |
| paints inline images black in coloured Type 3 glyphs without a colour operator | `add_type3_font` writes `q 0 g Q` first |
| may blend pages with transparency but without a page group in CMYK | note at `PageBuilder::set_group` |
| shows the position 0, 0 and wrong distances on maps with an `EPSG` code only | `CoordinateSystem::wgs84` writes `WKT` |
| drops bold and italic when rich text is edited, if it does not know the font family | note at `TextField::rich` |
| matches "de" with the system language "de-DE" only if `Preferred` is set | note at `LayerUsage::language` |
| writes the free entry of object 0 in cross-reference streams without its generation | allowed (Table 18); the check accepts it |
| cannot decrypt files with AES-256-CBC without `Length` in the encryption dictionary | it is written, although Table 20 has it only for older methods |
| does not know AES-GCM (ISO/TS 32003) and asks for a newer version | files for Acrobat need `Aes256Cbc`, the default |
| ignores a signature if the seed values of its field have `V` as an integer, which Table 237 demands | note at `SeedValues::version`; the example leaves the entry out |
| reports that a font could not be extracted if a simple TrueType font of form fields has no `OS/2` table | programs for simple fonts contain it |
| reports the same, for another font of the file, if a form font is a bare CFF program | form fonts with CFF outlines are OpenType programs; two files that showed the message were tested alternately: it came in all 8 runs with the bare program, in none with the other |
| does not play media without permission for temporary files (`TF`) | note at `MediaClip::with_temporary_files`; the example permits them |
| sends no values when submitting with `GET` | note at `SubmitFormat::HtmlGet` |
| does not know `GoToDp` | note at `Action::GoPart` |
| warns about every entry of `Requirements` that it does not know, also with `Penalty` 0 | none |
| stops responding in full-screen mode when pages have transitions (`Trans`), in both directions and at different pages; a file that MuPDF made does the same, and without transitions all steps work | none; a presentation for Acrobat should do without page transitions |
| ignores `CharSet` and `SubmitCoordinates` when submitting | none |
| shows no rollover and down appearances of markup annotations and links, and no rounded borders of links | none |

## Open

- A page from a template makes a certification with `P` 2 invalid in Acrobat (`signed-rules.pdf`), although
  12.8.2.2 permits it and Acrobat itself lists "1 page created from templates". Copying the content stream or
  other entries of the page made no difference.
- Not tested yet: video; rich media and 3D, which the user has to switch on, with a real U3D or PRC model; whether
  Acrobat checks the integrity protection of files that it opens; encryption for recipients; equivalent folder names.
