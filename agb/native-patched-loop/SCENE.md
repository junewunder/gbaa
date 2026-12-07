# native-patched-loop: what it draws

`just agb-tests` builds this into `$GBAA_DATA/agb/native-patched-loop.gba`.
The stage-A lifter's check runs it (`just lift-check`, the
`native-patched-loop` table of `crates/codegen/lift-check.toml`, on
`units/native-patched-loop-600.toml`); what it exercises is in
`src/main.rs`'s header (unit `native/lift-patched-iwram-loops`).

Mode 3, BG2 on, from the first frame of the loop. Each frame `f` (from 0)
draws two pixels, colour BGR555: at `(f % 240, f / 240 % 80)` the low 15
bits of `pl_run(f, 2 + f % 5, BUF)`, the loop run with template `f & 3`
(3 taken as 1) in its slots; and at `(f % 240, 80 + f / 240 % 80)` the low
15 bits of BUF's two words xored, where `pl_dec` stored the result's low
two bytes, forward at bytes 4 and 5 or reversed at bytes 3 and 2 (bit 2
of `f`).

Nothing is ever cleared, so by frame 600 rows 0-2 and 80-82 hold frames
0-599. The rest of the frame buffer is what agb's start-up left in VRAM
(sparse dots), the same every run.

| Frame | Pixel     | Colour   |
|-------|-----------|----------|
| 0     | (0, 0)    | `0x0150` |
| 1     | (1, 0)    | `0x7FFF` |
| 2     | (2, 0)    | `0x46BE` |
| 4     | (4, 0)    | `0x5FC4` |

(Read from our interpreter's VRAM at frame 600, `gbaa-interp --peek`.)
A lift that runs the slots as the ROM's `mov r0, r0` draws `f + n` in the
top rows (frame 0: `0x0002`) and its low two bytes in the bottom ones.
mGBA 0.10.5 draws frame 600 as hash `a864ab01e38c5e31`, as our
interpreter does (`just unit native-patched-loop-600`, 2026-12-06).
