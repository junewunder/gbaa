# Provenance spike: where Emerald's VRAM, palette and OAM bytes come from

Unit `assets/provenance`, with [asset-extraction.md](asset-extraction.md)
as its literature review. The question: if the interpreter tags every byte
written to VRAM, palette RAM, OAM and the sound FIFOs with where it came
from (a ROM address and the transforms on the way; `runtime::prov`), how
much of what Emerald shows traces back to ROM, through what, from how many
blobs, and what stays unexplained. Run 2026-10-27 on Emerald's new-game
route (`units/emerald-newgame.toml`, reset to the truck, 5400 frames);
`just provenance emerald-newgame` reruns it and prints the counts.

## Results

Counted over non-zero bytes at checkpoints along the route. "From ROM" is
copied or decompressed from a ROM address, never computed; "computed" is
`derived` anywhere on the way.

- **VRAM in the overworld is 90% traced.** At the truck: 62.1% LZ77 then
  DMA (`gTilesetTiles_General`, `gTilesetTiles_InsideOfTruck`), 14.5%
  CPU-copied then DMA'd (the metatiles' tilemap entries,
  `gMetatiles_InsideOfTruck`), 11.0% DMA straight from ROM (sprite frames,
  `gObjectEventPic_BrendanNormal`, tileset animations), 2.6% `CpuSet`.
  The 9.7% computed is the text window's tiles.
- **Menus and text screens are mostly computed**: the text. The main
  menu's VRAM is 93.6% computed, 74.6% of it drawn into a RAM buffer and
  moved by `CpuFastSet` and DMA: the font renderer builds each glyph's
  tiles on the CPU. Those bytes are text, not an asset; the font itself
  is a table the renderer reads.
- **The palette is computed everywhere, and equal to ROM data.** Every
  screen fades in, and the fade (`BlendPalette`) writes each colour as
  arithmetic, so no byte of palette RAM is a copy. But at each
  checkpoint 90 to 100% of the computed palette bytes equal, offset for
  offset, ROM-copied bytes in one EWRAM buffer at `0x02037714`:
  `gPlttBufferUnfaded` in `pokeemerald.map`. So "computed" palettes are
  explained by value, against the unfaded buffer the report finds by
  itself (no symbols needed). The report prints this line for palette
  RAM.
- **OAM is half templates, half computed.** 46% is copied from ROM OAM
  templates (`gObjectEventBaseOam_16x32`, `sOam_64x64`) through the
  game's OAM buffer and `CpuSet`; the rest is positions and tile numbers
  the sprite code computes. Not an asset either way.
- **The sound FIFOs are 100% computed**: m4a's mixer output, as expected.
  Music has to be found where the sound driver reads (song headers, the
  voice table), not where it writes.

**Source blobs**, every ROM byte that reached VRAM, palette or OAM by
copy or decompression along the route (37 compressed blobs, all LZ77, and
58 copied ranges), matched against `pokeemerald.elf`'s symbols by hand:

- All 37 compressed blobs start exactly at a pret graphics symbol: title
  screen (`gTitleScreenPokemonLogoGfx`, `sTitleScreenRayquazaGfx`), intro
  (`sIntro1Bg_Gfx`, `gIntroCopyright_Gfx`), Birch's speech
  (`sBirchSpeechShadowGfx`, `gMonFrontPic_Lotad`, `gTrainerFrontPic_May`),
  naming screen, the two tilesets.
- 57 of the 58 copied ranges are in data symbols, most at offset 0 of a
  `_Gfx`, `_Pal` or `_Pic` (`gTextWindowFrame1_Gfx`, `sNewGameBirch_Pal`,
  `gTilesetAnims_General_Water_Frame0`). Partial ranges are sprite
  frames shown (`gObjectEventPic_BrendanNormal+0x300`) and OAM template
  fields. The one in code is 4 bytes of a literal pool.
- The 84 guessed table ranges are half noise: 34 are in code (literal
  pools: a constant then arithmetic), 50 in data (palettes again, the
  sine table, OAM templates, `sCenterToCornerVecTable`). The guess is a
  lead, not provenance.

**Unexplained** (no ROM origin, no value match): text glyph tiles (built
by the font renderer), OAM positions, palette bytes in a fade's middle
(and Birch's speech's 9.6% copied into place mid-fade), the sound mix.
Nothing in VRAM came from a never-tagged source except computed bytes.

## Cost

Tagging cost about 5% a frame in the interpreter, within run-to-run noise,
and 1.5 MB of shadow plus 12 MB of bitmaps; the tagged and untagged builds
draw the same truck checkpoint hash, so tagging doesn't change the run.

## What it means for asset extraction

- The BIOS decompressor and DMA hooks alone find every compressed blob
  and nearly every raw graphics blob on the route, at their exact pret
  addresses. This is the cheap, exact core; per-byte CPU tagging adds the
  CPU copies (metatiles, OAM templates) and tells text from assets.
- Palettes need the value match against the unfaded buffer (or a hook
  on the copy into it): the fade hides every palette's origin otherwise.
- Blob boundaries: compressed blobs come with their size (the header);
  copied ranges are only what was shown, so a partly shown sprite sheet
  is a partial range. Joining with the copy's own length (the DMA count,
  `CpuSet`'s r2) would give whole blobs; the spike keeps only bytes.
- The value-match heuristic for CPU stores is the weak point: a store of
  a value that happens to equal a recent load is a false copy (most
  likely for zero, which is why the snapshot counts only non-zero
  bytes). Register taint in the interpreter would be exact, at a cost in
  `armv4t`.
- Not handled: state loads and rewinds (the tags are process-wide), and
  the recompiled build (untested: its loads and stores reach the same
  `Bus` hooks only where it doesn't bypass them).
  Huffman and diff blobs are tagged but untested (Emerald has none).
