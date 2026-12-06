# Emerald's names from pokeemerald's symbols

What matching pret's pokeemerald ELF (built byte-identical to Emerald) to
the function entries codegen compiles showed about discovery and about
the names file's odd cases. `just pret-names` (crates/pret-names) writes
`$GBAA_DATA/names/pokeemerald.toml` and prints the counts; `just
fetch-pret` builds the ELF. Run on 2026-10-26, discovery at main
`e415368`.

## What the match showed

- **Every entry discovery adds is a real function start.** 15,144 of
  15,158 entries get an exact name. The 14 others are discovery false
  positives: battle scripts (`BattleScript_MoveHPDrain`), `gSpeciesInfo`,
  movement tables, text, and the multiboot payload. None is a
  continuation root inside a pret function.
- **70 pret functions are reached only through a pointer discovery
  doesn't follow** (`SpriteCB_Status`, `Cmd_getexp`,
  `HandleTurnActionSelectionState`): a ROM word holds each one's address.
  They are the ones a mod could reach that we'd run in the interpreter;
  the other 631 missed functions are unused code no word points at.

## RAM-copied code

No function is linked at a RAM address: pret links the IWRAM code at its
ROM address and copies it (`CpuCopy32(SoundMainRAM & ~1,
SoundMainRAM_Buffer, 0x800)`). Discovery finds the copy, 0x082df0e0 →
0x03001aa8, but no entry into it: `SoundMain` jumps to it with `bx` on a
pool word, `SoundMainRAM_Buffer + 1`
(`pokeemerald@731ad5bf:src/m4a_1.s:76-82`). So it isn't a static overlay,
and the names file keys its 14 functions by run address under `[copies]`
(`SoundMainRAM` at `0x03001aa9`), for the overlays `codegen::seen` finds at
run time. Data labels are byte addresses, so a Thumb key's bit 0 is kept
when looking one up (`BattleScript_MoveUsedIsInLove` is at an odd
address).

## The modern-GCC build

Modern GCC names every object `<stdin>`, so the symbol table's `STT_FILE`
says nothing; pret-names takes the objects from the linker map beside the
ELF instead (`map_sections`, `name_stdin_files`). That build has no
DWARF, so no prototypes, locals or types. `cross-compiler-matching.md`
uses it as the truth for matching across the compiler change.
