# The mod benchmark (draft)

The finish line (`docs/factory.md`, Goal) is that a game can be modded by
editing its native lift. This measures it: the same model makes the same mod
twice, once from the lift alone and once from pret's C alone, and we compare.
The first checks cover 1, 5, 8 and A. June hasn't set the pass marks.

Three levels (june, 2026-12-28):

1. **Small edits**, ten of them. Are we ready to mod at all?
2. **Quality-of-life mods with some UI**, five of them. Can we make the mods
   people want?
3. **Two big projects**, which are what the lift is for: a team builder that
   replaces most of the menus, and native multiplayer with lobbies on a
   server that friends join. june judges these by playing them. They have no
   success rate.

Levels 1 and 2 are compared with pret's C as below.

## Level 1: small edits

The lift and C sizes are lines of the main function, counted 2026-12-28 at
d702112f1. The solver gets only the "What the player sees" text. Finding the
function is part of the task.

| | What the player sees | Main function | C | Lift |
|---|---|---|---:|---:|
| 1 | You can run indoors. Tiles that forbid running still do. | `IsRunningDisallowed` | 7 | 21 |
| 2 | A Pokémon is shiny 1 time in 512, not 1 in 8,192. | `IsShinyOtIdPersonality` | 8 | 13 |
| 3 | A Pokémon learning a move may forget an HM move. | `IsHMMove2` or its callers | 10 | 32 |
| 4 | Trainers pay half as much again, and the message says the new amount. | `Cmd_getmoneyreward` | 11 | 39 |
| 5 | Outside battle, poison stops at 1 HP and nothing faints from it. | `DoPoisonFieldEffect` | 35 | 69 |
| 6 | Buying Poké Balls gives one Premier Ball for every ten, not one in all. | `Task_ReturnToItemListAfterItemPurchase` | 15 | 34 |
| 7 | When a Repel runs out and the bag has a Repel, Super Repel or Max Repel, the weakest is used up in its place, with no message. | `UpdateRepelCounter` | 23 | 53 |
| 8 | Wild Pokémon are never more than 5 levels below the first in the party. An egg in front changes nothing. | `ChooseWildMonLevel` | 36 | 73 |
| 9 | Running from a wild battle always works. | `TryRunFromBattle` | 79 | 162 |
| 10 | A Pokémon at level 20 or above gains no Exp. until you have two badges. The others still get theirs. | `Cmd_getexp` | 275 | 797 |

1 to 5 and 9 change a rule. 6, 7, 8 and 10 add something the game doesn't do.

## Level 2: quality of life, with UI

All five exist in Emerald Rogue or pokeemerald-expansion, so we know they fit
the game. The solver isn't told that, and none of their code is copied.

| | What the player sees | Starts from |
|---|---|---|
| A | In a wild battle's menu, B moves the cursor to RUN and B again runs. In a double battle B still goes back to the first Pokémon. | `HandleInputChooseAction` |
| B | R in a wild battle's menu throws the last ball used. A small prompt shows the ball and how many are left, and is absent when it can't be thrown. | the same, and a new sprite |
| C | The move menu says whether the move is super effective, not very effective or has no effect on the target. | `HandleInputChooseMove`, `TypeCalc` |
| D | Each Pokémon's types show beside its HP box. | `CreateBattlerHealthboxSprites` |
| E | When a Repel runs out, a prompt offers another from the bag. | `UpdateRepelCounter`, and its script |

A picture check joins the hidden check: the new thing is on screen where it
should be, gone when it should be, and overlaps nothing.

## Level 3: what stands in the way

Not yet known to work from a lift, and each needs a small trial first:

- **New graphics.** No lift mod has added a sprite, tiles or a font of its
  own. B and D need this before the team builder does.
- **A new screen.** No lift mod has added a whole menu.
- **The network.** The native programs have no link cable or netplay.
  `docs/decisions.md` lets a mod use the network like any Rust program, but
  gives it no rollback, so multiplayer here is the game sending messages. The
  rooms and codes in `gbaa-server` may be reusable.

## Judging one try

Each mod has a hidden check with three parts:

- **It works.** A scripted run from a saved start reaches the case, and the
  variables it should change are read by pret's names.
- **Its edges hold.** The exceptions in the text, such as the egg in mod 8.
- **Nothing else moved.** A run that never meets the mod matches the unmodded
  game.

The same scripts read both builds. The lift runs natively. The C goes
through pret's compiler and gbaa's interpreter at exact timing. Before a
mod counts, a reference answer in each form must pass its check, and a
plausible wrong answer must fail it.

## Checking a finished attempt

Run from the repository root on Linux, with the names, ROM and story saves
used by `gbaa-play`, the built pret tree and toolchain, and the private
`mods` checkout. Build the tools once.

```
env CARGO_BUILD_JOBS=6 scripts/build-lock cargo build --release -p play -p codegen --bins
target/release/gbaa-play check-mod 1 lift path/to/cut
target/release/gbaa-play check-mod 1 c path/to/edited-pokeemerald
```

The lift command runs `gbaa-lift --replace` and builds a guest-layout
native program. For repeated checks, set `GBAA_BENCH_BASE` to the
unmodified generated crate from the original lift. The checker requires
the cut's ROM hash and original print to match, then applies the same
whole-function substitution directly to a copy. Both builds use a small
headless host for cartridge saves, keys and RAM edits. It reports RAM and
pixels at frame boundaries. The lift itself runs natively under a 3 GB cap.

The C command copies the tree without Git metadata, runs the default
agbcc build and removes the temporary tree. A unified diff in place of
the directory applies to a copy of the built tree. The checker runs the
result in gbaa's interpreter at exact timing, reusing play's saved starts
and expression evaluator. It takes field layouts from the names file and
rebinds globals and functions to the new ELF, including Thumb bits. A
missing symbol fails the check. Changes to struct layouts are outside
this format.

The private checkout holds the tasks, checks, answers and examples under
`mods/emerald/bench/`. Each check runs the stock control and the cases for that
mod. The control compares the sequence of pictures and the final position
with the same runner's unmodified game. The two runners have different
stock pictures. In the battle menu the baseline uses the D-pad and A.
The check compares the screens before moving, on RUN and after the menu
closes.

The command exits 1 on failure, with a line that starts `FAIL`, the mod,
the side and the failed step. Without that line, or with exit code 75, it
reached no verdict: the machine lacked memory or a file.
The most recent build, lift log and failure picture are under
`out/mod-bench/`. A second check started meanwhile waits for the first,
as they build in the same folders. To replay without building,
use `rom PATH.gba` (with its sibling ELF) or `native-bin PATH` (a binary
built by this checker) in place of the side and attempt.

## Comparing the unmodified lift

`gbaa compare-lift` lifts Emerald and runs every case. The factory's gate
runs it for a unit that can break one (`harness/README.md`, Checks). To
look into a failure, use `gbaa-play` itself on Emerald's lift (`gbaa
lift`). The first command builds the lift with the benchmark's host, and once more
with junk in its locals (`RAM` below), and runs every case.
The second reuses those programs for selected cases; without `--filled` it
compares no RAM. Lift again and rebuild
after a change to the lifter. A program whose host is from
another version of `gbaa-play` is refused before any case runs: build it
again with `--base`.

```
target/release/gbaa-play compare-lift --base out/lift-emerald
target/release/gbaa-play compare-lift --bin target/recompiled/release/gbaa-native-compare-emerald \
    --filled target/recompiled/release/gbaa-native-filled-emerald --look grass escape
target/release/gbaa-play compare-lift --game kirby-nightmare
```

`--game` takes another game of `crates/play/games.toml` that has a folder
of cases, and plays them on `out/lift-GAME` (`gbaa lift ROM out/lift-GAME
--name GAME`). `gbaa compare-lift`, and so the gate, plays Emerald's alone.

`gbaa-play evidence GAME` plays the same cases on the ROM alone and writes
down what each function does in them ([evidence.md](evidence.md)).

The reference runs the original cartridge in play's interpreter with
native timing and the ROM's spin list, as in the `--timing native --interp`
pass of `route-check --native`. Frame 1 is the first VBlank from reset.
Both machines receive the same save, keys and named RAM edits. The ROM
decides when an `until` ends and checks the route's `expect` conditions.
Each frame's picture is compared, and its sound sample for sample: what
the FIFOs gave at each pop and the PSG's samples, the same streams whose
count and hash `route-check --native` compares. So is all that the save chip
holds, byte for byte. The three results are apart: each has its own first
differing frame, and none hides another.
All of RAM is compared after each frame too (below).
So are the reads and writes that are for nobody: through a null pointer, past
the I/O registers or the cartridge's end, and stores to the cartridge. In each
256 bytes where the lift does one the ROM has to as well, at least a quarter as
often (`crates/play/src/bench/lost.rs`).
The comparison allows no frame drift, pixel or sample tolerance. A native
stop ends comparison for that case. The ROM finishes the script so the
destination can still be checked.

Each case is a file, `crates/play/cases/GAME/NAME.toml`. To add one,
add its file: the folder is read at every run, with no list to keep and
nothing to rebuild. The cases are public, so they hold keys, variable
names and conditions, never game code; a game with no names gives addresses
(`0x02005588:u16`), each with a comment. A case starts at one of the game's
named starts (`start`), on a new cartridge if that has no save. It runs the
shared steps in `before` in order, then its own `[[step]]`s. The shared
steps, if any, are in `_shared.toml` beside the cases. A step applies `set`
before the first frame of `keys`. A string value names a function or data
symbol. `chip` changes bytes of the save chip on both sides, by their place
in a `.sav`, as damage does: `chip = { "0x01010" = 0 }`.
With `until`, the step tests after each frame and waits up to `max`
additional frames (default 600) with no keys held.

A case that fails for a known reason says where, before its steps:

```
[known]
stop = { frame = 1036, function = "FldEff_TallGrass" }
cause = "One sentence on why."
```

`stop` is the frame the lift stops in and the function it stops in, or
the missing function it calls. The `STOP` line names that function first
when it is missing, and after `in` otherwise; one without a name goes by
its address, as printed there (`0x08034a89`). A case whose pictures differ
says `differs = N`, the first differing frame, in place of `stop`, or
beside it if the lift also stops later. What isn't marked must not happen:
with only `stop`, every picture before it must match.

A case whose sound differs says so in a table of its own, with or without
a `[known]`, as the two can have different causes:

```
[known_sound]
differs = 1007
how = "PSG 14 of 1088 samples, first 19: lift (48, 48), ROM (0, 0)"
frames = 1
cause = "One sentence on why."
```

`differs` is the first frame whose sound differs, `how` is what the case says
of it after `sound frame 1007:`, and `frames` is how many frames differ in all.
`[known_ram]` has the first frame with a byte of RAM that is wrong (`differs`)
and the cause. A case that fails
exactly as marked is reported as `KNOWN`. If it passes, or fails earlier,
later or in another way, it is an error until the mark is changed. A
differing save chip has no mark: it is always an error. A route error or a
time limit is never a known failure.

### RAM

A lost store shows in RAM where no picture ever does, so every byte of the
lift's is held against the ROM's after every frame, until a picture or the save
chip differs (`crates/play/src/bench/ram.rs`). Another sound doesn't end it. A
case's line says how many frames were not compared, and the end adds them up,
with the reads and writes where there is no memory; a sweep says the same. Left out are the stacks (from the
lowest address the ROM's run had one at to 0x03007FF0; the words above are
compared; and what a task opened of a `[[stack]]` in `mods/GAME/holes.toml`), video memory, whose pictures are compared, and the saves.
The case prints that range, and the end the largest: a ROM that uses `sp` for
something else for a moment would leave out most of IWRAM.

C copies bytes that it never set, and the lift leaves other things on its
stack than the ROM, so some bytes differ with nothing wrong. Two more runs tell
them from a fault: the lift built with junk in its functions' locals, and the
ROM in the interpreter with the same junk in what each `sub sp` opens. A byte
that the ROM sets, which junk then doesn't change, has to be the ROM's in the
lift, with junk and without; else the case fails, also where the byte is right
by chance. One that is junk in the ROM nobody set there. In the lift it may be
the same junk. If it is neither that nor the ROM's, and junk doesn't change it,
the case passes and the byte is listed as not proven: the lift sets a byte that
the ROM doesn't. Look at those. The list at the end names the store of each
that nobody set, where a `[[leftover]]` in `mods/GAME/leftovers.toml` has it.
Being on that list excuses nothing.

Two other lists in that file do. `[[register]]` (`start`, `end`, `why`) names
bytes that hold a register nobody set: what the ROM has there is left from
other code. There the lift may have its junk, and nothing but junk, in both
builds, where the ROM has the same with junk and without.

The other is for where a task goes on, a return address that the
game's switcher stores, which a lift can't have. `[[returns]]` says where such words
are (`start`, `end`, `why`) and the one word that the switcher written by hand
stores there (`lift`). Only that word is let pass, and only where the ROM has
the address of Thumb code in the cartridge. And a lift opens a function's whole
frame as it starts, so its stack can go lower than the ROM's did in that run.
What differs between the two, 256 bytes down at most, is let pass where the ROM
never stored anything; and, where it only cleared most of IWRAM at once as it
started, if the lift without junk has the ROM's byte there all the time. The
report counts the bytes that each of these let pass.

Reads and writes where there is no memory are counted on both sides, and the
counts may differ: a print reads a thing twice, or not at all, where nothing
else can tell. So the case fails only if the lift does more than four times as
many as the ROM. Fewer than that show in the printed line alone.

### Running them

The native programs are built once, then the cases run side by side, each
with its own hosts, interpreters and folder. `--jobs N` sets how many
run at once, and `--jobs 1` runs them one after another. The default is one
for each core, or fewer if the memory available less 3 GB can't hold them
all: each counts as 1,280 MB, of which each of its two hosts may take 512 MB at
most and no swap. If not even one fits, the command stops with an error before any
case; an explicit N is not held to the memory. Results are printed in the
order of the cases' names, whatever order they finish in, so the output is
the same for every N.

The last line counts the passing cases, the known failures (and how many of
those fail by their sound alone) and the total.
Unexpected results have a count of their own there, when there are any.
They are listed again just above it, and make the command return 1 after
all cases. It returns 75, no verdict, when memory or a save is missing.
`--score` prints only the last line. The command counts all differing
frames and reports the first three consecutive stretches per case under
`out/compare-lift/GAME/CASE/`. Each sheet shows the lift, ROM and changed pixels
in red. `side-N.png` shows the first differing frame N and `peak-K.png`
the largest difference in stretch K. For the first three stretches of differing sound it prints how many
samples of each stream differ, and the first one's values on both sides. A
case's result line also says in how many frames each stream was heard, as
two silent streams always match, and in how many the ROM wrote to its save
chip. `native.log` holds native diagnostics, `filled.log` those of the lift with junk.
`--look` adds `route.png` with the ROM at the end of each step.

`--coverage` prints, before the count, how much of the game the cases
check: the functions of the names map that ran on the ROM's side, out of
all of them, the same for each pret source file, and the 100 largest left.
A function is checked if some case ran it before the frame where that case
first differs or the lift stops. That says only that the pictures matched
while it ran, not that each of its branches did. With named cases it counts
those alone. The file table is where to look for a new case, but a case
can't reach link play from one machine's save, nor code the game no longer
uses.

### Every room of a game

`gbaa-play sweep` goes to each room of Kirby, and to each map of Emerald:
from a start of its own it does what a door does, waits for the fade, moves a
little, and compares with the cartridge throughout.

```
target/release/gbaa-play sweep --bin target/recompiled/release/gbaa-native-compare-kirby-nightmare
target/release/gbaa-play sweep --bin target/recompiled/release/gbaa-native-compare-kirby-nightmare --look 4-1 8-1-2
target/release/gbaa-play sweep --game emerald --look 0 24-7
target/release/gbaa-play sweep --game emerald $(seq 0 33)
```

Without `--bin` it builds the lift in `out/lift-GAME` first. A room of Kirby
is named by level, stage and room, all from 0, with the hubs as level 8; `4-1`
is a whole stage. A map of Emerald is named by group, number and pret's name,
as in `24-7-GraniteCave_1F`; `24-7` is enough, and `0` is the whole group of
towns and routes. The last line above is all the maps alone: without names
Emerald's sweep goes on to its items and battle animations (below). Each gets
a line: `same`, `different`, `stopped` (the native program gave up), or
`skipped` (the cartridge didn't get there either). The failures follow again
by cause, largest first, then the count. It returns 1 if a room differs or
stops. The pictures go to `out/compare-lift/GAME-sweep/ROOM/`: look at them,
as two sides that both show a wall are the same too.

All 333 rooms of Kirby take about 4 minutes with 24 at once. What the sweep
knows of the game (the table of rooms, what a door sets, the keys) is in
`crates/play/sweeps/GAME.toml`. Emerald's maps and where there is room to walk
on each come from the ROM, through the names map: the player stands for two
seconds near the map's first door, then walks up to three squares each open
way and back, with no wild Pokémon and no calls from trainers. Where a script
of the map's own has the controls after the two seconds (a greeting, a
question, a trainer), the map is loaded once more without the scripts that run
from frame to frame, and the player walks then. Each line says how many of the
open ways moved the player on the cartridge (a person or a current can be in
the way), and the end lists the maps where none did: seven unused ones with no
square to walk on. All 518 maps take about 11 minutes with 7 at once. Two are
skipped: the Union Room, which needs a link, and the Battle Pike's ordinary
room, which doesn't finish loading from this save. A failure worth keeping
becomes a case. The cases `weather`, `tilesets-outdoors` and
`tilesets-indoors` are Emerald's ordinary share: a map for each kind of
weather and of tileset animation.

### Every item of Emerald

After the maps, `gbaa-play sweep --game emerald` uses each item that has a
use, and then plays every battle animation (below). An item's use starts from
the same save as the others, and goes through its message and back to the bag,
the field or the next turn of the battle. By name the items alone are:

```
target/release/gbaa-play sweep --game emerald field plant battle
target/release/gbaa-play sweep --game emerald --look battle field-potion
```

A name is the use and the item: `field-potion`, `battle-potion`, and
`plant-oran-berry`, as any berry can be planted from the bag. Which items there
are, and which function uses each, comes from the ROM's `gItems`. A function
that `crates/play/sweeps/emerald.toml` doesn't list is an error, so no item is
left out unseen. That file says what each kind of item needs (a hurt Pokémon, a
stone's species, water to fish in) and what to press. For every item the
cartridge has to have used that item, and to have it gone from the bag unless
it is one that stays. The lines and the pictures are as above.

### Every battle animation

The same command then plays each animation in Emerald's four
tables (moves, general, status, special) in a battle of its own, every one
from the same save and the same turn. A move is put in the lead's first slot
and used; the others are played by the command the game's own scripts give. By
name the animations alone are:

```
target/release/gbaa-play sweep --game emerald move general status special
target/release/gbaa-play sweep --game emerald --look status move-surf
```

The lines and the pictures are as above (`out/compare-lift/emerald-sweep/`).
`crates/play/sweeps/emerald.toml` says how each is set up: the moves come from
the names map, and those that fail without something (a sleeping foe, an item
to recycle) get it there. All 405 took 25 minutes with 7 at once on a busy
machine. A new kind of thing to go through is one more
`[[each]]` in that file.

### The speed of two lifts

To compare the speed of two lifts, count instructions (`perf stat -e instructions:u`)
of each program on the input of one case, as this machine is shared. **A
run that hits its time limit gives no number**: two programs cut off at the
same moment have done different amounts of the case. Count only runs that
sent every frame: the same bytes out of both.

## Running it

- One model for both sides, three tries for each mod and side: 90 sessions.
- The solver works in a folder holding only its side, its build command and
  the task. It can build but doesn't see the check. No web, no other checkout.
- The lift and the C carry the same names and types, so the comparison is of
  the code's shape. A model may remember pret's C, which helps both sides and
  hides some of the gap.
- Record: passed or not, tokens, wall time, builds, and which part failed.

`gbaa-play bench` runs the sessions, a *series* at a time. Build the tools
as above and lift Emerald with the old lifter first, whose functions the
cuts are (`target/release/gbaa-lift ROM out/lift-today --name emerald
--holes mods/emerald/holes.toml`, under a memory cap: `just capped 16G …`).

```
target/release/gbaa-play bench run NAME --model MODEL --tokens N --minutes N
target/release/gbaa-play bench run NAME
target/release/gbaa-play bench table NAME
```

The first command begins the series NAME: every mod with a task, both
sides, three tries each, or what `--mods 1,5`, `--sides lift` and
`--tries N` say. The second goes on with a series that was stopped: tries
with a result aren't repeated, a session that was cut off starts again, and
one that had ended is only checked. The model, the limits and the source
are fixed when a series begins. `--mods`, `--sides` and `--tries` may change
later, to add tries. `--jobs N` runs N sessions at once, as far as memory
allows: one from the lift may take 12 GB and one from the C 4, and 3 stay
free. Two processes may also run
the same series, and never take the same try.

A session needs `CLAUDE_CODE_OAUTH_TOKEN` (from `claude setup-token`) or
`ANTHROPIC_API_KEY`. It is `claude -p` with its file tools and a shell.

**What a session sees.** It runs in a bubblewrap box that holds its folder
as `/work`, this machine's `/usr`, its side's toolchain, and nothing else of
the disk. The folder has:

- the source: the lifted crate, read-only since a mod is made of cuts, with
  the two crates of ours it runs on and a host that builds but can't play;
  or pret's tree without its history
- `README.md`: how to find a function, change it and build. There is one for
  each side, the same for every mod (`crates/play/src/bench/solver/`)
- `./build`, and `./cut FUNCTION` for the lift, which copies a function out
  of the crate to edit without the lifter
- `TASK.txt`, what the player sees

The box has no network but a proxy to the model's API, which refuses every
other host, and the web tools are off. The session's commands don't see the
API key. `crates/play/tests/solver_box.rs` plants secrets outside a box and
tries to read each from inside. `gbaa-play bench box DIR CMD...` runs a
command in the box of the folder DIR, to look around.

**Limits.** `--tokens` counts input, output and what is written to the
cache. Tokens read from the cache are recorded apart: they grow with the
number of turns and would drown the rest. `--minutes` is wall time without
the time a build waits for the machine's build slots. What a session has
made when it reaches a limit is still checked, and the result says which
limit it was.

**What is kept.** All of it is in `out/mod-bench/series/NAME/` and may hold
game code, so it never goes into git. `results/1-lift-2.toml` is mod 1's
second try from the lift, written once the check has a verdict:
passed or the failed step, tokens, seconds, builds and failed builds.
`tries/1-lift-2/` has the transcript, the mod and the check's log. A session
that couldn't run (no memory, a used up account) leaves no result and stops
the series.

**Without a model.** `--stand-in DIR` runs `DIR/run MOD SIDE TRY` in the box
in the model's place, to test the runner. It prints events as `claude -p
--output-format stream-json` does. The private checkout has one for mod 1,
whose odd tries pass and even tries fail: its README has the command.

Three mods on Metroid, the held-out game, show whether the lift is only good
on Emerald. Whoever designs lifter rules must not write or read those.

## Pass marks (proposed)

- The lift passes at least 80% as often as the C.
- Its passing tries use at most twice the tokens.
- No mod that the C passes every time is failed every time from the lift.

With 45 tries a side, a gap under about 20 points could be chance.

## Order of work

1. The runner with mods 1, 5 and 8, and mod A, end to end. This shows whether
   the checks work and gives a first reading at both levels.
2. One new sprite drawn by a lift mod, for B and D.
3. The rest of levels 1 and 2, then the counted sessions.
4. The Metroid three.
5. june picks which big project goes first.
