# ADR 0021: Image options, colours of PNG files, external data

Date: 2026-12-15. Status: accepted.

**Options in one structure.** `ImageOptions` has everything that Table 87 says about painting an image, with
defaults that do what `add_image` did. New entries need no new functions.

**Telchar checks matte colours, it does not mix.** A matte colour says that the samples are already mixed with it
(11.6.5.2). If they are not, readers compute wrong colours, without an error. Telchar therefore refuses samples
that cannot be a mixture: the less opaque a sample is, the nearer it has to be to the matte colour. This does not
cover JPEG files, palettes, `Decode` arrays and colour spaces with ranges other than 0 to 1.

**Statements of PNG files become ICC profiles.** PDF has no entries for them. The order is that of the PNG
specification: `cICP`, `iCCP`, `sRGB`, then `gAMA` with `cHRM`; what is missing of the last two is
taken from sRGB. `CalRGB` could express a gamma value and primaries, but not the curve of sRGB, and readers treat
ICC profiles more evenly. The `sRGB` chunk also decides about `Intent`. Some engines convert profiles only
approximately; `without_icc_profile` keeps the device colours.

**Code points for high dynamic range have no profile.** PQ and HLG describe light that the colour spaces of
PDF images do not reach, and a narrow range would need other samples. As the PNG specification permits, the other statements of the file
count then. If there are none, it is an error.

**Alternate images are written and checked, not chosen.** Which version is shown depends on layers and on
printing, which is the task of a viewer.

**Telchar never opens external data.** The name of the file is in the document, so that opening it could
disclose something or contact a server. `external_data` names the file, the caller decides, and
`decode_external` applies the filters. Writing works the same way: `move_data_to_file` returns the bytes and
stores nothing. Such data is not encrypted, and most readers do not load it.

**`DL` is a hint.** It is written for compressed images and never trusted when reading; only its type is checked.

**The limit of inline images** (4096 bytes) is reported when reading, because the standard says *should*; such
images are read nevertheless.
