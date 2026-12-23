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

[docs/security.md](docs/security.md) names the limits for files from strangers,
what the application has to do itself, and the state of the cryptography. The
private keys in `tests/fixtures` are public test data.

## Versions

Before 1.0, only the latest release gets fixes, as a new release. Please check
whether the problem is still there in the latest one or in the branch `main`.
