# ADR 0044: Comparing documents

Date: 2026-12-19. Status: accepted.

**What people see counts, not objects.** Two files can have nothing in common inside and look the same, for example before and
after `Document::optimize`. So `compare_documents` in `telchar-render` compares words and pictures of pages. Metadata,
links, bookmarks, signatures and the structure are not compared, and neither is text that is only in images.

**Words are compared over the whole document.** A new sentence at the beginning moves words to other pages, which is no
change of the text. The order is that of the content, and a word is different if one character is. The shortest list of
changes is searched (Myers 1986). With more than 2000 changes or 20 000 words that can take too long: then the texts are first
divided at words that occur once in both, and what cannot be divided counts as completely changed.

**Pages belong together if they share text.** That is at least a fifth of the words of the shorter page. Pairs never
cross, so a page that moved is removed in one place and added in another. Pages between two pairs, such as scans, are paired by
small pictures of 48 pixels if one side has more of them, otherwise in order.

**Pictures of a pair are compared pixel by pixel** from the upper left corner. Differences up to 8 of 255 do not count.
Nothing is shifted to fit: what moved looks different, also the rest of a page after a new line. The list of words says then
what really changed.

**Pages are read and drawn by all processors** (December 2026), in parts of some pages each, with their own copy of the
documents (`Document::for_thread`), so that encrypted documents need no password again. The results are put in order
and are the same as with one processor.

**What was not compared is not equal.** Pages that cannot be read or drawn are counted in `Comparison::not_compared`, and the
command ends with an error then. What is only drawn inexactly, such as fonts that are not embedded, is listed.
The exit codes are those of `diff`: 0, 1, and 2 for errors.
