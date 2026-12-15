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
