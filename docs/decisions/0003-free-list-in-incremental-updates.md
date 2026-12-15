# ADR 0003: Entry 0 in incremental update sections

Date: 2026-12-15. Status: accepted.

7.5.4 NOTE 3 states that cross-reference subsections of incremental updates
"can never have an object number of zero". Deleting objects, however,
requires adding them to the linked free list whose head is entry 0 (7.5.4),
and the worked example of Annex H.7 rewrites entry 0 in every update section
(stages 1–4). The note is informative; the normative free-list rules and
Annex H.7 take precedence. `IncrementalUpdate` therefore always writes entry 0,
relinks the free list in ascending object-number order, reuses freed numbers
with their incremented generation (H.7.5), and never reuses entries whose
generation reached 65535.
