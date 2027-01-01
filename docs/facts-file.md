# The facts file

What people and agents say about a game: names, types, layouts. The code is
printed from the ROM and these files; nobody edits printed code. The reader is
`crates/lifter/src/facts/file.rs`, whose tests read the example on this page.

A game's files are `mods/<game>/facts/*.toml`. All of them count, laid
together, so split them by who edits what: one file an area, one for what
several areas share. Order in a file doesn't matter. Keep it sorted by
address, and each fact on one line, so that git can merge two people's work.

A game's builds read them too, for its functions in the new lifter's form: the
list of those, `mods/<game>/forms.txt`, starts with a digest of the facts it
was made with. One made without facts is refused once there are some.
Each function it takes has the digest of the print that was run. A build
leaves out one that is printed otherwise now.

```toml
[facts]
format = 1
rom_sha1 = "0000000000000000000000000000000000000000"

[function.0x08001234]
name = { is = "damage_actor", by = "agents", sure = 85, why = "takes its second argument off a field that 0x08002000 draws as the health bar" }
about = { is = "Takes health from an actor, and starts its death at zero.", by = "agents", sure = 80, why = "the branch at 0 sets the state every dying actor has" }
module = { is = "actor.c", by = "guess", sure = 50, why = "its neighbours all take an actor first" }
returns = { is = "bool8", by = "agents", sure = 90, why = "0 or 1 on every way out" }
param.0.type = { is = "struct Actor *", by = "agents", sure = 95, why = "reads 0x10 and 0x12 as 0x08001300 does" }
param.0.name = { is = "actor", by = "agents", sure = 95, why = "its type" }
param.1.type = { is = "u8", by = "agents", sure = 70, why = "every caller passes a byte" }
local.0x08001240-r4.name = { is = "left", by = "agents", sure = 75, why = "health less damage" }
local.0x08001250-join-r5.type = { is = "s16", by = "agents", sure = 80, why = "compared with 0 as signed" }
stack.0x18.type = { is = "struct Point", by = "agents", sure = 80, why = "0x08003000 fills it" }
call.0x08001260.passes = { is = 1, by = "agents", sure = 80, why = "the table's functions read only r0" }

[function.0x08004000]
name = { is = "alloc", by = "agents", sure = 90, why = "hands out blocks of a free list" }
case.0.0x20.returns = { is = "struct Actor *", by = "agents", sure = 85, why = "all callers with 0x20 use it so" }

[global.0x03001000]
name = { is = "actors", by = "agents", sure = 90, why = "the loop at 0x08001400" }
type = { is = "struct Actor[16]", by = "agents", sure = 85, why = "stride 0x20, 16 rounds" }

[struct.Actor]
size = { is = 0x20, by = "agents", sure = 95, why = "stride at 0x08001400" }
field.0x10.type = { is = "s16", by = "agents", sure = 80, why = "compared as signed at 0x08001250" }
field.0x10.name = { is = "health", by = "agents", sure = 85, why = "as damage_actor" }
field.0x12.type = { is = "enum ActorState", by = "agents", sure = 80, why = "matched against 0 to 2" }
field.0x12.name = { is = "state", by = "agents", sure = 90, why = "a switch runs on it" }
field.0x14.type = { is = "not known", by = "agents", sure = 90, why = "only ever copied" }
field.0x18-0-3.type = { is = "u32", by = "agents", sure = 80, why = "masked with 7" }
field.0x18-0-3.name = { is = "facing", by = "agents", sure = 60, why = "indexes a table of 8 directions" }

[struct.Point]
size = { is = 8, by = "person" }
field.0x0.type = { is = "s32", by = "person" }
field.0x4.type = { is = "s32", by = "person" }

[union.Slot]
member.word.type = { is = "u32", by = "agents", sure = 80, why = "cleared whole" }
member.at.type = { is = "struct Point *", by = "agents", sure = 80, why = "0x08003000 follows it" }

[enum.ActorState]
type = { is = "u8", by = "agents", sure = 90, why = "stored as a byte" }
value.0.name = { is = "ACTOR_IDLE", by = "agents", sure = 80, why = "nothing moves" }
value.2.name = { is = "ACTOR_DYING", by = "agents", sure = 80, why = "set at 0 health" }
```

## A fact

| Key | |
|---|---|
| `is` | What is so. Text for names and types, a number for sizes and counts. |
| `by` | `"person"`, `"decompilation"`, `"agents"` (two or more who worked apart said it, and the code doesn't contradict it) or `"guess"` (one agent alone). |
| `sure` | 0 to 100. Agents and guesses must say. A name under 60 is printed as a remark, not used as a name. |
| `why` | The evidence, with addresses. Agents and guesses must give it. |

**When the code doesn't show the answer,** say so: `is = "not known"` for a
type, `is = "unknown"` for a name. It then stops being listed as stuck, and no
rule fills it. A sign nothing reads is the usual case: give the width as `u8`
and say in `why` that the sign isn't known.

## Who wins

person, decompilation, agents, a rule of the lifter, guess: the first that says
something is believed. **A rule never replaces what a person, a decompilation
or agents gave**, a "not known" included. Where a rule sees something else, it
is listed, and someone settles it by editing the file. A guess does give way to
a rule, and that is listed too. Two files that say
different things with the same `by` are an error, unless someone trusted more
settles it.

Check a game's files after editing them. It says what can't be read, what is
about nothing in the code (an argument the function doesn't take, a local no
instruction makes) or changes nothing in the print, and what something else
contradicts: another source, or the code. Of what the decompilation says only
the contradicted is listed.

```sh
just read facts ROM --facts mods/<game>/facts
```

## What can be said

Addresses and numbers are `0x..` or decimal. A function's address may have its
Thumb bit or not.

| Under | Key | |
|---|---|---|
| `[function.ADDR]` | `name`, `about`, `module` | `about` is a sentence on what it is for; `module` the source file it belongs in |
| | `takes` | how many arguments, where the code shows it wrongly |
| | `returns` | a type; `"void"` for nothing |
| | `param.N.type`, `.name`, `.about` | from 0 |
| | `local.WHERE.type`, `.name`, `.about` | a variable. WHERE is printed beside it: `0x08001240-r4` is what the instruction there puts in r4, `0x08001250-join-r4` what the ways into that block leave there |
| | `stack.N.type`, `.name`, `.about` | a local whose address is taken, N bytes below the frame's top |
| | `call.ADDR.passes` | how many arguments the call through a pointer at ADDR passes. ADDR is the `bl`'s, as a disassembly shows it |
| | `case.N.VALUE.returns` | the result's type where argument N is VALUE |
| `[global.ADDR]` | `name`, `type`, `about` | |
| `[struct.NAME]`, `[union.NAME]` | `size`, `name`, `about` | with no `size`, it ends after its last field known |
| `[struct.NAME]` | `field.OFFSET.type`, `.name`, `.about` | |
| | `field.OFFSET-LOW-WIDTH.type`, `.name`, `.about` | a bitfield: WIDTH bits from bit LOW of the integer at OFFSET |
| `[union.NAME]` | `member.X.type`, `.about` | a member called X; all start at 0 |
| `[enum.NAME]` | `type`, `name`, `about` | `type` is the integer it is stored as, `u8`, `u16` or `u32`; needed |
| | `value.N.name`, `.about` | an enum is only printed by its values' names |

A struct or enum may be used under the name its table has before anyone knows
what it is (`struct S_03001000 *`). When its `name` is found, add that; the
uses needn't change.

**Types** are C's, without a name in the middle: `u8 s8 u16 s16 u32 s32 bool8
bool16 bool32`, `struct Actor`, `struct Actor *`, `u8[4]`, `s16[8][2]`,
`struct Actor (*)[8]`, `void *`, `void (*)(struct Actor *, u8)`, and eight of
those `void (*[8])(struct Actor *, u8)`. An argument or a result is one word:
of an array or a struct it is the address, `u8 *`. A pointer to a function is a
number in the print; `call.ADDR.passes` is what shapes a call through it. How a
type is spaced, and `int` for `s32`, makes no difference. `bool8`, `bool16` and
`bool32` only give a width: the print has `u8`, `u16` and `u32`, and doesn't say
that it is a truth value. Where that matters, say so in an `about`.
