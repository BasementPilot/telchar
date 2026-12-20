# ADR 0047: Converting existing files to PDF/A

Date: 2026-12-19. Status: accepted, to be reviewed with the texts of ISO 19005. Extends ADR 0036.

**No file with a false claim.** `Document::convert_to_pdfa` writes the new file, examines it with `check_pdfa`, and
returns it only if there is no message. Otherwise there is no file, and `problems` says what is in the way. "PDF/A as far
as possible" would be a file that says of itself what is not true.

**Repaired is what has one certain meaning.** The file is written anew, which settles its structure. Further: metadata,
output intents, resources that a page inherits or a form lacks, flags and appearances of annotations, states of
buttons, names and order of layers, descriptions of attached files, optional entries of fonts and images, filters.
Missing appearances are drawn by the code for FDF and for filling in forms.

**Removed is what PDF/A forbids:** scripts and other actions, films and sounds (their picture stays as a stamp), hidden
content of annotations (the text of the annotation stays), XFA if there are ordinary fields, other versions of images, halftones.
Each is listed as a loss, before the repairs. Signatures and encryption are only removed with permission, as in
ADR 0043.

**Reported is what needs a decision or the source of the document:**

- Fonts that are not embedded, unless the caller gives font files for them (ADR 0051). Another font with the same name
  can look different, and Telchar has none.
- Characters without Unicode values (levels 3u and 4). Guessing them would put wrong text into an archive.
- `DeviceCMYK` without a profile. Only the author knows for which printing condition the inks are meant. The
  profile of an output intent for another standard, such as PDF/X, is taken; otherwise the application names one.
- Forms that exist only as XFA, transfer functions, unknown operators, widths that do not fit the font.

**Colours keep their meaning.** Without a given output intent, `DeviceRGB` and `DeviceGray` are sRGB, as most viewers show
them. If the output intent is for CMYK, `DefaultRGB` says sRGB for RGB, and transparent pages without a blending space
of their own get sRGB for it; otherwise they would blend inks and look different.

**Own metadata** that PDF/A-3 does not know without a description are removed, because nobody can describe their meaning
here. A claim to follow PDF/UA stays if the part fits the version and the rules are still followed; a claim to
follow PDF/X does not stay, since the file is not examined for it.

**PDF 2.0 to PDF/A-3** is possible: types of structure that are new get an entry in the role map (ADR 0046). What else is new
in PDF 2.0 stays in the file, and means nothing to programs for PDF 1.7.

**Not done:** looking for fonts in the system, recognizing text in scans, and level 3a.

**How it was tested:** `tests/pdfa_convert.rs` has a small file for each repair and each obstacle, and converts the
results again, which must change nothing. `tools/verify_to_pdfa.py` converts all examples, or given files, to three levels;
veraPDF examines the results, and MuPDF compares text and pixels. With it, two faults were found: transparent
pages that blended in the wrong colours, and JPEG 2000 images in CMYK that the check for PDF/A had overlooked. Of 103 files
of other programs, 92 could be converted; the others use fonts that are not embedded (see ADR 0051 for what became of them).
