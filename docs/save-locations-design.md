# Where a game's saves, states and resume file live

Settled with june on 2026-10-30 (q/where-game-s-saves-states). Where the
folder is, what the files are called and how old saves move in is
`desktop::game_dir`'s module doc; the name rule is `runtime::name`'s. This
file keeps why it is keyed as it is, and what loading states across
versions was found to do.

## The game's name is the key

Each game is filed under a readable name, not its ROM hash.

- A recompiled build carries its name inside it. By default the name comes
  from the ROM's file name, and whoever runs the recompile can set it
  (`--name`). That person names the game, so Emerald and a Kaizo Emerald
  are two builds with two names, and a new version of a hack keeps the old
  name so it keeps its saves. gbaa ships no table of known ROMs, doesn't
  remember names per hash, and doesn't ask "same game or a different one?"
- The interpreter is only a fallback (we want to ship as little of it as
  possible). It uses the same rule on the ROM's file name, so renaming
  the file there loses the link to its saves, and that's accepted.

ES-DE passes no save location to emulators (its launch lines only fill in
the ROM), so for ES-DE it's the default folder that counts. The
`--save-dir`/`--state-dir` flags are for EmuDeck/RetroDECK-style setups and
hand-written launch lines.

## States and the resume file across versions

A `.sav` is the game's own data, so a new version of the game reads it,
and sharing it across versions is right. A state is a snapshot of the
whole machine. june relies on the resume file in place of saving, so
refusing one from another ROM would be worse than the risk: it loads
anyway, after a copy to `<file>.bak`, on trial (`desktop::slots`). mGBA's
states, imported rather than ours, are still refused from another ROM.

What the test found (2026-10-30, Emerald; one of our states made by the
interpreter 200 frames after the story's mGBA state at frame 100,000,
then 600 frames with walking input):

- **Rebuilds of the same ROM** load and play exactly: the interpreter and
  four recompiled builds from 2026-10-28 to 2026-10-30 drew the same 600
  frames from it, and a recompiled build's state loaded in the
  interpreter. The payload is the guest machine alone, and a resume
  landing mid-function falls back to the interpreter, so codegen changes
  don't reach it.
- **A change of the state's format** stranded states until a build read
  every older version back to `snap::OLDEST`: a field added in a version
  is skipped in older states and loads as its default.
- **A data-only revision** (a ROM byte changed where no code is; another
  CRC-32, same code) loads after the `.bak` copy and plays the same 600
  frames as the original.
- **A revision whose code moved** (pokeemerald built with the modern
  compiler) loads, then crashes in its first frame: the state's return
  addresses and function pointers point into the old layout (here, a
  jump to 0). That is why a state from another ROM is on trial for its
  first second (`slots::Trial`): if the game faults in that time, the
  machine is put back as it was before the load.
