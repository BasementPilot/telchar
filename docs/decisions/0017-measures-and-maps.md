# ADR 0017: Measures and maps

Date: 2026-12-15. Status: accepted.

**Telchar measures, not only describes.** A measure dictionary is of no use if nothing can apply
it, and no tool at hand does. `Ruler` calculates distances, areas, angles, slopes and
coordinates from the same types that are written and read, and `format_measurement` is the
algorithm of 12.9.2. The example of the standard is a test.

**Rounding carries over to larger units.** The algorithm does not say what happens if the
last unit rounds up to a whole larger one. Telchar shows 1 ft instead of 0 ft 12 in. Values that
differ from a whole number only by the error of floating-point numbers count as whole, because the
algorithm ends at the first unit without a fraction.

**A measured value is computed, unless the caller gives another text.** `Annotation::with_measure`
sets the contents to the length or the area. The intent says that the annotation is a dimension.

**Viewports keep the order of their corners.** It determines the directions of the axes
(Table 265), therefore `Viewport` has two points and not a `Rect`, which would be normalized.

**Other units along y without a factor have no distances.** The functions return `None` then, as
`CYX` demands, and not a number without meaning.

**No geodesy.** Telchar writes and reads coordinate systems as EPSG codes or Well Known Text, but
does not interpret them, and does not convert between datums or projections. `position` and
`locate` fit an affine transformation to the points: exact in the projection of the map,
approximate for latitudes and longitudes. A measure whose points are on a line is refused, because
it determines no position. `PCSM` is stored, but not used for that, as the standard does not say
how its twelve numbers are arranged.

**What is wrong but harmless is only reported.** Reading fails if a measure could give wrong values, for
example without conversion factors or with different numbers of `GPTS` and `LPTS`. Unknown
units or precisions get the defaults and are found by `check`.
