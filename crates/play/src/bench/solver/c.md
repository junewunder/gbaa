# Changing this game

`pokeemerald/` is the game's source in C.

- `src/` has the code, a file per part of the game, and `include/` its
  headers. `asm/` and `data/` hold what isn't C, such as scripts, and
  `src/data/` the tables.
- `./build` builds the whole game. It rebuilds only what changed, prints
  the compiler's errors and says at the end whether the game builds. Use it
  rather than `make`, which can't find its toolchain by itself.

## Find a function

Search `pokeemerald/src` for a word from what the game does: names are in
English, and say what a function or variable is for.

    grep -rn "Poison" pokeemerald/src --include=*.c | less

Follow the callers and the variables from there. Names starting `g` are
globals, `s` belong to one file, and constants are in `include/constants/`.

## Change it and build

Edit the files in place and run `./build`. The compiler is an old GCC: C89,
so declare variables at the start of a block. Warnings are errors.

`TASK.txt` says what to change.
