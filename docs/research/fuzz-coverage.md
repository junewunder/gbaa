# Fuzzing for graphics coverage: what play reaches, and what it takes

What reaching graphics a route doesn't show cost on Emerald and on Kirby
& the Amazing Mirror (the owner's call,
`d/asset-extraction-reach-graphics-route`):
how far random play from saves and game state goes, where it goes flat,
and what only a game-specific sweep reaches, with why. The fuzzer is
`crates/fuzz` (`gbaa-fuzz`; `just fuzz-coverage`, `just kirby-fuzz`); how each sweep drives its game is
`crates/fuzz/src/worker.rs` (Emerald) and `kirby.rs`. Emerald's runs are
scored by `just assets-coverage` against pret's image, palette and
tilemap files used in play, Kirby's against the static scan's LZ77
blobs. Runs were on quack, 2026-10-28 to 2026-11-18.

The Emerald denominator changed twice as the scorer learned what play
can't use: 7,405 used files at first; 6,755 from `assets/fuzz-to-90`
(2026-10-30), leaving out the tileset palette slots the map loader never
copies; 6,591 from `assets/coverage-unscripted-anim-tags` (2026-10-31),
leaving out battle-animation files whose `ANIM_TAG_*` no script loads.
Each figure below names its denominator.

## Random play: cheap, then flat

The spike (`assets/fuzz-coverage-spike`, 2026-10-28): 10 workers for 45
minutes, 7.5 CPU-hours, from the new-game route's states, a crafted
save, mutated saves and RAM pokes, keeping states that reached new code,
loads or graphics. It found about 1,200 image and palette symbols (the
route: 94), and 47 screens the route never shows, all within the first
CPU-hour or so; scored later, 1,609 of 7,405 used files (21.7%; the
route 132). Screens flatten first; graphics were still rising about 110
symbols a CPU-hour at the end. Story-gated screens need states a random
walk won't make, and a mutated save can only partly fake them: flags
and vars set at random rarely make a consistent story point.

A shared corpus and the first sweeps (`assets/fuzz-v2`, 2026-10-29)
doubled that for the same CPU: 2,987 of 7,405 (40.3%). Item icons fell,
48% to 8%: the spike's random bags were browsed often, and v2 spent
those iterations on battles. Footprints stayed at 2: only the Pokédex's
entry page draws them, and random presses rarely page through it.

**The curve to 64%** (`assets/fuzz-to-90`, 2026-10-30), with the story
seeds, the Pokédex and bag sweeps and v2's species, trainer and map
sweeps, scored every 5 minutes. Two runs: **f90a** (15 workers, 55
minutes; a sweep battle in five iterations, a map boot in twenty) ended
still climbing at 61.7%, its sweeps some 15% short. **f90c** (22
workers, 55 minutes, 20.6 CPU-hours; a battle in three iterations, a map
boot in ten) finished its sweeps by about 40 minutes and went flat:
31.3% at 5 minutes, 51.3% at 20, 61.6% at 35, 63.2% at 40, then 12
files in the last 10 minutes, ending at **4,325 of 6,755 (64.0%)**,
86.1% with the static scan's greyscale sheets. Random play won't reach
the rest, and why:

- 412 still front pictures (`gMonStillFrontPicTable`, read only by
  `pokemon_jump.c`, the wireless Pokémon Jump), with the other link-only
  screens (Union Room, wireless status, Berry Crush, Dodrio Berry
  Picking, Mystery Gift's cards and news, about 130 files);
- about 280 battle animation files: a move's animation plays only when
  the move is used, and a sweep battle's moves are rarely picked;
- 190 Pokémon icons and 165 PC storage files: the PC was never opened
  with a full box;
- 129 overworld objects: NPCs behind flags on maps a boot doesn't show;
- the intro movie, Rayquaza's cutscene, the slot machine, roulette,
  decorations, berries' tags, the PokéNav and contests, each a screen of
  its own.

Past 64% each takes a sweep that walks into it. The link-only files stay
in the denominator (june, 2026-11-01); without them play's share would
be about 70%.

## What the sweeps found

Each sweep, its unit and its result in files:

- **Pokédex and bag** (`assets/fuzz-dex-bag-sweeps`): footprints 386 of
  387 (the one left is the question mark's, which no national dex entry
  shows) and item icons 218 of 218, in 18 CPU-minutes. A footprint is
  1bpp expanded to 4bpp in code (`DrawFootprint`), so it reaches VRAM as
  computed bytes; the scorer finds it by the ROM table `runtime::prov`
  guesses they came from (`table` rows).
- **Contests and the Frontier** (`assets/fuzz-contest-frontier-sweeps`):
  talking to a Frontier attendant by pressing A from a crafted position
  never started a challenge; starting the attendant's script in the
  game's own script context did, and a contest is the receptionist's
  part written as a script. Contests and the Frontier went from 0 to 12
  of 14 images; the two left (`gJPContestGfx1`, `gContestFaces_Gfx`)
  only the scan has. Still short: Tower multis (picking a partner takes
  walking to one), Dome battles (the pre-battle room's menu doesn't move
  on), Factory doubles (sits on a summary screen) and the Pike (reset
  before any battle).
- **PC boxes** (`assets/fuzz-pc-box-sweep`), scored with f90c's workers:
  4,672 of 6,755 (69.2%, from 64.0%), 89.9% with the scan. Pokémon
  icons 414 of 415: Deoxys's is read from 0x400 into its sheet (its
  form frame), never its start. `box_selection_popup.pal` is never
  loaded: `LoadChooseBoxMenuGfx` loads it only when asked to, and no
  caller asks.
- **Moves** (`assets/fuzz-move-sweep`, and its foe-side and
  contest-appeal follow-ups): battle animations 197 of 291 images and
  all 34 tilemaps. A move that fails skips its animation, so each sweep
  battle sets up what its move needs (`MoveSetup`). Of the files still
  missing before the setup, 167 belonged to an `ANIM_TAG_*` no script in
  `data/battle_anim_scripts.s` loads: only the tag table points at them,
  so no play reaches them (the scorer leaves them out since). Five
  backgrounds are drawn only in a contest appeal, and reach VRAM as
  computed bytes (`RelocateBattleBgPal` rewrites each entry's palette
  bits), so the scorer counts a compressed file found by a `table` row
  at its blob's start.

## Story seeds

**Crafted story saves** (`assets/fuzz-story-seeds`; `just
emerald-story`, 12 points along the main story) gave a little, not the
jump hoped for: 3,448 against 3,496 of 7,405 in two 30-minute runs
without and with them, the gain in menus, the battle interface and
overworld objects. Random presses from a Pokémon Center door don't reach
a contest hall or a Frontier battle in 30 minutes: those wanted sweeps
of their own (above), not more seeds.

**A published TAS doesn't sync on our mGBA.** TASVideos has two Emerald
runs made on BizHawk's mGBA core: movie 3287 (glitchless any%, BizHawk
1.11.6) and movie 6182 (glitchless living dex, BizHawk 2.9, 3,094,273
frames). Replayed by `mgba-dump --bk2` on mGBA 0.10.5, both desync
early, under mGBA's HLE BIOS and, with `assets/fuzz-tas-bios`, under
the official BIOS too, set up as BizHawk sets up a movie (idle loops not
skipped, its clock from 2010-01-01, the BIOS intro run): 6182 runs a few
frames behind by frame 8,800 and never gets its starter. Skipping the
intro or not, the idle loop and the clock changed nothing. What's left
is the emulator: on BizHawk 2.9's own mGBA (TASEmulators' fork at
645282a, `just mgba-dump-tas`), with the BIOS, its clock and no idle
skips, 6182 syncs to the end (2026-10-30): all eight badges and the
national dex by 2.9 million frames. Whether the fork syncs without the
BIOS wasn't tried. 3287 can't be helped: BizHawk 1.11.6 ran a far older
mGBA. Seeded with the 12 story saves and 30 of 6182's states, a run
gained in menus most (3,598 against 3,496 of 7,405).

## Kirby & the Amazing Mirror

`assets/kirby-fuzz` and its follow-ups, 2026-10-31 to 2026-11-18: the
fuzzer on a game with no pret. What every game shares is
`crates/fuzz/src/core.rs`; Kirby's states come from play and RAM pokes,
with three addresses from katam, the partial decomp whose RAM layout
matches this ROM.

**The denominator** is the static scan's 1,202 LZ77 blobs (`gbaa-assets
scan --curve`). 1,059 of them start at a katam symbol, and 681 of the
744 the first run missed have an aligned ROM pointer to them, so nearly
all are real data. Kirby keeps most of its sprites uncompressed, so this
counts backgrounds, tilesets and screens, not sprites.

**A room sweep does nearly all of it; random play is flat.** A door to
each of the 983 rooms reached 352 of the rooms' 355 graphics within 5
minutes; random play and pokes then added 19 blobs in 40 minutes, ending
at 458 (38.1%). What was missed sat behind a menu, a language setting or
the story: the sub-games' screens, the same text in the other languages
the US ROM carries (only one is ever shown), link screens, cutscenes.

**Screens through the game's own fade** (`assets/kirby-fuzz-screens`).
The game leaves a room for game over or the ending through one fade,
`sub_08020428(callback)`, which destroys every task, resets the heaps
and calls the callback; the sweep calls it with each screen's creator.
`gLanguage` isn't in RAM but a halfword constant in ROM (0x08D60A80),
so each language is a patched copy of the ROM. In six languages the
sweep took 458 to 1,044 (86.9%) in about three minutes of the run.

**Who loads the rest** (`assets/kirby-fuzz-last-misses`, read against
katam's symbols and the index tables in the ROM):

- 70 of the 76 blobs outside the tiled-background table are likely not
  data: each starts inside a katam symbol and no aligned ROM pointer
  leads to it. The ones from 0x08D6 to 0x08E9 repeat at the same offsets
  in six big symbols: one structure per language, read by the scan as
  LZ77 headers.
- The pause help's slots 29 to 31 in each language are indexed by
  abilities that don't exist; writing them into the ability once the
  pause menu is up reaches them.
- Main-menu columns, the sub-game menu, the link screen with
  `gUnk_02038580 == 1` and the 100% screen are each one state of a task
  whose state is a function pointer: the sweep finds the task in
  `gTasks` and sets its state. Poking the help ability before the pause,
  the link mode before the fade, or waiting two frames before setting
  the 100% state all missed in trial runs.

With those, 1,113 of 1,202 (92.6%, 2026-11-18). Of the 89 still missed,
70 are the scan's false positives above.

## What is generic

| | generic (core.rs, the scan) | Emerald only | Kirby only |
|---|---|---|---|
| coverage | instructions, ROM loads, provenance bitmaps of ROM bytes reaching palette, VRAM, OAM | | |
| corpus | kept states, tournament pick, shared corpus, random presses, logs | story seeds (pick weight) | |
| states | route presses; `core::call` to start a game's own function | crafted and mutated saves, story saves, a TAS's mGBA states | doors to rooms, abilities |
| sweeps | the worker's share of a list | species, trainers, maps, Pokédex, bag, contests, Frontier, PC, moves | rooms, abilities, screens through the fade, the pause help, languages by a patched ROM constant |
| screen / place | readers a game gives | `gMain.callback2` / map | `stateFn` / room |
| score | the static scan and its curve | pret's file list (`assets-coverage`) | |

Most of Emerald's reach came from its save editor and pret's names;
Kirby's came from three katam addresses. The generic part is the
engine; the reach comes from the game-specific sweeps, and a new game
needs its own few (a door, a level select, a menu index) found in RAM.

## Caveats

- `runtime::prov`'s tags aren't saved in a state, so after a state loads
  RAM bytes keep the tags of whatever ran before in that process. Loads
  straight from ROM (most of the blobs and ranges) are exact; a copy
  from a RAM buffer may credit the wrong ROM bytes now and then.
- An mGBA state doesn't carry the cartridge's save, so a TAS state's
  flash is whatever the worker booted last.
