# Security

Telchar reads files from unknown sources, so reports of vulnerabilities are
welcome.

## Reporting

Please do not open a public issue. Use **Report a vulnerability** on the
*Security* page of the repository on GitHub; only the maintainers see it. Add a
file or a program that shows the problem, and the version or commit.

## What counts

- a panic, endless loop, or use of memory beyond the limits, caused by a file
- a signature, certificate or MAC that is accepted although it is wrong, or
  changes after signing that are not reported
- content that can still be found after `telchar redact` without being reported
- encrypted files that are weaker than their standard demands

Wrong output without such consequences is an ordinary bug.

## Known limits

- The cryptography in `telchar-crypto` is written for this project. It is
  tested with published vectors, but nobody has audited it. It is not hardened
  against side channels, and keys are not wiped from memory.
- Old algorithms (RC4, MD5, SHA-1, DES, RC2) exist only to read old files.
- There is no time limit for a file. Services should set their own.
- The private keys in `tests/fixtures` are public test data.

## Versions

There is no release yet: fixes go to the branch `main`.
