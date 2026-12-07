---
title: Measuring a lifter naming or typing change: A/B lifts and the fast loop
hook: same binary twice (one with --no-… or a temporary env switch), pret-score on each via a games file; C programs lift in seconds with GBAA_UNCAPPED=1; agbcc's DWARF ranges are whole scopes (2026-11-29)
---

What readable/register-split learned (quack, 2026-11-29).

- **A/B on one binary.** Lift the game twice with the same `target/release/gbaa-lift`, once with the
  pass's off switch (`--no-reg-split`, `--no-ref-binds`, …), into `out/lift-emerald` and
  `out/lift-emerald-base`; Emerald's lift took 20 min under `--mem 4G`, two at once fine. Score the base
  with a copy of `crates/pret-score/games.toml` whose `lift` lines point at the base folders
  (`pret-score --games /tmp/games-base.toml --out …`); 15 s each.
- **No off switch?** A temporary `std::env::var_os("GBAA_AB_OFF")` check in the pass (removed before
  commit) gives the base from the same binary; gate every side fix in it too, or the base isn't main's.
  Copy the binary into /tmp at the job's start, and restart the job after any rebuild
  (readable/ref-through-copies, 2026-12-06).
- **Base from main's lifter in a worktree: give it its own `CARGO_TARGET_DIR`** and keep the worktree until
  its lifts end (gbaa-lift finds `crates/` from its build path, and panics once the worktree is gone). Sharing
  this checkout's `target/` makes cargo call the lane's own build fresh afterwards: both binaries were main's.
  `cmp` the two binaries before lifting (readable/index-fold-unread-register, 2026-12-06).
- **A DWARF local's C type is in the names map** (`Local::ty`, `"u8"`, `"struct Sprite *"`): a web named
  for an integer (`windowId`) shouldn't be typed a pointer; pret-score's `wrong_types` counts those.
- **Comparing with a summary older than readable/score-new-kinds (2026-12-06):** `raw_addr` then held
  the stack slots (now `stack_slots`, Emerald 9437) and lacked ROM blobs and byte views; compare
  `raw_addr + stack_slots` across that line, or rescore the old lift with today's pret-score.
- **Per-function diffs.** The summary keeps only the worst 20 of each kind. To see which functions rose,
  print each row in `leftovers::score` behind an env var for the session (don't commit it) and `join`
  the two runs' rows; then diff the two lifts' text of a function.
- **Fast loop: the C programs.** `GBAA_UNCAPPED=1 target/release/gbaa-lift $GBAA_DATA/c/c-chain-agbcc.gba
  /tmp/x --name c-chain-agbcc` takes seconds and has DWARF names (`names/c-*.toml`); add `--bars
  crates/codegen/lift-check.toml` to see bar moves. `just lift-metrics [--lower-bars]` checks all bars
  (15 s) after a merge.
- **agbcc's DWARF ranges are a variable's whole scope**: a register's temporaries (call results in r0,
  table pointers in a reused register) sit inside the variable's range, so "the access is in the range"
  names them wrongly. Evidence that worked: only one web of the register fits the variable; not a call's
  result in r0-r3; no pointer use for an integer's name.
- **A call reads and writes registers the IR doesn't show** (arguments, results): a web's blocks can
  have no IR access of its register at all; use its live-in points instead.
- Both native route checks in one job (`bash script` under `just long start NAME --mem 14G`): Metroid's
  lift, build, play build and route 4 min, Emerald's build 7 min and route 2 min on quack, given a fresh
  Emerald lift.
- **agbcc's register copy is `adds rD, rS, #0`**: in the IR an `Adc { b: Const(0), c: Bit(false) }`, not a
  bare `GetReg`. A pass following a value back through registers must see through it (readable/switch-case-names
  missed every enum parameter until it did); `lsl #24; lsr/asr #24` is its byte narrowing.
- **A Thumb `ldr` is `Ror(Load.word, (addr & 3) * 8)`** in the IR: a pass following a value back to a load (a
  spilled parameter's reload from `[sp, #k]`) must see through the rotate, as `table_cases` does
  (readable/switch-case-names found no spilled parameter until it did). A spilled slot usually "escapes" by
  frame.rs's rule (an address passed below it makes every slot above escape): check the lent objects too.
- **No single-function lift**: an Emerald lift (20 min, `--mem 6G`) is the debug loop; a throwaway
  `eprintln!` keyed on an env var and the function's entry (`self.f.entry | 1`) saves a second guess.
- **A spilled parameter's DWARF home** (`slot = k` in `[locals]`, plus `dwarf::prologue_sp` for the frame offset)
  names a slot's family outright (readable/switch-spilled-escaping-slot): a meet over its stores fails on any
  reassignment (`fontId = str[i]`), and agbcc spills a `u8` as a word, so the variable fits *inside* the access.
- **`native::is_line_note` refuses a line with its `\n`** (it rejects any whitespace after `// `): trim the
  end of a `split_inclusive('\n')` line first. It left readable/names-in-range's one-line rule dead for a
  whole A/B lift, silently (2026-12-06).
- **Which webs a DWARF name may take** (readable/names-in-range): `local_names::strays` (caller's value,
  dead write, one line note's temporary, a copy into another variable's register) and `Split::doubt` for
  value_names' register copies; the remaining `names_off_line` (Emerald 8097) is mostly webs these rules can't see.
