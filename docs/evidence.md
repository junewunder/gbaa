# What each function does while the game runs

```
cargo build --release -p play
target/release/gbaa-play evidence GAME [--out DIR] [--jobs N] [CASE...]
```

plays the game's cases (`crates/play/cases/GAME/`) and writes a folder for
whoever names the game's functions: what each did, where in the game, and a
picture. The folder is `out/evidence/GAME`, and everything in it comes from
the game, so it never goes in this repo. Three cases, 12,976 frames in all,
take 45 seconds.

## The folder

| File | What it has |
|---|---|
| `README.md` | the totals, and a line for each file of functions |
| `functions/NNN-ADDRESS.md` | 40 neighbouring functions each, those that no case ran at the end |
| `pictures/` | the screens that those files show, the object or the tiles in question outlined |
| `scenes.md` | each scene, with up to six pictures |
| `objects.md` | each kind of object: who makes it, in which scene first, its sheet |
| `sets.md` | the frames that the ROM has for each kind, seen in a case or not |
| `sprites.md` | the sprites seen of each kind, where their tiles are in the ROM, and what loads them |
| `backgrounds.md` | the same for the backgrounds' tiles |

Of a function that ran: when it first did, its share of each scene's frames,
the objects it ran for, its callers, the hardware it touches, by itself or
through its calls, and the graphics it has loaded. A count beside a kind or
a caller is of calls.

The picture is from the first frame that shows the object it ran for, the
sprites it drew, or the background it had loaded. One from a fade, or with the
object over the edge, is replaced if a better one comes within 600 frames,
and the line says so if none did. A function that ran for an object isn't
always one about that object: see whether it ran for other kinds too.

Of a function that no case ran there is only what the ROM says:

- how far it is past the first function of a kind of object, when that is
  less than 0x4000 bytes. Code of one source file is together, so it is often
  that object's.
- what calls it, and where its address is
- the nearest function, by calls and by tables of addresses, that ran or is a
  kind's first. A table counts as used by the code that has the address of it,
  or of the nearest data up to 0x400 bytes before it, so this can be wrong.

Each is a place to look and no proof of what the function does.

## What it needs to know of a game

Nothing, but then there is one scene and no objects. `mods/GAME/evidence.toml`
says more:

```toml
# The slot of the running object, a word; each slot's kind, a halfword,
# 0xffff for none; and a table in ROM with each kind's first function.
[objects]
running = 0x03000010
kinds = 0x03000100
slots = 64
first = { table = 0x08100000, stride = 8, count = 200 }

# What tells scenes apart: two variables at most, as `gbaa-play` names
# them, of 16 bits. The names are for what was seen on the screen.
[[scene]]
of = "screen"
number = "0x03000020:u16"
names = { 1 = "title" }

# A table of sprite graphics, the kind that shows the first, and how many.
# crates/play/src/evidence/sets.rs has the one layout it reads.
[[sets]]
table = 0x08110000
count = 40
kind = 8
```

## How it knows

The cases play on the ROM in the interpreter, as the other side of
`compare-lift`, and a watcher sees each instruction, load and store. It needs
no lift, and doesn't stop where a lift does.

Beside the console's memory it keeps, for each halfword, the ROM address its
value came from and who wrote it. A value that is copied, by code, DMA or the
BIOS, keeps its origin; one that is worked out has none. A store counts as a
copy if its value is that of one of the last loads, so a small number can get
an origin by chance. Who wrote a value goes along too, so a sprite belongs to
what put it in the list of sprites and not to what sent the list on.

- A DMA counts as done when it is switched on.
- A function's code goes on to the next one's first address.
- A fade is told by the console's own, or by most colours not being the
  ROM's any more. A game that works out all its colours looks as if it
  always fades.
- Background pictures are of text backgrounds, and not of rotated ones.
