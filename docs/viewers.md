# Behaviour of viewers

What Adobe Acrobat Reader 26.3 (64-bit, Windows) does with the example files,
tested by hand for M39. It does not decide what is right, the standard does;
but files should also work there.

## Works as intended

- Layers: the language of the system chooses a layer, `ListMode`, groups of which one is visible.
- Fields: typing, comb fields, lists, check boxes, radio buttons, reset; rollover and down appearances and
  captions of buttons. `telchar check` reports nothing for the saved file.
- Submitting as FDF, HTML with `POST`, XFDF and PDF; importing FDF.
- Blend modes of annotations, `Invert` and `Outline` highlighting of links.
- Presentations forward: transitions and steps (`PresSteps`).
- Collections: columns, values, order, folders, initial document.
- Opening files with AES-256-CBC, also with integrity protection or with only the attached files encrypted.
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
| ignores `CharSet` and `SubmitCoordinates` when submitting | none |
| shows no rollover and down appearances of markup annotations and links, and no rounded borders of links | none |

## Open

- A document with several pages and an embedded font for form fields (`presentation.pdf`) can make a freshly
  started Acrobat report that an embedded font could not be extracted. The pages look right. It also happens
  with Arial as the embedded font, so the cause is not the font data; it has not been reproduced with a file
  that another program made.
- Acrobat stopped responding once in full-screen mode, after the last page was reached and the user went back.
  Going back through the steps is therefore not confirmed.
- Not tested yet: layers below their zoom range, submitting with `GET`, printing (fixed print, alternate
  images), remote and embedded targets, media and 3D, whether Acrobat
  checks the integrity protection of files that it opens, encryption for recipients, signatures, equivalent folder names.
