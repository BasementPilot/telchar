# Releasing

This is what a release takes. Publishing to crates.io is permanent: versions can
be yanked, but not deleted.

Before 1.0, changes that break programs need a new minor version (0.2.0). New
variants do not break programs if the enumeration is `#[non_exhaustive]`, as
those are that are likely to grow.

## Each release

1. All checks of AGENTS.md pass, also those in `tools/`.
2. Set the version in `[workspace.package]` and `[workspace.dependencies]`. The
   producer of PDF files contains it: run the examples again.
3. In CHANGELOG.md, add `## [0.1.0] - <date>` below "Unreleased" and its link at
   the end. The section becomes the text of the release on GitHub.
4. `cargo publish --workspace --dry-run`, then, with the approval of the
   owner, `cargo publish --workspace`.
5. Tag the commit (`v0.1.0`) and push the tag: `release.yml` builds the program
   for each system and makes a draft of the release, to be published on GitHub.

After the first release, crates.io can accept releases from GitHub Actions
without a stored token ("trusted publishing").
