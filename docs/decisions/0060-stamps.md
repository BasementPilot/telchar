# ADR 0060: Stamps on pages of existing files

Date: 2026-12-20. Status: accepted.

Page numbers, headers, footers, watermarks and Bates numbers are added to files that exist, often to many at once.

**A stamp is a form XObject** that is drawn on a page (`DocumentEditor::stamp_page`), in front of the content or behind
it. New content streams come before and after the old ones in `Contents`; the old ones stay as they are, also when they
are shared with other pages. The stamp begins with the graphics state of a new page: the old content is put between `q`
and `Q`, and what it leaves open (text objects, marked content, saved states) is closed first, so that its state
cannot change the stamp.

**Pages are upright for the stamp.** The form is placed in the visible part of the page (the crop box) and turned with
`Rotate`, so that a stamp at the bottom is at the bottom where the reader sees it, on pages with every rotation.

**Stamps are artifacts** in tagged files (14.8.2.2): page numbers of the pagination kind, and so on. They are not part of
the structure tree, so readers of the screen do not read them.

**The command `telchar stamp`** draws texts and pictures with settings that come before them, so that one call can add
several things. Placeholders give the number of the page, the count of pages, the page label and a number for Bates
numbering. A font file is needed for texts: the standard fonts cannot show all characters, and PDF/A does not allow them
without embedding.

**Checked** with `tools/verify_stamp.py`: MuPDF makes pages turned by 0, 90, 180 and 270 degrees, with crop boxes,
Telchar stamps them at nine places, and MuPDF finds the stamps upright at their places, pypdf finds their texts; also
on several examples.
