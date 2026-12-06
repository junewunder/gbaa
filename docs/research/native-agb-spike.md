# Spike: an agb program as a native Rust program

Unit `native/agb-spike`, 2026-10-31/11-01. The first native port,
by hand, at the smallest scale: `agb/native-spike` (a program of ours
written for it) lifted to `crates/native-spike`, a Rust program with no
`Machine`, no registers and no GBA addresses, per
docs/native-port-design.md (sections 1-3 and 7). Its hardware is a
throwaway adapter; the real library is `native/hw-library`.

The program (`agb/native-spike`, `SCENE.md`) moves a sprite over a
scrolled background with a V-blank handler counting frames; the port's
check (`just native-spike`) matched the play build's frame hashes over a
600-frame script and caught a planted wrong store (2026-11-01). What
follows is what that took that the code doesn't say.

## What was hard

- **Time, at once.** The first agb version computed its tiles and map at
  run time (`% 3`, `% 5` per pixel: calls into the division routine).
  Set-up then took longer than the first frame, so in the play build the
  first wait returned a frame late and the display came on at frame 3;
  a native program, where code takes no time, shows it at frame 2. That
  is section 7's lag problem at the smallest scale, met before the first
  frame. The spike side-stepped it in the agb source (the tables became
  `const`, so set-up is a few thousand cycles) and kept set-up from
  showing anything (DISPCNT 0, backdrop colour unwritten until the first
  commit), so frame 1 is black whatever set-up costs. A real game's
  boot will cross V-blanks (Emerald's does), and its frame count from
  power-on depends on how long its code took: the exact play build
  cannot be the oracle there. A play build at `--timing native` shows it
  at frame 2 too, since its code takes no time either.
- **The frame boundary.** Matching hashes needed the native program's
  frame N to be exactly the play build's: frame N is what the beam drew
  before the Nth V-blank, the keys latched after it are the script's
  frame N - 1 (desktop's `shown - 1`), and the handler runs after the
  present. Drawing all 160 lines at the wait instead of line by line is
  only right because the program changes the display in V-blank alone;
  the real `wait_vblank` must draw from the beam's line, as the design
  says.
- **Little else.** With the same renderer on both sides the adapter
  matched on the first run. Nothing in the program needed a hole.

## Done by hand that the lifter must do

The ROM has 107 functions (discovery 104); the program's own code is
two of them: `main` (set-up, update and commit inlined into it by
rustc) and the handler's closure. Everything else is agb, `core` and
`compiler_builtins`. What the hand lift did, as rules for the printer:

1. **Recognise agb's library and replace it, not lift it.** The entry
   and crt0 (`.data`/`.iwram` copies), `add_interrupt_handler` (a
   heap-allocated, pinned linked list of boxed closures walked by agb's
   IWRAM master handler, under `critical_section`), `VBlank::get` and
   `wait_for_vblank` (`IE`, `DISPSTAT`, `swi VBlankIntrWait`), and the
   allocator behind them. Lifted literally they are a heap, a list of
   function pointers and an IRQ dispatcher in IWRAM; replaced, they are
   `g.hw.irq.on_vblank(f)` and `hw::wait_vblank(g)?`. That is the
   `library-matching` research applied to agb: a recognised library maps
   to `Hw` calls, an unrecognised one is lifted and its IRQ list is a hole
   (an indirect call through heap data).
2. **Constant-address stores become fields**: `0x0400_0010` to
   `bg[0].scroll_x`, `0x0700_0002` to `oam[0].attr1`, `0x0500_0204 +
   bank * 32` to `obj_palette[bank * 16 + 2]`. Needs each store's address
   as a value set (codegen's), then the I/O map; an address computed in
   a loop indexes the array behind it.
3. **Copy loops become slice copies**: a counted loop of halfword loads
   from ROM and stores to VRAM is `copy_from_slice`. Without that idiom
   it is still correct as `vram[base + i] = ROM_TABLE[i]` in a loop.
4. **ROM data becomes typed constants**, by the width the code reads it
   at (here `[u16; N]`). The hand lift reproduced the tables with the agb
   source's `const fn`s; a lifter prints the bytes.
5. **`KEYINPUT` inverted is `keys.held()`**: `!load16(KEYINPUT) & 0x3FF`
   recognised, or printed as is through `hw.io`.
6. **Globals to `Ram`, locals to locals.** The frame counter is a
   `.bss` global; the game state (`State`) lives in `main`'s stack frame,
   and stays a local only if stack slots are recovered as locals; in
   stage A (byte RAM) it is bytes of a stack array.
7. **The frame loop keeps its shape.** `loop { wait; read; update;
   commit }` printed as is, the wait a call returning `Result` so the
   host can stop it, needed nothing special.
