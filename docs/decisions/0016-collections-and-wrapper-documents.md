# ADR 0016: Collections and wrapper documents

Date: 2026-12-15. Status: accepted.

**All attachments belong to the collection.** That is the rule of 12.3.5.1. `set_collection`
therefore only describes fields and presentation, and files are attached as before.

**Values are given with the file, fields with the collection.** Whether keys and types match is
checked by `finish`, so the order of the calls does not matter. Values without a field are an
error when writing and ignored by `check`.

**Folders connect with files through the names of the attachments.** `attach_file_in` writes the
prefix with the number of the folder and uses the file's own name, as 12.3.5.2 demands.
The index of a folder is its number. The root has a range of free numbers, so that other programs
can add folders.

**Names in folders are compared with Unicode's upper and lower case mappings,** applied to each
character. This is not the complete normalization of canonically equivalent characters.

**Siblings are sorted by name if the collection has no sort key.** Otherwise the caller's order
stays, because the value that counts for a folder is up to the program that shows it.

**A wrapper document has one method.** `set_encrypted_payload` writes the file, the association,
the collection and the payload dictionary together, because 7.6.7 fixes all of them. The name of the
file comes from the cryptographic filter; the real one is never asked for. Telchar refuses
a payload that it can read without it being encrypted, and accepts any security handler.
The requirement `Collection` for a wrapper is an error, although Table 275 only advises against it.
