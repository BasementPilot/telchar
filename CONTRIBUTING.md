# Contributing

Thank you for helping. For anything larger than a fix, please open an issue
first, so that nobody works in vain.

## Rules that do not change

- **No third-party dependencies**, not even for development, and no `unsafe`
  code. [AGENTS.md](AGENTS.md) has the complete list of rules; it is meant for
  people as well as for coding agents.
- The standard decides, not what other programs do. Name the clause in the code
  or in the test. Do not copy text from ISO standards into the repository.
- What cannot be done is an error (`ErrorKind::Unsupported`), never a silently
  wrong result.
- Telchar places content; line breaking, pages and tables belong to layout
  libraries.
- Do not take code or data whose licence does not permit it. Test files need a
  known origin and licence, noted next to them.

## Building and testing

Rust 1.88 or later is all that is needed:

```text
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
```

The examples write to `examples/output/`, and these files belong to the
repository. If a change alters them, run the examples concerned and commit the
new files.

The programs in `tools/` compare the results with other implementations. They
need Python with PyMuPDF, pypdf and others, named at the beginning of each
program, and are not needed for most changes. The maintainers run them.

## Finding your way

- [docs/architecture.md](docs/architecture.md): the crates and how they work
- [docs/decisions](docs/decisions): why things are as they are
- [CONFORMANCE.md](CONFORMANCE.md): what is done, clause by clause
- [docs/implementation-plan.md](docs/implementation-plan.md): what could be next,
  and what is left out on purpose

## A good change

- does one thing, with a message that says why
- has tests for right input, wrong input and the limits
- updates the [changelog](CHANGELOG.md), and [CONFORMANCE.md](CONFORMANCE.md) if
  a limitation changes

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as MIT or Apache-2.0, without any additional terms or conditions.

Please be kind: the [code of conduct](CODE_OF_CONDUCT.md) applies everywhere in
the project.
