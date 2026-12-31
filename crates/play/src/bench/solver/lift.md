# Changing this game

`lift/` is the game as a Rust program, translated from its machine code.

- `lift/src/` has the code, a file per part of the game (a long one is split:
  `name_1.rs`, `name_2.rs`). `main.rs` starts with the machine and the types
  of the game's data, and declares the globals.
- `lib/` is the library the program runs on.
- Both are read-only. You change a function by cutting it: `./cut` copies
  it to `mod/src/`, where you edit it, and `./build` puts it in the place of
  the original.

## Find a function

Functions, globals, fields and most variables have names in English that
say what they are for. Search for a word from what the game does:

    grep -rn "Poison" lift/src | less

Each function is defined once, on a line starting `pub fn Name(`:

    grep -rn "pub fn DoSomething(" lift/src

The line above it, `pub fn x_<address>`, is the same function for calls
through a pointer. A comment such as `// src/item.c:120` says where the code
stood in the original source. Constants are mostly plain numbers here:
compare how other functions use the same field or call.

## Read it

- `g` is the whole game. `g.ram.gName` is a global, and
  `g.ram.gName.field()` or `g.ram.gName.field` one of its fields.
- A pointer is a `u32` or a `Ref<T>`. `g.get(p.field())` reads through one
  and `g.set(p.field(), value)` writes. `ld8`, `ld16`, `ld32`, `st8`, `st16`
  and `st32` read and write plain addresses.
- Every value is a `u32`. `x as u8 as u32` keeps its low 8 bits, and
  arithmetic that may wrap is written `wrapping_add` and so on.
- `r0` to `r12` are variables with no better name. `r13` is the stack
  pointer: pass your own on to every function you call. An address below it
  is the function's own memory.
- A function that returns a `Result` needs `?` after the call.

## Cut it

    ./cut DoSomething

writes `mod/src/DoSomething.rs`, whose first lines explain what must stay as
it is: the name, the parameters and the return type. Name several to cut
several. Cutting one again leaves your edits alone. You can add functions
and constants of your own to a cut file, and call any function of the game by
its name. Leave `mod/orig/` and `mod/replace.toml` alone, and to undo a cut,
copy its file back from `mod/orig/`.

## Build

`./build` builds the whole game with your cuts, which takes a minute or
more. It prints the compiler's errors and says at the end whether the game
builds. The errors name a file in `.built/crate/src/`, a copy of `lift/src/`
with your cuts in it: fix them in `mod/src/`.

`TASK.txt` says what to change.
