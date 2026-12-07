# c-macro: what it draws

`just c-tests` builds this into `$GBAA_DATA/c/c-macro-agbcc.gba` and
`c-macro-gcc.gba`; both draw the same frames. Mode 3, BG2 on: six 8x8
squares, one per task, each its own colour, start along a diagonal from
(10, 8) and move one or two pixels a frame, turning at the screen's edges;
each has a white pixel at its middle (`item_mark`). The rest of the screen
stays black. Frame 600: hash `5f112876853e4d74`, the same in mGBA 0.10.5
and our interpreter (`just mgba-diff`, 2026-12-07).

What it is for: `ITEM_OF`, a macro (a task's item by its slot), inlined
by both compilers at five sites, and `ITEM_OF_LOW`, the same with another
mask, at one. `helpers/c-macro-agbcc.toml` declares `item_of` by one site
(native/lift-helper-match): the lift prints its body once in `helpers.rs`
and calls it at the five sites, and its report lists `item_mark`'s as a
near miss. The gcc build has no helpers file: the lift makes the same
helper from its clone count (readable/lift-helper-auto), named by its
shape (`h_<hash>`), with the same calls and near miss.
