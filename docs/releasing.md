# Releasing

Nothing has been released yet. This is what a release takes. Publishing to
crates.io is permanent: versions can be yanked, but not deleted.

## Before the first release

1. Choose a licence: add its text, `license = "..."` to `[workspace.package]`
   and `license.workspace = true` to each crate.
2. Rename the repository on GitHub, if wanted, and then change the addresses
  .
3. Look through the API once more. Before 1.0, changes that break programs need
   a new minor version (0.2.0). Open questions:
   - 205 public enumerations are exhaustive, so a new variant breaks programs.
     Those that describe what was read should be `#[non_exhaustive]`; those
     with a closed list in the standard need not be.
   - About 490 functions return a `Result` without a section `# Errors`.
4. Remove `publish = false` from `Cargo.toml`, and check the packages with
   `cargo package --workspace` (it asks crates.io for the names of the crates).

## Each release

1. All checks of AGENTS.md pass, also those in `tools/`.
2. Set the version in `[workspace.package]` and `[workspace.dependencies]`. The
   producer of PDF files contains it: run the examples again.
3. Give the part "Unreleased" of CHANGELOG.md the version and the date.
4. `cargo publish --workspace --dry-run`, then, with the approval of the
   owner, `cargo publish --workspace`.
5. Tag the commit (`v0.1.0`) and describe the release on GitHub.

After the first release, crates.io can accept releases from GitHub Actions
without a stored token ("trusted publishing").
