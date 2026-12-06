# Naming a sample of Emerald, scored against pret

The mod view's naming loop, run once on a capped sample (2026-10-27,
main `f7ca3a6`): 300 Emerald functions, three rounds and three leak
controls. An agent (`claude -p`, Sonnet 5.5, no tools, run from an empty
folder) named each function from its readable print with every pret name
hidden, and the answers were scored against pret by subtoken F1. The
naming tools were retired with the mod view's naming loop, so this page is
the only record of what the sample showed.

The sample (seed 20261027): 100 functions per size class (under 16
instructions, 16-100, over 100), 30 whole subtrees of 3 to 12 functions
holding 130 of them, the rest at random. libgcc, m4a and the SDK's
libraries were named in every print, as a library matcher would name them
in any game.

## What it shows

- **The code is read, not remembered.** Round 0 scores F1 0.155, inside
  REBENCH's leak-free 0.1-0.4. With only "Pokémon Emerald (U), function at
  ADDR, N instructions" (the no-code control) it scores 0.076, half that.
  So memory of pokeemerald gives little from an address, and Emerald's
  score is close to what an unnamed game would get.
- **Recognition is rare but real:** 2 of 10 trials of three prints named a
  gen-3 Pokémon game, from `gMain`'s address and the `gSprites` and
  `gTasks` strides. The leak goes through data addresses and struct
  strides, not the code.
- **The FireRed control finds no remembering.** 30 FireRed functions whose
  code is an Emerald function's under another pret name (pokefirered at
  `ce6406d`), asked with Emerald's prompt: none was answered with either
  game's name, and F1 against the two names is the same.
- **Bottom-up passes names upward.** Round 1 (callees named) lifts F1 from
  0.155 to 0.222 overall, and doubles it on the subtree functions (0.147
  to 0.292). Round 2 (callers too) adds little. Exact match stays low
  (under 4%), as pret's own decomps share only 28-53% of names.
- **Mid-sized functions name best.** Small ones are mostly thunks and
  setters whose meaning is in a callee or datum we don't name; large ones
  lose the main purpose in machine detail.
- **Cheaper models.** Sonnet at low effort keeps the round-1 score (0.214)
  for 70% of the cost. Haiku at low effort doesn't read the code: its
  round 0 is the no-code control's score, and bottom-up adds almost
  nothing.
- **Cost:** about 11,500 tokens in and 250 out per call (the large class
  is most of the input), about $14 a round at list price for Sonnet's
  default effort.

## Judged by hand: the names don't say what a function is for

A blind judge (an Opus subagent) rated 30 functions, each shown as pret's
C source with its name hidden beside three shuffled names: pret's, and
round 1's from Sonnet low and Haiku low. On a 0-3 scale (3: a reader would
predict what it does and why), pret's averaged 2.8; neither model's reached
1, and none of their 60 names earned a 3. Sonnet's names describe the
machine code (`CallWithArg4ReturnU8` for `PlayerHasBerries`), and 8 of 30
mislead. The meaning isn't in what the prompt shows: `PlayerHasBerries`
is `return IsBagPocketNonEmpty(POCKET_BERRIES)`, which with its callee
unnamed prints as a call with the argument 4. Bottom-up doesn't help when
the leaves are named by their mechanics too.

## An agent with tools remembers instead

An Opus agent with tools (the prints, the charset, the ROM, headless runs
with Lua breakpoints, argument logs and screenshots; no pret files, no
web) named 30 sampled functions that run on the new-game route in 9
minutes. 18 of 30 names are pret's exactly, idiosyncratic ones included
(`CreatePokeballSpriteToReleaseMon`), and the rest use pret's coinages.
Text and screens tell it the game, and then it recalls the decomp; its
evidence is plausible but can't show it reasoned rather than recalled. So
**Emerald can't measure a tool-using agent**: the one-shot rounds stay
honest only because the bare prints hide the game. What decided its
names, by its own notes: hardware registers for engine code, the frame a
function first runs set against screenshots for scene code, and decoded
text.
