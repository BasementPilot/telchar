# ADR 0005: Colour management, meshes and transparency groups

Date: 2026-12-15. Status: accepted.

**ICC profiles.** Applications supply their own profiles; `IccProfile::parse`
checks header, tag table, class and colour space (Table 67) and that the
needed transformation exists, but does not evaluate profiles. `IccProfile::rgb`,
`gray` and `srgb` generate small matrix/TRC display profiles (ICC.1:2010) in
pure Rust, so no third-party profile is needed for sRGB output. LittleCMS
converts the generated sRGB profile to sRGB without any difference. The
creation date is fixed to keep output reproducible. Profiles of ICC version 5
raise `Unsupported`.

**No `Alternate`.** It is optional, readers should not use it, and every
reader that supports PDF 2.0 has to support the profile itself.

**Colours are checked.** `add_color_space` returns the embedded space,
`Resources::add_color_space` its name with the component ranges, and the
content builder checks count and range for `scn`/`SCN`. The standard lets
readers clip silently; a writer that produces such values has a bug. A colour
needs a preceding `cs` in the same content stream, even where the initial or
inherited space would do.

**Functions of types 2 and 3 have no `Range`.** It is optional there, and all
users of functions clip to their own range. Cubic interpolation (`Order 3`) of
sampled functions is not offered because the standard does not define the
spline and readers ignore it.

**Meshes use whole bytes.** Flags have 8 bits, coordinates 8 to 32 and
components 8 or 16. The standard defines padding for vertices only; whole
bytes make the question irrelevant for patches. `Decode` is derived from the
points and the colour space.

**Soft masks know their group.** The builder remembers the group attributes
of its form XObjects. A soft mask therefore fails early if its `G` is no
transparency group, lacks the colour space a luminosity mask needs, or if the
backdrop does not fit that space (Table 142).

**Renderers.** `tools/verify_color.py` compares with colours computed in the
tool. MuPDF passes all checks; it does not paint `Background` for mesh
shadings. The Windows engine is a second opinion for the features it
implements; its gaps are listed in the tool.
