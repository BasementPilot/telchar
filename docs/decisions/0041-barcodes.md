# ADR 0041: Barcodes

Date: 2026-12-19. Status: accepted.

**Telchar makes the codes itself,** in a crate of its own, `telchar-barcodes`. Invoices, letters, tickets and labels need
them, and without a third-party crate an application would have to bring pictures. PDF has no operators for barcodes:
they are graphics (8.5).

**The crate knows modules, not pages.** A `Barcode` says which modules are dark, how wide the quiet zone is, and which
text belongs below. `ContentBuilder::draw_barcode` draws it. Other programs can use the crate for pictures.

**Areas, not rectangles side by side.** Neighbouring dark modules are one path with its outline. With one rectangle for
each module, many programs show thin light lines between them, which disturb readers. Coordinates are whole modules;
one `cm` scales them.

**Modules of matrix codes stay squares.** The code is fitted into the rectangle and centred. Bars fill theirs.

**Wrong contents are errors:** characters that a code does not have, wrong check digits, wrong lengths of values with
the GS1 application identifiers that have a fixed length. Formats of other values, and the content of QR codes such as
transfers, are not checked.

**A logo is a matter of error correction.** Programs often cover the middle of a QR code and hope. `logo_percent` leaves a
light square there, and takes the first version in which that covers only data, and in every block at most half of the
codewords that can be corrected. The other half is for dirt and bad light. If no version permits it, that is an error. The
logo and the colours are the caller's: whether a colour is dark enough depends on the background, so the guide says
what to look for, and nothing is checked. Modules stay squares; dots and round corners are not offered.

**Text beyond ASCII is marked as UTF-8** (ECI 26) in QR and Data Matrix codes. Without a mark it is ISO 8859-1 by the
standards, but programs guess: ZXing read German umlauts in a Data Matrix as Japanese. The mark can be left out for QR codes,
because the rules for some contents define the encoding themselves.

**Codes are small, not always the smallest.** QR codes and Code 128 are divided into parts with the fewest bits or
symbols. Data Matrix uses ASCII, C40, Text and, for the whole content, Base 256; not X12 and EDIFACT, which rarely
save a size.

**The standards were not at hand.** The codes are defined by ISO/IEC 18004, 16022, 15417, 15420, 16388 and 16390, which
are not in `spec/`. The tables were written from knowledge of the codes and tested with other programs; nothing was
compared with the text of the standards.

**Checked** with `tools/verify_barcodes.py`: about 4500 codes, among them every version of QR Code with every level, are
read by ZXing (in MuPDF), matrix codes also with a damaged spot, and QR codes with a logo that covers the middle; QR codes also by OpenCV where it finds them.
The choice of the mask is calculated again. During development, the modules were compared with codes that MuPDF makes.
A phone reads the codes on page 2 of `barcodes.pdf`, also those with a logo.

**Not done:** dividing a content among several QR codes, add-ons for EAN, the frame around ITF-14 and longer guard bars
of EAN, GS1 DataBar Limited and the stacked kinds of DataBar.

**PDF417 and Aztec** came later, for tickets, boarding passes and cards. Rows of PDF417 are repeated in `Barcode::modules`, so that its modules
are squares like those of other codes. The patterns of its 2787 codewords are a table that the standard defines; it was made by
`tools/make_pdf417_table.py` from codes that another program drew, whose codewords were calculated here, and each pattern was
checked against the rule of its cluster. Aztec codes have all sizes, but no runes and no GS1 marks. The capacities in the tests are those that are published for both
codes. Macro PDF417, truncated PDF417 and MicroPDF417 are not done.

**Micro QR codes, GS1 in QR codes, GS1 Digital Link and GS1 DataBar** came in 0.5. Micro QR has all eight symbols; the
smallest one whose level is at least the one asked for is taken. GS1 QR codes begin with FNC1 in the first position, and
the separator of fields of variable length is `%` in parts of capital letters, as in GS1 Data Matrix. `gs1_digital_link`
makes the address of GS1 Digital Link (a web address with the key and its qualifiers in the path) for an ordinary QR code.
DataBar Omnidirectional and DataBar Expanded (in one row) are made with the rules of their standard: the widths of the
characters come from the formula of the standard, which the tests compare with a search through all patterns. Their
standard (ISO/IEC 24724) was not at hand either. `tools/verify_barcodes.py` has ZXing read all of them, and where MuPDF
makes the same code, its modules are compared: they are the same.

**A Data Matrix code with Base 256 was not always readable**: a scrambled byte at the second last place that happened to
have the value of the code that ends ASCII was taken for that code, and a byte of data was dropped. Now only codes that end
in ASCII may lose that code.

