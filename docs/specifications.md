# Specifications

| Document | Local file (`spec/`, not committed) | Used for |
|---|---|---|
| ISO 32000-2:2020 + Errata Collection 3 (2026-06-01) | `ISO_32000-2_sponsored_EC3.pdf` | Everything |
| ISO/TS 32001:2022 | `ISO_TS_32001-2022_sponsored_EC3.pdf` | Hash algorithms (M13) |
| ISO/TS 32002:2022 | `ISO_TS_32002-2022_sponsored_EC3.pdf` | Signatures (M13) |
| ISO/TS 32003:2023 | `ISO_TS_32003-2023_sponsored.pdf` | AES-GCM (M12) |
| ISO/TS 32004:2024 | `ISO-TS-32004-2024_sponsored.pdf` | Integrity protection (M13) |
| ISO/TS 32005:2023 | `ISO-TS-32005-2023-sponsored.pdf` | Structure namespaces (M11) |
| PDF Association AN001–AN003, PDF Declarations | `PDF20_AN00*.pdf` | Black point compensation, associated files, metadata locations |
| Well-Tagged PDF 1.0 | `Well-Tagged-PDF-WTPDF-1.0.pdf` | Accessibility (M11) |
| RFC 1321 | — (test vectors in code) | MD5 for file identifiers (14.4) |

Errata applied so far: #300 and #327 (number syntax, EBNF in
`PDF-Integer.ebnf` / `PDF-Real.ebnf`), #379 (object and generation number
syntax, `PDF-ObjectNumber.ebnf` / `PDF-GenerationNumber.ebnf`).
