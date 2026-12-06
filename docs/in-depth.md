# gbaa in depth

The [README](../README.md) says what gbaa is in a page. This is the detail
behind it: exactly what is checked and against what, how the recompiler
works, and where native ports stand. The checks named here print their own
counts; run them for today's numbers.

Two names are used throughout. A game runs here in two ways:

- The **recompiled build** is the game's translated code compiled together
  with the runtime into one program.
- The **interpreter fallback** is an interpreter inside the runtime. It runs
  any code the translation missed, one instruction at a time. It can also run
  a whole game by itself.

The **compiled share** is the part of a game's CPU time spent in compiled
code; the rest runs in the interpreter fallback.

## How a build is checked

A game is tested against mGBA 0.10.5, and mGBA's answer is taken as right. A
person never decides what the right picture is, because a person looking at a
game that mostly works will pass it.

A check on a game is a **route**: a ROM, a script of button presses, and a
list of **checkpoints**, which are named frames (a frame is one refresh of the
screen, about a sixtieth of a second). At each checkpoint three programs must
draw the same picture, compared by hash: mGBA, gbaa's interpreter, and the
recompiled build. All three are run on every check. The hash mGBA must draw is
kept in the route's file, and a person looked at that frame once, when the
route was written, to confirm it is the scene the route was meant to reach.
Part of the route that takes Pokémon Emerald, a commercial game, from reset to
its first frame of play:

```toml
[[press]]            # A every 20 frames, through the opening speech
button = "a"
from = 1100
to = 5380
every = 20

[[checkpoint]]       # the player in the moving truck
name = "truck"
frame = 5400
hash = "26c2f9d4009c5696"
```

The routes are one TOML file each in the `units/` folder. They cover
commercial games, ROMs written to test emulators, and small programs written
here to exercise one hardware feature each; most run on ROMs that anyone can
fetch or build from this repo.

How far that goes, exactly:

- **Against mGBA:** the picture only, at the checkpoints only. Sound and
  memory are not compared with mGBA on a route, and neither are the frames
  between checkpoints.
- **Recompiled build against gbaa's interpreter:** the picture of every frame
  on the route, and the CPU registers after the last one. The exceptions are
  written in the route's file, each with its reason; where the registers may
  differ they are held to a second interpreter that keeps time the way
  compiled code does.
- **Not against mGBA yet:** the checkpoints of the route for Kirby:
  Nightmare in Dream Land. It was written for the native check described
  below, and its hashes are gbaa's own picture.

So "matches mGBA" in this repo always means "draws the same picture at these
frames, on this input". It is not a claim about every frame of every game.

mGBA is sometimes wrong. A checkpoint where mGBA is wrong carries two hashes,
the one gbaa must draw and the one mGBA draws, with the reason written beside
them. That is a **known mismatch**; 16 checkpoints have one. An example from
Emerald's main menu: mGBA, in the 32-bit colour build used here, darkens a
blended menu box one step further in green and blue than the hardware, which
works in 5 bits per colour channel, does. If mGBA or gbaa later draws
anything else there, the check fails.

Nine of the 16 are colour rounding of that kind. What stands for the hardware
there is the 5-bit formula in GBATEK, the standard reference for GBA hardware,
and mGBA's own 16-bit colour build; no capture from a console backs them. The
rest are CPU, BIOS and bus cases, among them cases of a test ROM that mGBA
0.10.5 itself fails. Each reason is in its route's file, in the `mgba_why`
field.

Smaller checks sit under the routes, each against its own reference:

- **Single instructions.** The
  [SingleStepTests](https://github.com/SingleStepTests/ARM7TDMI) suite gives
  the CPU state before and after one instruction. The test compares the
  registers, the status registers and the data the instruction reads and
  writes; it does not compare cycle counts or instruction fetches. Each
  file's expected pass count is recorded in the test
  ([sst.rs](../crates/armv4t/tests/common/sst.rs)), so a change in either
  direction fails (`just sst`).
- **Test ROMs.** jsmolka's [gba-tests](https://github.com/jsmolka/gba-tests)
  are ROMs that test themselves and report a result (`just gba-tests`).
- **Jump tables and code discovery.** A `switch` compiles to a table of code
  addresses that the recompiler has to find. The truth comes from a
  decompilation: C source that volunteers wrote by hand until it compiles
  back to the exact ROM, so its symbol table says where every function and
  table really is. Against [pokeemerald](https://github.com/pret/pokeemerald),
  the decompilation of Pokémon Emerald, `just jt-score` and `just disc-pret`
  score the tables and function starts gbaa recovers, in the ROM as shipped
  and in a build of the same source with a modern GCC.

## How the recompiler works

**Each instruction is defined once.** The meaning of every ARM instruction is
one Rust function, generic over a trait whose associated types say what a
value is. With a `u32` for the value it is the interpreter. With an id into
an intermediate representation it is the first stage of the recompiler. With
a set of possible values it is the abstract interpreter that finds jump
tables. Two hand-written copies of the instruction set would drift apart; one
copy can't, so the interpreter and the recompiled build disagree only when
something after that shared definition is wrong. The comparison of every
frame on a route, described above, looks for exactly that.

**Finding the code.** A ROM mixes code and data, and nothing in it says which
is which. **Code discovery** follows branches and calls from the entry point,
then scans the ROM for pointers that might be functions and keeps the ones
that hold up as code.

**A miss is slow, not wrong.** Finding all the code in a binary is undecidable
in general, so discovery will miss some. When the game jumps to an address
with no compiled code, the interpreter fallback runs it and hands back at the
next compiled function, and the address is written to a file beside the build.
(Nothing reads that file yet; feeding it into the next recompile is planned.)
A miss lowers the compiled share and changes nothing else.

**The output.** One Rust function per function of the game. Where the
control-flow graph allows, the game's branches are rebuilt as `if`, `loop` and
`match`; the rest stays a loop over a `match` on the program counter. rustc
type-checks all of it, and cargo builds it with the runtime.

## Native ports

A recompiled build still runs on an emulated machine: its code moves values
between the GBA's registers and reads the GBA's memory map. gbaa can also
**lift** a game, which drops that machine and leaves an ordinary Rust program.
Lifted code has no emulated CPU. Its functions take a struct of the game's
state, and where the original wrote to hardware registers they call a
**hardware library** (the runtime's screen and sound code behind a plain
interface). The result is a **native port**, and the part of gbaa that
produces it is the lifter. It exists so that a game can be modded, that is
changed by its players, by editing Rust. It is at an early stage.

A native port is tested against the game's recompiled build, and this
comparison, the **native check**, is much wider than the one against mGBA. It
compares every frame, and in each frame the picture, RAM, the I/O registers,
video memory and the audio samples, byte for byte. A few things are left out,
chiefly the stack and the code a game copies into RAM. Note what it shows:
that the port matches gbaa's recompiled build, which is only as right as its
own checks against mGBA.

The check itself is checked. A **planted fault** is one store in the lifted
code changed on purpose; the native check has to fail on it and name the frame
and the byte. A check that has never failed may not be able to.

If you work on a decompilation: names come from its symbols through a **source
map**, a file of addresses and names kept apart from the generated code, so
regenerating the code keeps every name. A source map holds no game code. A mod
made from a native port runs only in gbaa. A native port can't be turned back
into a GBA ROM.
