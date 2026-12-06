# Asset extraction: graphics and music out of a ROM

Why asset extraction works the way it does, and what it found that the
code doesn't say. How each part works is in `crates/assets` (its
`lib.rs` lists the modules, `main.rs` the commands) and
`crates/desktop/src/assets_log.rs`; the decisions behind it are decision
2 ("Two builds of a ROM", its asset design) and the tracker's `assets` group. It rests on
the literature review ([research/asset-extraction.md](research/asset-extraction.md))
and the provenance spike ([research/assets-provenance.md](research/assets-provenance.md)),
with pret's pokeemerald as the oracle.

## The rule: watch, don't read

No hand reading of a game's code. Assets are found by watching where the
game's data goes at run time: what the BIOS decompresses, what DMA and
`CpuSet` copy, what the PPU then draws with which palette, and which
songs m4a plays. Nothing here changes a play build: recording is behind
the runtime's `provenance` feature, and overrides are off unless a mod
folder is given.

**Keyed by source address, not content hash.** The lit review's
content-hash keys suit emulators that only see VRAM; ours owns the BIOS
and DMA, so it sees the source address, which is exact and costs one
lookup a load.

## Recording in the recompiled build

Recompiled code does its loads and stores through `Bus::load` and
`Bus::store`, the same calls the interpreter makes, with the same `prov`
hooks; BIOS calls and DMA are runtime code in both builds. The one gap is
codegen's const-prop: a load it folded (`Code::folded`, literal pools and
tables) never reaches the bus, so a store of its value finds no load to
copy from and counts as computed. On Emerald's new-game route
(2026-10-29) the two builds' logs differed in one halfword of one DMA,
so the export from either is the same. Provenance costs the recompiled
build about 40% a frame (0.75 to 1.05 ms of a 16.7 ms frame), so a player
can extract while playing (`--extract`) at full speed.

- **Music isn't part of `--extract`:** hearing one song finds the song
  table, and the table gives every song, so a session would add nothing.
- **Bytes the game's own code copies from ROM** (a font's glyphs) are no
  load, so they aren't exported, here or from a route.

## Songs: what mid2agb needs to rebuild the ROM

The check runs our MIDI through pret's own mid2agb and compares bytes.
Getting all 530 of Emerald's songs exact took these findings:

- **VOL and the master volume.** mid2agb prints VOL as
  `value*<song>_mvl/mxv`, the song's master volume from `midi.cfg`'s
  `-V`. The ROM holds the product, so the exporter writes the stored byte
  (what the GBA plays), and the check passes `midi.cfg`'s own `-V` and
  first sets each CC 7 to the least value that scales back to the stored
  byte (always possible, since `127/mvl ≥ 1`). `-V127` can't work: where
  a track has no VOL before its first note, mid2agb writes `VOL
  127*mvl/mxv` itself, before the KEYSH (59 of pret's 2,082 tracks), and
  with `-V127` that would be 127, not the ROM's mvl. The exporter marks
  such a VOL (first command, KEYSH next) with a text event `mid2agb VOL`
  and keeps it as CC 7 so a player hears it; the check drops it.
- **KEYSH.** mid2agb writes `KEYSH , <song>_key+0` at each track's start
  itself, so a KEYSH there with argument 0 is dropped. Any other KEYSH,
  and REPT and nested PATT, have no controller in mid2agb: they are
  written as MIDI text events, and songs using them aren't expected to
  rebuild.
- **Bar lines.** mid2agb splits waits at each bar line and makes its
  patterns (PATT) a bar each, so the bytes depend on the MIDI's time
  signatures, which the ROM doesn't hold. The exporter infers them
  (`songs::bars`) as restarts, each a clock and a bar length, tested by
  writing the waits as mid2agb would and by every pattern running from a
  line to the next. With 4/4 everywhere 217 songs were exact; with one
  phase, 492; with restarts, 526.
- **Markers.** pret's MIDIs hold things mid2agb writes as nothing, and
  they still shape the bytes. A stray controller (`mus_route104`'s CC 13)
  splits a wait with no command there; a difference that doesn't reach
  the ROM (`mus_sailing`'s VOL 58 and 59, which scale to one byte) stops
  mid2agb making a PATT of a bar equal to an earlier one. The exporter
  writes CC 3 (undefined in General MIDI; mid2agb writes it as a split
  and nothing else) for both: value 0 for a split the bars can't explain,
  other values to keep a bar apart, found by running mid2agb's own steps
  up to `Compress` on its MIDI (`crates/assets/src/mid2agb.rs`). That
  took the last 4 songs to 530.
- **The loop** is written once through, not unrolled, and what follows a
  looping GOTO up to the FINE is decoded too: mid2agb writes there what
  the MIDI holds after the loop's end (18 `ph_*_held` songs end a held
  note there).
- **Velocity and gate are written as stored** (multiples of 4, exact
  gate): mid2agb with `-E` maps them back unchanged.

## Samples and soundfonts

- **Not one `<game>.sf2`.** With a bank a voicegroup, Emerald needs 176
  banks, past MIDI's 0–127 (and 128 means drums to most players), and its
  MIDI selects no bank. So each song voicegroup gets its own soundfont.
- **DPCM** blocks are 33 bytes (a start sample, 64 steps high nibble
  first, the first 0), and wav2agb with lookahead 1 re-encodes a decoded
  cry exactly, since each target is one step away.
- **The PSG tones** keep their pan in the third byte (`length` in m4a's
  struct) and square 1 its sweep in the fourth.

## Overrides: served at the load

A mod folder's edited asset is served when the game loads the blob,
keyed by its ROM address, with no ROM written or grown. When the BIOS
decompresses a blob that has an override, it writes the override's bytes
instead, so a compressed asset has no size limit beyond its unpacked
size, which the game's buffer fixes: the ROM-space limit a ROM hack has
doesn't exist. A raw blob's override replaces its bytes in a patched copy
of the ROM image, and the bus keeps the original ROM's CRC so states and
saves stay interchangeable with unmodded play. A raw override over a
range const-prop folded into recompiled code is refused in a recompiled
run, since the code keeps the original bytes.
