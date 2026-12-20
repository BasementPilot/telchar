# ADR 0061: Long-term signatures on the command line

Date: 2026-12-20. Status: accepted.

A signature can be checked years later only if the answers of the authorities about its certificates are in the file:
whether they were revoked when it was signed. The library could store them (12.8.4.3, ADR 0007), but the program could
not fetch them.

**`--long-term` adds validation data** (PAdES B-LT): after signing, the program follows the chain of the certificate to
a root that was given, asks the authority of each certificate for an OCSP answer, or else downloads its revocation list,
from the addresses that the certificate names, and stores them with the certificates in the document security store.
That is done for the certificates of the time-stamp authority, too; if that fails, it is a warning. `--archive` then adds
a document time-stamp (PAdES B-LTA), which protects the data.

**The root has to be given.** Roots come with `--certificates` or `--trust`; the program does not use the certificate
store of the system, which needs libraries of others, and does not download certificates of issuers. If the chain does not
end at a given root, it is an error.

**The network is used only for this and for time-stamps** (ADR 0057), only with `http://`, and only in the program.
Before the answers and lists are stored, the signature is checked again with them; if they do not cover every certificate
of its chain, it is an error.

**Checked** with `crates/telchar-cli/tests/sign.rs` and `tools/verify_long_term.py`: a small server on the same computer
answers with OCSP answers, a revocation list and time-stamps from OpenSSL (`tools/make_long_term_fixtures.py`), and
pyHanko validates the signatures as PAdES B-LT and B-LTA, offline, with only the data in the file. OpenSSL reads every
stored answer and list.
