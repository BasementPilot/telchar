# ADR 0024: Colour and print production

Date: 2026-12-15. Status: accepted.

**Colour spaces are read into the types that write them.** `Document::color_space` returns a `ColorSpace` that has passed the
same checks as one to be written, and `Document::check` uses it for all spaces of a file. Shared objects are read once,
and a space that refers to itself is an error, so that small files cannot cause much work. A colour table that is too
short is an error; one that is too long, which is common, is cut and reported. The `Range` of an ICC profile stream is
checked for its form but not returned, because it has to match the profile anyway.

**Colour tables from 256 bytes on are streams.** 8.6.6.3 permits strings and streams. As a string, every byte takes two
digits. Without compression, and for palettes of images without a colour space of their own, tables stay strings.

**The alternate space of a profile is optional and explicit.** Programs that do not know a profile use the device space with
the same number of components by themselves; `IccProfile::with_alternate` is for other cases. `IccProfile` can no longer be
`Eq`, as colour spaces contain real numbers.

**`URLs` only contains URL specifications.** The errata removed embedded files from Table 402. `ProfileReference::new` takes all
values from the profile, which can have any number of colourants. PDF/A-4 forbids the reference (ISO 19005-4 6.2.3, found
with veraPDF), so that it is refused for output intents of that subtype.

**Spectral data are passed through.** ISO 17972-4 (CxF/X-4) was not available. Only what ISO 32000-2 says is checked: the data
are XML and describe the colourant exactly once. It does not say whether `SpotInkName` is an attribute or an element, so
both count. No example file contains such data, as it could not be verified. Documents in other encodings than UTF-8 are
refused when writing and not reported when reading.

**Deprecated features are written only before PDF 2.0.** Separation dictionaries and `Trapped` in the information dictionary
need a builder for an earlier version. `pdf:Trapped` in the metadata stream is not deprecated and is always written.
Trap networks are not written; the checks report a wrong number or place.

**Printer's marks with several appearances** use the name `Default` for the one that is shown. PDF/A does not permit several
appearances.

**A failed annotation leaves a null object.** Before, the identifier stayed reserved, and the document could not be finished
after the error.

**Tests.** MuPDF puts the colourants of an NChannel space on their own plates with the tints that were set, and not the result
of the tint transformation. It composites in the space of the output intent, so that this needs a file without the RGB
intent. MuPDF, PDFium and the Windows engine show the colours of the tint transformation, and the Separation space in
`Colorants` gives the same colour for the spot colour alone. The profile's name is compared with LittleCMS.
