# ADR 0032: Multimedia and 3D artwork

Date: 2026-12-16. Status: accepted. Extends ADR 0010, 0013, 0017 and 0027.

**Telchar embeds media, it does not interpret them.** Sound, video, U3D and PRC are formats of other standards. The only
thing that is examined is the signature at the beginning of 3D files, because a wrong `Subtype` is an easy mistake. The
names of nodes in a view, and the functions that a command calls, are therefore not compared with the file.

**Sounds, movies and alternate presentations are deprecated and not written** (13.3 to 13.5). Renditions and rich media
replace them.

**Required and preferred options are separate values.** `MediaOptions` stands for `MH` (the viewer has to honour it, or it
does not play) and `BE` (it does what it can). Options without this information become `BE`: a player that cannot set the
volume should still play.

**Names of renditions are in UTF-16BE,** also where ASCII would do, in the name tree and in `N`, as the errata ask.

**Telchar creates references from indexes.** A view, a configuration or an instance is chosen with its index when the
content is built. The same object then stands in all places, which the standard requires and which is easy to get wrong:
the view of a comment is the view that the annotation shows, `TI` is in `Instances`, scripts are also in `Assets`.

**A comment on an existing model** (`Annotator::add`) needs a view that is an object of its own in the file. A direct view
dictionary is an error; a copy would not be "the current view" of Table 324, so that viewers would never show the comment.

**The camera has x to the left.** 13.6.5 says that z points away from the viewer, x to the right and y upwards. That is a
left-handed system, in which models in right-handed coordinates would be mirrored. Acrobat Reader does not do that: it
takes the matrix as a rotation, with z away from the viewer and y upwards, so that x is to the left. Seven views of a
real U3D model (level, from a corner, from above; perspective and orthographic) were where this predicts, to the pixel.
`Matrix3D::look_at` gives such a rotation, and `View3D::project` (for example for posters) calculates in the same way.

**`DV` is always written for artwork with views,** although the first view is the default: without it, Acrobat Reader
shows the model with a camera of its own when it is activated.

**Units follow the equation of 13.6.7.2,** not the sentence next to it, which contradicts it.

**`OB` of orthographic projections** is written, but `project` does not calculate with it: the standard does not say how
large the scaled artwork is.

**Screen annotations have `AA`,** the second type after widgets. Actions are added with `set_annotation_action` and
`on_annotation`, after the annotation, because most of them refer to it.

**Renditions with names cannot be added to existing files.** Everything else can.

**Diagnostics are a table.** Each dictionary of clause 13 is described by its entries and their kinds of values, and rules
that need more than one entry are code. Criteria are checked but never evaluated.

**What was tested.** pypdf reads everything that the example contains; the sound is decoded with Python's `wave`, the
posters are compared with a projection calculated with NumPy, and veraPDF accepts tagged screen, 3D and rich media
annotations. Acrobat Reader shows U3D and PRC models of other programs with views, sections, measurements and comments, and plays
sound (docs/viewers.md). **What was not:** pictures of videos, render modes and most lighting schemes. The 3D file of the
example is only a header, an empty scene.
