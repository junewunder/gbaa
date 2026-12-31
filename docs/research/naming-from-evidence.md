# Experiment: names from evidence, starting with what is certain

The code this page names is not on main: it is at the git tag `prototype-naming`.

Question: how do we get LLMs to give good names and types to functions,
globals and fields in a game with no decompilation? june's idea: start from
what can be known for certain (the text, once its encoding is worked out; BIOS
calls, hardware registers, library code) and work upward through the callers.
Earlier work: `naming-sample.md`, `naming-prior-work.md`.

The plan below was committed before anything was built or run. Results follow it.

## Plan (written 2026-12-31, before running)

**Games.** Scored: *Last Leaves* (github.com/chickendude/LastLeaves `66df730`,
C, August 2026, a battle RPG with a proportional font) and *Super Wings*
(github.com/mukunda-/superwings `2a5e58a`, C, a shooter with a story, a
compressed font). Both are human-written with almost no public attention. Built
outside the repo, stripped. Both store text as ASCII, so for the text test each
is also built with its characters and font shuffled into a secret order; the
functions are the same. Real-world check: Kirby: Nightmare in Dream Land.
Emerald isn't scored and Metroid: Zero Mission isn't read.

**Sample.** 40 game functions a game (all of them if fewer), a third each
small, middle and large by instructions, drawn with seed 20261231. Library
functions and `main` are left out.

**Arms**, each a fresh agent that sees only a text file: no title, no source, no paths.

| Arm | Sees |
|---|---|
| code | the function as `ir-lab` prints it, everything else unnamed |
| +anchors | also hardware registers, BIOS and library functions by name |
| +strings | also the decoded text each function reaches |
| +both | anchors and strings |
| second pass | both, with the first pass's names on callees and callers |
| whole program | one agent reads every function with both, and names functions, globals and fields together |
| +types | second pass, with field and global names |
| +runtime | second pass, with when each function ran and what it wrote |

A namer may say "unknown", gives its evidence, and says how sure it is.

**Judging.** Agents who see the true source with the name hidden, and the
candidate names shuffled, all in one spelling style, the human's among them.
Score 0 to 3 as in `naming-sample.md` (3: a reader would predict what it does
and why), and a separate mark for a misleading name. Two judges a function.
Abstaining counts 0 in means "over all functions" and is left out of means
"over names given".

**Bars.**

| | Bar |
|---|---|
| 1. Text | on the shuffled builds: 95% of characters and 90% of strings right in each game |
| 2. Anchors | 98% of rule-given names right; 10% of all functions named; half of game functions within one call of one |
| 3. Good names | best arm: 60% of sampled functions get a name scoring 2 or more; at most 10% of names given mislead |
| 4. Evidence helps | best arm beats code only by 0.5 points over all functions, 95% interval above 0, in both games |
| 5. Wrong names can be spotted | keeping only confident or agreed names halves the misleading rate and keeps 60% of the useful names |
| 6. Types and names help each other | 0.3 points in either direction |
| 7. No leak | fresh agents don't identify the game; names guessed without code average at most 0.3 |
| 8. The judge works | human names average 2.5; the two judges' weighted kappa is 0.6 |

What each kind of evidence adds is reported whatever it is. Code only, +both
and the whole-program arm are named twice, to see how far one run can be trusted.
A missed bar is reported, not moved.

## Verdict

**Names are good enough to use, and the reason isn't the one we expected.**
Given 40 neighbouring functions at once, Opus 5.6 names 78-97% of them
usefully with no evidence but the code, and few names mislead. The text, the
anchors, callers and types each add little on top. What does the work is
**seeing the neighbours**: the same model given one function at a time drops
by about a point out of 3.

june's idea holds in one form: when functions are read one at a time, working
upward (names on callees and callers) wins back most of the loss (+0.82). When
they are read together, the namer does that by itself.

On Kirby the names are worse than a careful decompilation's (2.0-2.4 against
2.6), and telling the namer the title is the one kind of evidence that
clearly helped there.

| Bar | Result | |
|---|---|---|
| 1. Text: 95% of characters, 90% of strings | Last Leaves 98.3%, 97.2%; Super Wings 100%, 100% | met, on the two games the decoder was written on |
| 2. Anchors: 98% right, 10% of functions, half within one call | all library and BIOS names right; 10.4% and 18.5% of functions; **34% in both** within one call | third part missed |
| 3. Best arm: 60% useful, 10% or fewer mislead | whole program: 100% and 92-95% useful, 0% and 3-5% mislead | met |
| 4. Evidence adds 0.5 over code only | whole program +0.15, +0.08 and +0.25, +0.19 (two runs a game) | **missed** |
| 5. Sureness or agreement halves misleading names, keeps 60% | all games together at `sure` 75: 3.7% to 1.8%, keeps 65%. Super Wings alone: 7.0% to 4.3% | **missed**: the cut was picked afterwards, and fails in the game with most wrong names |
| 6. Types and names help each other by 0.3 | true types to function names +0.02 and +0.12; function names to field and variable names +0.03 | **missed**, both directions |
| 7. No leak | neither scored game identified; no-code names average 0.21 and 0.05 | met |
| 8. Human names 2.5, kappa 0.6 | human **2.24 and 2.38**; kappa 0.98 and 0.94 | first half missed |

## What was run

The three games' functions print through `ir-lab` (`dump`). 155 agents, all
Opus 5.6 with fresh context. The two scored games are built `-O2` with automatic inlining off, as agbcc wouldn't
inline (decided before any naming). Scored: 39 functions a game of the 40
drawn (one a game had no source the extractor could find). Anchors alone, strings alone
and the namer's own types ran once, every other batch arm twice; the whole of each result is in
`out/naming/` (not tracked).

Added after the plan, so exploratory: each function alone, the namer's own
types fed back, the title told, the matching test, and Kirby's scoring.

## Function names

Mean judge score over all sampled functions, an abstention counting 0:

| Arm | Last Leaves | Super Wings |
|---|---|---|
| code only | 2.62, 2.67 | 2.33, 2.32 |
| + anchors | 2.54 | 2.27 |
| + strings | 2.59 | 2.35 |
| + both | 2.63, 2.63 | 2.22, 2.32 |
| second pass (names on callees and callers) | 2.71, 2.73 | 2.37, 2.38 |
| second pass + true types, fields, globals | 2.76, 2.71 | 2.45, 2.53 |
| second pass + the namer's own types | 2.71 | 2.46 |
| second pass + what it did when run | 2.73, 2.73 | 2.45, 2.49 |
| whole program at once | **2.79, 2.72** | **2.58, 2.51** |
| the authors' names | 2.24 | 2.38 |
| guessed from an address, no code | 0.21 | 0.05 |

Only Super Wings' whole-program run 1 is clear of code only
(+0.25, 95% interval +0.05 to +0.48). The two runs of one arm differ by up to
0.1, as much as most differences between arms.

Why evidence added little: it is thin on the ground. Of the 40 sampled
functions, strings changed what 3 and 2 of the namers' entries showed, and
anchors 16 and 14. And there was little room left above code only.

**One function at a time** (20 functions, 10 a game, judged again together):

| | Mean | Useful | Misleading |
|---|---|---|---|
| alone, code only | 1.45 | 50% | 19% |
| alone, names on callees and callers | 2.27 | 75% | 11% |
| 40 together, code only | 2.60 | 90% | 5% |
| whole program | 2.60 | 95% | 0% |

The gap between alone and together is 1.15 (interval 0.60 to 1.70). In Kirby
it is 1.96 against 1.12 on 12 functions. This is likely much of why
`naming-sample.md` found 0 of 60 names useful: it asked Sonnet about one
function a call. The model changed too, and I didn't separate the two.

Token F1 against the authors' names is 0.38-0.45 and 0.28-0.37. It doesn't track the
judge: `queue_action` for `queue_add_action` is right and scores 0.8,
`type_next_character` for `text_print_character` is right and scores 0.33.

### Examples

| Author's name | Namer's | Judged |
|---|---|---|
| `plane_read_data` | `unpack_player_state` | better than the author's |
| `text_print_character` | `type_next_character` | good |
| `select_enemy_attacks` | `queue_enemy_actions` | good |
| `enemies_update` | `update_actors` | right but vague |
| `level_patch` | `draw_background_map` | right but vague |
| `level_end` (stores 3 in a variable) | `unknown` in most runs | rightly abstained; told when it ran, a namer said `start_game_over`, which misleads |
| `textDrawNumber` | `draw_hex_number` | misleads: the digits are BCD. Wrong in 10 runs of 12, `sure` 77-85 |
| `powerupDraw` | `draw_bullet` | misleads |
| `levelSwitchMode` | `set_scroll_mode` | misleads |

**The wrong names repeat.** All 32 misleading names in Super Wings' batch runs sit on
eight functions, and two of those hold 20. Two runs of one model make the same
mistake, so agreement between them doesn't catch it (7.0% to 7.1% at half
the words shared). Sureness does better, but costs half the names at a cut
that halves the errors there.

## Variables and fields

66 variables and record fields (34 and 32), record layouts given, all names
hidden, two runs of each. Mean 2.62 with functions unnamed, 2.65 with an earlier
namer's function names, 2.70 with the authors'. The authors' own field names
score 2.31. 92-95% are useful, 2-3% mislead.

The layouts are the authors'. From scratch, one whole-program run's records
and globals, given back to `ir-lab`, cut the lines with a raw access from 308
to 134 in Last Leaves (true types: 92) and from 1,108 to 923 in Super Wings
(true types: 1,045). I didn't judge those records against the true ones.

## Text

How: score every 8x8 tile run (raw or LZ77) for looking like letters, have an
agent read the best sheets as an image, then try all 256 distances between
byte and tile and count dictionary words. The right distance stands far out:
209 against 3 for the next, and 375 against 14.

- Both scored games keep text as bytes; each was rebuilt with its letters in a
  secret order. The misses: `(` read as `[`, and one string that is
  neither pointed at nor in a dictionary. False finds: 1 of 62 and 5 of 27.
- **Kirby broke it.** The method above gave noise. Its text is screens of tile numbers,
  two bytes a letter, LZ77-compressed, in an order with F out of place.
  Searching for words as distances between letters, in the order read off the
  font sheet, found it (`relsearch.py`), and `screens.py` then read the 15
  screens cleanly. I looked at all of them; there is no source to
  score against. I chose that second route by hand.
- That is all the text found, and **3 of 5,065 functions reach it**. The rest
  of Kirby's words look to be pictures. In the scored games 4 of 60 and 16 of 186
  functions reach text. Text is certain, but it names few functions directly.
- Fails or untested: letters of varying width packed as pixels, other
  compressions (Huffman, a game's own), dictionaries or pairs in one byte,
  Japanese, and text drawn from uncompressed screens. Following the drawing
  code from bytes to tiles wasn't tried. The finder timed out on Emerald
  and Minish Cap.

## Anchors

Rules named 7 of 67 and 42 of 227 printed functions, with no library or
BIOS name wrong. One hardware-register name (`set_REG_BG0CNT`) is true but useless.
The signatures came from the very archives linked in, so a real game does
worse: in Kirby, matching against five decompilations names 66 of
5,131 (1.3%), 3% of the rest touch hardware or call one, and 13% are within one
more call. Bottom-up from anchors alone would not get far in Kirby.

## Kirby: Nightmare in Dream Land

The brief said no decompilation exists. One does: `github.com/overjt/knidl`
(`628f4d46`, begun August 2026), all C, matching, made by agents. Its rule is
june's: a name needs evidence written beside it. Of 28,508 renames, 5,279 are functions,
and the evidence cited is mostly the code (4,321), then the
caller or table that fixes the role (2,556), a slot in a table (1,314), a picture of what it
draws (432) and other decompilations (196). So its names are a
reference, but not the authors'.

Four random stretches of 40 neighbours, 10 of each judged against its C:

| | Mean, two runs | Useful | Misleading |
|---|---|---|---|
| code only | 2.04, 2.19 | 78%, 82% | 6%, 0% |
| + library names and calling lines | 2.09, 2.09 | 78%, 82% | 3%, 3% |
| + the title | **2.27, 2.39** | 82%, 85% | 5%, 5% |
| `knidl`'s names | 2.62 | 92% | 0% |

The title is worth +0.24 (interval 0.07 to 0.41), nearly all of it in one
stretch: the namer recognised King Dedede from his moves, and
`start_hit_shake` became `start_dedede_hit_shake`. Another boss it said only
`boss`, as told to. `knidl` knew which boss from the graphics.

An agent shown that stretch with no title named the game (88% sure) from the
boss's moves, and said it remembers no decompilation of it. No-code names
average 0.05. So this is knowledge of the game, not of the source,
but it can't be ruled out for sure.

## How far to trust this

- **The judges are the namers' model.** Kappa of 0.83 and up says they repeat each
  other, not that they're right. They put the model's names above the
  authors' in Last Leaves by 0.4, which may be taste. Compare arms with each
  other; don't read it as "better than human".
- A check without opinion: a reader given one arm's names and the unnamed
  code matched 37 of 37, 38 of 38 and 39 of 39 (code only, whole program, author) in Super
  Wings, and 36 of 36, 35 of 38, 37 of 39 and 37 of 39 (code only, callers, title, `knidl`) in Kirby. So the names tell
  functions apart. It is too easy to rank them.
- The scored games are small (60 and 186 functions of their own), modern C and one compiler.
  40 functions are most of Last Leaves, but 1% of Kirby.
- In the second pass a namer sees the first pass's names, for the same
  functions too, in their neighbours' code. It isn't an independent run.
- All 579 of the agents' tool calls were checked: no namer or judge opened
  anything outside its folder.

## Recommended method

1. Library, BIOS and hardware names by rule. Free, and never wrong here.
2. Tell the namer the title. Batch by address, 40 neighbours at a time, with the
   lines that call each. Keep `unknown`, and ask for evidence and sureness.
3. Keep names at `sure` 75 and up as names, and the rest as comments. 60 looks like the better
   cut in Kirby, where namers were less sure.
4. Spend what's saved on pictures: what a function draws was the
   evidence `knidl` had and these namers didn't. Not tested here.
5. Don't pay for a second identical run. Its mistakes are the same.

Cost: 50,000 to 70,000 tokens a batch of 40, about 1,500 a function, half of
it the agent's fixed overhead. One function a call costs 31,000 and
is worse. A game of Kirby's size is about 130 batches, 8 million tokens a pass (estimated).

**Not tested:** pictures as evidence; runtime evidence on Kirby (the recorder
managed 400 frames in 50 seconds, short of any boss); other models as namer or judge; bigger
batches on a big game; a person judging; whether these names speed up
a later reader, which is what they're for.

## Tools

`scripts/naming/`, each with its use at the top: `fonts.py`, `decode.py`,
`relsearch.py`, `screens.py` (text); `anchors.py`; `evidence.py`, `layout.py`, `windows.py`
(what a namer reads); `HOW-*.md` (the prompts); `judge_*.py`, `score*.py`, `spot.py`, `match.py`.
`ir-lab dump` prints every function, `ir-lab trace` records a run. The two games' own
edits: Super Wings needed a new build script, its script compiler in
Python, and current names for its sound library.
