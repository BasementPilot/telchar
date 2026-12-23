# Security notes

What Telchar does with files from strangers, which limits apply, and what stays
the responsibility of the application. How to report a vulnerability:
[SECURITY.md](../SECURITY.md).

## What to expect

A PDF file, a font, an image or a certificate may come from an attacker. Telchar
must then not panic, not overflow the stack, not run or allocate without bound,
and not reach files or the network. All crates forbid `unsafe` code and have no
third-party dependencies.

| Capability | Behaviour |
|---|---|
| Files | The libraries take and return bytes. Names of other files in a document are reported, never opened |
| Network | Not used by the libraries. The application fetches time-stamps and revocation data. Of the program, only `telchar sign` uses it: with `--time-stamp` for the address that is given, and with `--long-term` for those that the certificates name (OCSP, revocation lists) |
| Scripts and actions | Never executed, only listed |
| Attached files | Returned as bytes. `telchar files --extract` removes folders and dangerous parts from their names |

## Limits

| What | Limit |
|---|---|
| Nesting of objects | 256 (`ParserOptions`) |
| Decoded data of one stream | 512 MiB, at most 8 filters (`DecodeLimits` of `telchar-filters`; `Document` uses these values) |
| Sections of cross-reference data | 10,000 |
| Entries of cross-reference streams | 33,554,432 |
| Objects in one object stream | 1,000,000 |
| Nodes of the page tree, outline items, form fields | 10,000,000; 1,000,000; 1,000,000 |
| Levels of the outline | 256 |
| Names and values of all form fields, with those that they inherit | 128 MiB |
| Actions of a document that `check` looks at | 200,000, and 4 for each object |
| Views, files and media that the annotations of one page list | 100,000 |
| Comparisons of names in certificates with name constraints | 1,048,576 |
| Names of all fields in an XFDF file, with those of their parents | 64 MiB |
| Operations of a page when drawing or reading text | 5,000,000 |
| Content that is decoded for a page when drawing or reading text | 1,000,000,000 bytes |
| Glyphs of a page when reading text | 2,000,000 |
| Operations of a page when applying redactions | 20,000,000 |
| Pixels of a picture, pixels painted for it | 100,000,000; 5,000,000,000 (`RenderOptions`) |
| Pixels of a PNG, GIF, BMP, TIFF or WebP file | 268,435,456 |
| An SVG image: nesting of elements, nodes, matches of style rules, drawn things | 80; 1,000,000; 50,000,000; 500,000 |
| Lines, curves and characters that an SVG image draws, also repeatedly | 10,000,000, and 16 for each byte |
| Filters of an SVG image: pixels of a picture, effects | 1,500,000; 200 |
| An answer of a time-stamp authority or OCSP responder, a revocation list from the network | 1 MiB; 64 MiB; 30 seconds for each step |
| An unpacked web font (WOFF, WOFF2) | 256 MiB |
| Steps of one glyph program | 1,000,000 |
| Bits of an RSA key, certificates in a chain | 8192; 10 |
| Rounds of password hashing in a key file | 10,000,000 |

There are more limits for single structures; they are constants next to the code
that uses them.

## Left to the application

- **Time and memory.** Telchar has no time limit and no limit for all streams
  together. A service should handle files from strangers in a process or worker
  that it can end, with bounds for both. `optimize` and `compare` use all
  processors; `optimize` keeps up to 256 MiB of decoded data, or one larger
  stream, while they are compressed at the same time.
- **Trust.** `Document::verify_signatures` needs the certificates to trust and
  current revocation data. A signature that is valid is not yet one from
  somebody you know: check `is_trusted` and what was changed after signing.
- **Redaction.** Read the report of `Document::apply_redactions`: it names places where the
  removed text still occurs.
- **Permissions** in encrypted files are requests to programs, not protection.

## Cryptography

The algorithms in `telchar-crypto` were written for this project and are tested
with published vectors. Nobody outside the project has audited them. AES uses
tables, so that its timing depends on keys and data, and keys are not wiped from
memory. Do not use Telchar where an attacker can measure time on the same
machine. RC4, MD5, SHA-1, DES and RC2 exist only to read old files.
