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
- Importing XFDF: the fields and comments of `xfdf-data.xfdf` in `xfdf.pdf` (2026-12-19).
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
- 3D, once the user trusts the document, with models from other programs: U3D and PRC; cameras in perspective and
  orthographic projection, exactly where `Projection3D::project` calculates the points; backgrounds, cross sections,
  hidden nodes, comments that belong to a view; actions that choose views by name, number and order. A view keeps what
  the one before it changed, unless it says otherwise (see `View3D`).
- Linear measurements on 3D artwork: lines, arrows, text with its size and number of decimals.
- Hybrid-reference files: pages and layers (`hybrid.pdf`).
- Rich media with a 3D model: first view, background and toolbar.
- Folders whose names differ only in composed and decomposed characters (`é`): shown as two folders, as here.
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
| starts 3D artwork with a camera of its own if neither `DV` nor `3DV` is there, although Table 311 has a default | `DV` is always written if there are views |
| crashes when it opens a page on which another markup annotation follows a comment on a 3D view in `Annots` | these comments are written last, also in existing files |
| stops responding when artwork is activated whose area is covered by the rectangle of a measurement | note at `with_measurement`: the rectangle should be empty; the example does so |
| shows all 3D measurements in white | note at `Measurement3D::color` |
| shows signatures as invalid after a page was made from a template, also certifications with `P` 2 and 3, which 12.8.2.2 permits, and lists the page as "created from templates"; the position and the entries of the page make no difference | note at `Document::instantiate_template`; make such pages before signing |
| opens files that were changed after the MAC was made (ISO/TS 32004) without a warning | none; `telchar check` reports the change |
| does not know `GoToDp` | note at `Action::GoPart` |
| warns about every entry of `Requirements` that it does not know, also with `Penalty` 0 | none |
| stops responding in full-screen mode when pages have transitions (`Trans`), in both directions and at different pages; a file that MuPDF made does the same, and without transitions all steps work | none; a presentation for Acrobat should do without page transitions |
| ignores `CharSet` and `SubmitCoordinates` when submitting | none |
| shows no rollover and down appearances of markup annotations and links, and no rounded borders of links | none |

## Other programs

- Emoji (ADR 0053): `Windows.Data.Pdf`, the PDF engine of Windows, shows soft transitions within them in wrong colours,
  because it does not scale soft masks in glyphs of Type 3 fonts. MuPDF shows the parts that have the colour of the text black.
  Browsers (PDFium) show both correctly. Acrobat was not tried with them.

## Not testable here

- Pictures of videos: Acrobat starts the player for renditions and rich media, then crashes in the Windows library
  `D3D9.DLL`, always at the same address. A file that pypdf made, with another video format, does the same on the
  computer used for the tests, so this says nothing about the files of Telchar.
- Decrypting files for recipients: Acrobat recognizes the encryption and asks for the digital ID. The test keys were
  not installed, because that would change its security settings. pyHanko and OpenSSL decrypt the file.
