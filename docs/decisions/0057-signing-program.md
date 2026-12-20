# ADR 0057: Signing on the command line

Date: 2026-12-20. Status: accepted.

The library could sign (ADR 0007), but the program could not.

**`telchar sign` writes a new file** with an incremental update. Earlier signatures stay valid. If one of them forbids what is asked, it
is an error. After writing, the program checks the signature as a reader would, and says what that one will object to.

**Keys come from files** (PKCS #12 or PEM). The password can be in the variable `TELCHAR_KEY_PASSWORD`, because others can see
command lines. Smart cards and the certificate store of the system need libraries of others; applications can connect them with the trait `Signer`.

**Time-stamps are the only use of the network** in Telchar, only in the program, and only if the user gives an address with
`--time-stamp`. The authority gets a hash value and not the document. Only `http://` is possible: TLS would be a large part of its own,
and RFC 3161 needs none, because the answer is signed and checked against the request. An authority that is only
reachable with `https://` cannot be used. The libraries still never use the network.

**Checked** with `crates/telchar-cli/tests/sign.rs`, also with a small server for time-stamps on the same computer.
