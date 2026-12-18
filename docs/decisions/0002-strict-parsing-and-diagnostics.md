# ADR 0002: Strict parsing with separate conformance diagnostics

Date: 2026-12-15. Status: accepted.

Parsers fail on syntax that the standard forbids and that makes a file
ambiguous (for example a stream keyword followed by CR alone, 7.3.8.1, or
malformed 20-byte xref entries, 7.5.4). Requirements that do not affect
readability (missing `ID` in PDF 2.0, wrong `Size`, free-list shape, missing
binary comment, wrong `Count`) are reported by `check_file` and
`Document::check` with their clause, so tools can both read and audit files.
A lenient recovery mode for damaged real-world files may be added later as an
explicit opt-in; it must never be the default.

## Addendum (December 2026): what is tolerated, and `repair`

An audit with 307 files of other programs and with millions of damaged ones
showed where strictness lost whole documents for one bad byte. Since then:

- `repair` (crate `telchar-file`, command `telchar repair`) is the explicit
  recovery mode. It finds the objects by reading all bytes and appends new
  cross-reference information. Opening a file never does this by itself.
- Blanks around the numbers of a subsection header of a cross-reference table
  are read, and reported by `check_file` (7.5.4). Acrobat stamps and ITU
  documents have them; nothing becomes ambiguous.
- Values that are only shown to a person are read even if they are damaged:
  text strings with bytes that PDFDocEncoding does not define or with broken
  UTF-16 get U+FFFD (`read_text_string`); names of a name tree in a wrong order
  or repeated are kept in the order of the file; a structure element with two
  parents belongs to the first; a page without `Resources` has empty ones.
  `Document::check` reports each of them. Values that identify something
  (names of fields, signatures) stay strict. Keys of number trees in a wrong
  order are sorted, because each number still means one thing; a number
  repeated with another value is an error.
- A Component Mapping box of a JPEG 2000 file after the JP2 Header box, as
  Acrobat writes it, is read: it cannot mean anything else (T.800, I.5.3.5).
- Pictures and text of pages show what comes before an error in damaged stream
  data (`Document::damaged_stream_data`, `damaged_page_content`), as other
  programs do, and say what is damaged. All other uses of stream data stay
  strict.
