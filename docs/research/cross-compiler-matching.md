# Recognising Emerald's functions across a compiler change

2026-10-28, quack, unit "Match Emerald functions across agbcc and modern
GCC" (mod/cross-compiler-match). A follow-up to a first try, where
matching bytes found 74% of an agbcc-built hack's sampled game
functions but 1 of 1,332 in Emerald Rogue and Emerald Imperium, which are
pokeemerald-expansion built with modern GCC. The question: can gbaa
recognise a function after a compiler change, and how often is it wrong?
The matcher is `crates/xmatch` (`just xmatch`); its module docs say how
it works. The modes that scored it below (`score`, `sweep`, `matrix`,
`judge`) are deleted, and are at the tag `before-new-lifter-2026-12-31`.

The test: pokeemerald `731ad5bf` built twice from the same source, with
agbcc (A: byte-identical to Emerald) and with GCC 15.2 (`make modern`, B).
Every B function is matched to an A function or to none without looking
at a name, then scored against both builds' symbols (the modern build's
source map: `pret-names.md`).

## What it shows

- **Precision 97.1%, recall 70.5%.** Of the 12,288 B functions that have a
  counterpart in A, 8,658 are named right. 8,916 pairs are judged (5 more
  pair two unnamed pieces of data) and 258 aren't right by the symbols.
  180 of those are partial (below), leaving 78 plain wrong, so 99.1% of
  pairs name the function or the code inlined into it.
- **Spreading through the call graph does most of the work.** IR
  fingerprints alone find 19.0% at 98.1% precision, held to the strict
  bar that suits them (28.3% at 96.5% at the looser one spreading uses).
  Adding matched callees, callers and RAM variables as tokens, round after
  round, takes that to 65.6% at 97.2%. A BinDiff-style neighbourhood step adds
  4.3 points at 0.5 points of precision, and pruning pairs whose
  neighbours disagree buys most of that back.
- **Byte anchors add little here:** 65 unique byte-identical functions,
  all right: hand-written assembly, which no compiler touches (on Rogue
  they are m4a's and the GameCube multiboot's). A fingerprint finds most
  of them anyway.
- **Big functions match best:** 84% recall at 98.4% precision over 100
  instructions, 69.5% at 96.5% for 16 to 100, and 63% at 98.0% under 16.
  The small ones that match do so mostly through their callers.
- **Inlining shows, but doesn't break it.** 758 of the right pairs differ
  in size by half or more. 2,870 of A's 15,158 functions have no
  counterpart in B (inlined, merged or not discovered). "No match" is the
  right answer for those, and the partial pairs are where the matcher
  landed on one anyway.
- **On Emerald Rogue, Emerald's names are 94.5% right at 59.1% recall,**
  scored against a build of Rogue's source with symbols (below). That
  build, used as the reference itself, names 91% of june's Rogue ROM.

## The fingerprint

Built from codegen's IR after const-prop, not from the printed Rust, and
only from what should survive a new compiler:
- hardware addresses named, and loads and stores at a constant hardware
  address with their width;
- BIOS calls;
- ROM data pointed at, by the hash of its first bytes up to 16 or the
  first 0xFF (a Pokémon string's end), with words that look like
  pointers reduced to their region, because data moves with the code;
- constants of 16 or more that aren't addresses;
- loads and stores by width and the region their address is based in
  (EWRAM, IWRAM, hardware, ROM, stack);
- calls through a register, and the number of callees, bucketed.

Registers, stack offsets of spills, instruction order and branch shape are
left out. Two fingerprints are compared by the cosine of their
IDF-weighted token counts, times the size ratio to the power 0.25.

**Truth.** A B function's counterpart is the A function of the same name,
by file where a name is on more than one function. A pair is *partial*
when B's name is A's with a GCC suffix (`MPlayOpen.part.0` for
`MPlayOpen`; whole clones such as `.constprop.0` count here too, which
deflates precision slightly), or when A's function has no counterpart in B and is called
by the B function's counterpart: its body was inlined into it
(`HideBg <- HideBgInternal`). Partial pairs count as wrong in the
precision column. Pairs where neither side has a name (discovery took the
same data for code, 5 pairs) are left out.

## What the scores say

- **Call-graph agreement is a usable confidence score.** Pairs whose
  matched neighbours all match the partner's neighbours are 98.0% right
  (7,219 pairs, 58% recall); pairs with some disagreeing neighbours 93.6%,
  with only disagreeing ones 81.1%. A reader could be shown only the
  "agree only" names.
- **The bars trade recall, not much precision.** Every setting the
  sweep tried lies between 95.9% and 98.2% precision. The bars
  were picked on this same pair of builds, with no held-out pair, so the
  numbers are a little optimistic for other ROMs.
- **The wrong pairs are mostly siblings:** functions written side by
  side from the same parts (`EraseMoveSelectArrow <- DrawMoveSelectArrow`,
  `MoveSelectionDestroyCursorAt <- MoveSelectionCreateCursorAt`,
  `GetBoxMonData3 <- GetBoxMonData2`, `StringCopy_PlayerName <-
  CopyAndTranslatePlayerName`), where the right partner was inlined away or
  matched elsewhere. A sibling's name is close to right for a reader; it is
  still counted wrong.

## Emerald Rogue

Emerald's map names 6,412 of Rogue's 13,366 functions (48%) and 7,583 of
Imperium's 13,765 (55%); the modern pokeemerald build, from the same
source, gets 72%. Rogue's expansion code is further from vanilla, as
expected. Read by hand against pokeemerald's C, about 1 in 10 names
looked at closely was wrong (`SpriteCB_DigitalDisplay_Stop`, the slot
machine's, on a Rogue intro sprite), and the boot path to the title
read right.

## Rogue with symbols

june asked for Rogue's real precision (unit "Score Rogue's names against a
symbol build of Rogue", mod/rogue-symbols). `just fetch-rogue` builds
Rogue's source at EX v2.2.1 and `just rogue-names` makes its source map,
every function named, with DWARF. june's ROM says "EX v2.2.1a" (decoded
from its text), and no pushed commit has both: "v2.2.1a" is only on the
vanilla branch (`5ccb74cf`, a fix for berries not being plantable), so
the release was most likely built from an unpushed merge. The build is
not byte-identical to june's ROM.

Emerald's names, scored against the build: **94.5% precision at 59.1%
recall** (recall out of the 10,232 Rogue functions whose name Emerald
also has; 3,130 are Rogue's own, which no Emerald name can be right
for). So the 97.1% of the same-source test drops to 94.5% where the code
has drifted from vanilla.

With the build as the reference instead, **12,188 of the ROM's 13,366
functions are named (91%)**, 10,753 of them byte-identical and unique on
both sides. The slot-machine name the Emerald map gave is
`SpriteCallback_DizzyWalking` in `expansion_intro.o`: a Rogue intro
sprite, as the code suggested. Where both maps name a function (6,396),
they agree on 94.5%, which is what Emerald's 94.5% precision predicts if
the build's names are close to all right. There's no truth for june's
ROM itself, so that's the evidence.

## Other games

The same matcher with Emerald as the reference, on games that share no
source with it (`just xmatch name`, 2026-10-28):

- **Library names carry over; game names don't.** On the unrelated games
  (both Kirbys, Minish Cap, Metroid, WarioWare) the game names are almost
  all false (`MetatileBehavior_IsPacifidlogHorizontalLogRight` in Kirby),
  save a few pieces of Nintendo's sample code every game has
  (`IntrMain`, `ReadKeys`, `LZDecompressVram`). The bars tuned on
  same-source builds are too loose for a ROM that shares no source: 30 to
  75 confident wrong names a game.
- **FireRed, a different game on Emerald's engine:** 69% of its functions
  named, 81.3% right by pret's names, 84.5% recall of the 7,659 FireRed
  functions whose name Emerald also has. That 81.3% is a floor: most of
  the "wrong" pairs it lists are byte-identical code the two decomps name
  differently (`ChatEntryRoutine_Join <- Chat_Join`).
- So names come from a reference that shares the code: a decomp of the
  same game, an earlier game on its engine, or the libraries. The other
  games here need references of their own.

## Library names

What june wants from a reference in an unrelated game is its libraries,
not its game code (unit "Name only library functions in games unlike the
reference", mod/library-names). `--library` cuts the reference to the
functions in the library objects `crates/xmatch/libraries.toml` lists, so
nothing but a library name can come out. A game function that calls the
same helpers can still look like one, so library mode raises the
spreading bar to 0.6 with a 0.15 margin and leaves out the neighbourhood
step (`Config::library`, chosen by a sweep on the two
modern-compiler pairs). Scored where there's truth, Emerald's libraries
are 100% right on FireRed (agbcc, the same SDK; 98.4% recall), and
97.3% to 97.8% strict, 100% counting partial pairs, on the two GCC 15.2
builds (65% to 66% recall). The partial pairs are a library function the new compiler
inlined into its wrapper (`FadeOutBGM <- m4aMPlayFadeOut`).

## Other decomps

june's ROMs of Minish Cap, Metroid: Zero Mission and Kirby & the Amazing
Mirror are the versions their decomps rebuild, so `just fetch-decomps`
builds each byte-identical and `just decomp-names` makes their source
maps (unit "Bring in other GBA decomps as library references",
mod/decomp-references). katam's real names are mostly its libraries; the
rest are placeholders (`sub_08001234`, `unk_…`, `nullsub_…`), which
`xmatch name` never writes and truth ignores. A matrix run
scored every reference's libraries on every other game with symbols.

Between games the strict figure undercounts. Most "wrong" pairs are the
same code under the two decomps' names: mzm's `SramWrite`/`SramCheck`
for katam's `WriteSram`/`VerifySram`, `MultiBootStartParent` for
`MultiBootStartMaster`, `MPlayStop` for `m4aMPlayStop` (byte-identical).
Others are identical code in two libraries: flash's and SRAM's read and
verify loops are the same bytes, so Emerald's `ReadFlash_Core` names
Kirby's `ReadSram_Core`. The real errors are a few game functions
spreading takes for a library one (`Gibdo <- __negsf2`,
`MiscManager_Type4 <- MultiBootStartProbe`). Turning spreading off
removes those and costs 10 to 35 points of recall, so
it stays on.

For the two games with no decomp, all five references at once
(`xmatch name --library` keeps each function's strongest claim:
byte-identical first, then score) name 80 library functions in Kirby:
Nightmare in Dream Land, 61 of them from Kirby & the Amazing Mirror
(HAL's same libraries), and 45 in WarioWare. Kirby AM's game names
barely reach Nightmare (3 beyond the libraries: `GetInput`,
`LogoInitGraphics`, `LogoClearGraphics`).

## Data-flow n-grams (tried, dropped)

Unit "Match library versions that differ a little (BSim-style)"
(mod/fuzzy-library-match) tried BSim's idea: tokens over the IR's data
flow, so a library function with a line changed still shares most of
them. Each computing op in a block (arithmetic and logic, shifts,
multiplies, sign extension, select, loads and stores by width) gave two
`Tok::Flow` tokens: its kind with its inputs' kinds (depth 1), and its
kind with its inputs' depth-1 hashes (depth 2). A kind was the op with
its operator, shift type or width; constants were only "under 16" or
not, register reads only "a register"; inputs sorted, flags, register
writes and timing left out. They entered the cosine weighted by a factor
W of their IDF weight.

Measured with that matrix over the five references and the
Rogue build, with no held-out pair. The gate was that total recall rises
and no cell loses more than a point of strict precision. No weight
passed: from W = 0.1 to 1 the worst cell lost 3.6 to 20 points of
strict precision, and "scoring only" (flow tokens kept out of the
candidate index) 2.3. The best, W = 0.2, raised total recall from 78.35%
to 79.82%. The gain is real where a compiler changed: the Rogue build as
reference names 13 points more of Kirby AM, 7 more of Minish Cap and 5
more of FireRed. But the Pokémon references gain a few pairs on Minish
Cap, Metroid and Kirby AM and lose 1.2 to 3.6 points of strict precision
there (a wrong pair is 2 to 3 points of a 36- to 60-function cell).
Flow tokens are many per function and common across functions, so even
at a fifth of their IDF weight they pull library-shaped game code
towards library functions. So xmatch is as before. A next try might
count flow tokens only at depth 2 or only in functions of 20
instructions or more, or use them as a tie-break between candidates the
other tokens already score within the margin, rather than in the cosine.

## A model as judge

Unit "Trial Opus as judge for unmatched library functions"
(mod/opus-library-judge): for the library functions `xmatch name --library`
leaves unnamed, show a model the function's print (the readable one then,
the play build's since the readable printer was deleted) and the three
nearest reference library functions, named, and ask which one it is, or none.
Each of the six ROMs with
symbols was named in turn from the other five's libraries.

**Which unnamed functions look like library code.** The nearest
reference function's own-token similarity doesn't tell: at every bar from
0.3 to 0.9 about 1% of the unnamed functions over it carry a name a
reference library has. Where they sit does. Libraries link as runs of
objects, so a function within `--gap` functions, by address, of a named
library function on both sides is in one. At gap 16 that leaves 174
functions across the six ROMs, 123 of them with a name some reference
library has (of the 132 such names xmatch leaves unnamed).

**The trial**, 2026-10-29: 170 functions, Opus 5.5 at its default effort,
$16.99 list cost. 106 named, 85 right: 80.2% precision, 69.1% recall.

- **Where the true name is shown, the judge picks it: 85 of 85.** Every
  wrong pick is a function whose own name wasn't among the three. The
  limit is the candidates, not the judge: 38 of the 123 answerable
  functions never had their name shown. Showing more candidates, or
  choosing them by call graph as well as tokens, is where recall is.
- **Of the 21 wrong picks, 7 are the same code** under another decomp's
  name (`SoundBias200` for `SoundBiasSet`, `__gedf2` for `__gtdf2`), and
  more are the same function by another name with a line changed
  (`MPlayFadeOut` for `m4aMPlayFadeOut`, `MPlayContinue`) or GCC's split
  body (`SiiRtcGetStatus.part.0`). The real errors are siblings: flash
  for SRAM or EEPROM (`ReadFlash` for `ReadSram`), one rfu callback for
  another, `ply_xwait` for `ply_xcmd_0C`. Counting the same-code picks
  right, precision is 86.8%.
- **It says "none" when it should** 38 times of 47; 26 times it says
  "none" to a function a reference has, always one whose name wasn't
  shown.
- **The gain**: 85 library names xmatch didn't give, 61 of them on the
  Rogue build, for about 10 cents a call.

## What this means for naming

- **Names for the hacks come almost free.** Half of Rogue and Imperium
  can be named from Emerald's map, at roughly the precision measured here
  where the code is vanilla's. These are the anchors the naming loop
  lacked: callees with names (`naming-sample.md`, round 1 doubles F1 on
  functions whose callees are named).
- **RAM variables come with it.** Spreading maps RAM addresses between
  the builds (gMain, gTasks, the save block pointers) as a side effect.
  Naming the hack's data from those mappings is a small next step, not
  done here.
- **Agreement can gate what a reader sees.** Showing only pairs whose
  neighbours agree gives 98.0% at 58% recall. A "matched from Emerald"
  label on the rest would let a reader weigh them.

## Not done here

- Checkpoints past the title. Those need the route's button presses, and
  `gbaa-interp` takes none.
- Many-to-one matching. A function inlined into several callers is left
  unmatched ("no match"), not matched to each of them. The partial count
  shows how often a pair lands on inlined code instead.
- Strings decoded into tokens, and data names transferred.
