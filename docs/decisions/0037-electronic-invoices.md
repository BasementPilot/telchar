# ADR 0037: Electronic invoices (ZUGFeRD, Factur-X)

Date: 2026-12-17. Status: accepted. Extends ADR 0036.

Source: the specification ZUGFeRD 2.6.0, which is Factur-X 1.10.0 (local in `spec/zugferd/`).

**Telchar does the PDF half.** An invoice of this kind is a PDF/A-3 or PDF/A-4f file with the same invoice as XML. The
application brings the XML. Telchar attaches it, associates it with the document, writes the metadata with their
extension schema, and finds it in other files. Amounts, taxes and code lists need the schemas and about 200 business
rules in XSLT; they belong to the application or to a crate above Telchar.

**The XML names its profile, the application does not.** `Invoice::new` reads the identifier of the specification
(BT-24), from which follow file name, version, conformance level and relationship. Two places that could contradict
each other become one. XML without a known identifier is refused. The only other data that are read are the countries
of the seller and the buyer (BT-40, BT-55).

**`set_invoice` needs the mode PDF/A-3 or PDF/A-4f**, and `finish` checks the file by the rules of `check_invoice`, where
warnings count as errors too: our own files have no reason for any. Two messages are not faults of the file and do not stop it:
that MINIMUM and BASIC WL are no electronic invoices in Germany (they are still permitted as a help for booking), and
how another form of the invoice should be named.

**Reading is tolerant, but does not guess.** Without metadata, files with a prescribed name are taken. Two different
candidates are an error that names both: the wrong one would be paid. The same file that is listed twice, as in all
65 samples, is one invoice. The metadata of ZUGFeRD 2.0 are read and lead to a warning. ZUGFeRD 1 has another syntax of
the XML and is not recognized.

**Problems and warnings are separate.** A problem breaks a rule of the specification for the PDF file; a warning names
what receivers can live with, such as a missing date. Attached files of other types than the permitted ones, such as PNG
(two of the samples), are problems (BR-HYBRID-19), as are content that is not of the stated type, and another file with
the name of an invoice.

**Countries change rules.** Between German parties, only the relationship `Alternative` is permitted, and faults of the
metadata and pages without text are warnings, as BR-FX-DE-03 demands for a transition period. Files that Telchar writes
do not use this exception. Between French parties, the profile XRECHNUNG is not permitted.

**Pages need text that can be seen** (BR-HYBRID-21). Text of the rendering modes 3 and 7 does not count, so a scan with
invisible recognized text is a problem. Whether the text is the invoice cannot be told.

**Name trees in the wrong order** (12 of the 65 samples) are read for attached files and collections, in the order of the
file. `Document::check` still reports them (7.9.6). The trees of structure and page labels stay strict, as a wrong order
there can change which value belongs to a key.

**How it was tested:** `tools/verify_invoice.py`. pypdf extracts the XML of the example and of all 65 samples with the same
bytes and metadata; veraPDF accepts the example as PDF/A-3u; its XML follows the schema and the Schematron rules of EN
16931, and one with a wrong sum does not. The samples are not in the repository, as their terms of use were not examined.

Mustang 2.27 (December 2026), a validator for the whole file, accepts the example, all 65 samples, and new files of Telchar as
PDF/A-3u with the XML of each of the samples. With faults in the metadata, it reports nothing that `check_invoice` does not
report; that a version outside the list of codes is a problem and not a warning was learned from it. It does not
notice some that `check_invoice` does: another profile in the metadata than in the XML, a relationship that the
profile does not permit, and another namespace.

**PDF/A-3 is the safe choice.** The specification permits PDF/A-4f (BR-HYBRID-02), and veraPDF accepts our files, but Mustang
rejects every file that is not PDF/A-3. Receivers with such programs could refuse a correct invoice.
