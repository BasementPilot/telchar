# ADR 0006: Encryption

Date: 2026-12-15. Status: accepted.

**Own primitives.** The project allows no dependencies, so `telchar-crypto`
implements SHA-2, AES, CBC, GCM, RC4, MD5 and SASLprep, tested with the
published vectors. The crate has not been audited. AES uses lookup tables and
its timing depends on key and data; keys are not wiped from memory. That is
acceptable for writing and reading files on a computer the user controls, not
for a service that lets others measure many operations. The crate
documentation says so.

**Random numbers.** Keys come from the operating system. On Unix this is
`/dev/urandom`. The Windows functions need `unsafe` or a dependency, which the
project forbids, so the generator hashes the keys of `RandomState` from four new
threads with SHA-512. The standard library takes the first keys of every
thread from the system generator, but documents only that they are random, not
how. Applications that need a guarantee pass their own seed with
`Encryption::with_random`. Other platforms report an error instead of using
weak keys.

**Only AES-256 for new files.** `AESV3` with revision 6 (CBC) is the default
because every current reader tested supports it, except the Windows engine,
which rejects revision 6 files of all writers. `AESV4` with revision 7 (GCM,
ISO/TS 32003) is optional. The deprecated methods (revisions 2 to 4) can be
read, and files that use them can be updated, because an update has to keep
the encryption of the file. Revision 5 is an unpublished interim format that
7.6.2 forbids; it raises `Unsupported`.

**GCM initialization vectors.** A repeated vector reveals the authentication
key. Each writing session starts at a random 96-bit value and counts up.

**Passwords.** New passwords go through SASLprep with the Unicode 3.2 tables
of RFC 3454; unassigned characters (for example emoji) are refused as the RFC
demands for stored strings. When opening, the unprepared password is tried as
well, since some writers (pypdf) skip this step. An empty owner password is an
error: it would give everybody full access.

**Permissions** are requests to the reader, not protection. `IncrementalUpdate`
refuses to write if the file was opened with the user password and permits no
kind of change. Finer distinctions are left to applications, which see
`EncryptionInfo::allowed`.

**Not implemented at the time** (see ADR 0029)**:** public-key security handlers (7.6.5), which need the
certificate code of M13; encrypting only embedded files when writing.
