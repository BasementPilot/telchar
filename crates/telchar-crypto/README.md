# telchar-crypto

The cryptographic primitives that PDF files need: hash functions, AES, RSA,
elliptic curves and random numbers.

**Not for other purposes:** the code is tested with published vectors, but has not
been audited and is not hardened against side channels. For other software, use
an established cryptography crate.

This crate is a part of [Telchar](https://github.com/BasementPilot/telchar#readme), a zero-dependency PDF engine in
pure Rust. Most applications should use the crate `telchar`, which contains all parts.

## License

MIT or Apache-2.0, at your option.
