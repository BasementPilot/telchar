# ADR 0013: Actions and presentations

Date: 2026-12-15. Status: accepted. Replaces `ButtonAction` of ADR 0009.

**One type for all actions.** Links, outline items, buttons, events and the opening of
the document take the same `Action`. `Target` stays the simple form for going to a
place or a URI; `Target::Action` holds any other action.

**Sequences are flat.** `Action::Sequence` becomes the first action with the others in
its `Next`, which is how 12.6.2 orders them. `Next` is a tree in general; when reading,
its actions are listed in the order in which they run, and an action that occurs twice
is an error, because it could run forever.

**Actions are checked when the document is finished.** Only then are all fields, layers,
annotations, articles and files known. An action that names something that does not
exist is an error, not a dead button.

**Scripts are data.** Telchar writes and reports ECMAScript, it never runs it. Nothing
checks whether a script is correct, and the caller provides the value of a calculated
field. `Document::actions` lists all actions, so that a program can see what a file would do.

**The catalog's `OpenAction` is an array or an action.** A named destination therefore
becomes a GoTo action (Table 29 permits no names or strings).

**Deprecated actions are not written:** sound and movie. They are recognized when
reading. Rendition, 3D view and rich media actions came with ADR 0032. The platform-specific entries of launch
actions (`Win`, `Mac`, `Unix`) are not written either (ADR 0028).

**Transitions have only the directions of Table 164.** A combination that the table does
not list is an error.

**Presentation steps and articles are checked by tests and by a script that follows the
standard,** not by a viewer: the PDF programs available for development show neither.
