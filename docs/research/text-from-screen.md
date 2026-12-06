# A game's text encoding from its screens

Unit mod/text-from-screen, 2026-11-18. The question: for a game with no
community table, can the byte-to-character map be recovered from what the
game shows, by running it? Tried on Metroid: Zero Mission (USA), whose
table (`crates/codegen/text-tables.toml`, the mzm decomp's `charmap.txt`)
was kept hidden till the scoring step. Tool: `crates/text-guess`
(`gbaa-text-guess`). The guessed table is game-derived and lives in the
private mods repo, `mods/metroid/text-guess.tbl`, with the reading behind
each line in its comments.

## Result

The guess, scored against the decomp's table (`gbaa-text-guess score`),
got 120 of the 129 strings of 4 or more characters and 99.4% of their
characters (2026-11-18). Both misses are one mistake: `0400` and `041F`,
which the English text uses as a space and a question mark, are the
full-width `　` and `？` in the real table. Their glyphs look the same as
` ` and `?`; what tells them apart is where they sit (the first row of the
`04xx` block, whose later codes are kanji only the Japanese strings use),
and that wasn't read off a screen. Written full-width, the guess scores
129 of 129.

## Method

Each step is a subcommand of `gbaa-text-guess`.

1. **Screens with text**, from headless dumps of the attract loop and the
   file screen. The intro types out *EXTERMINATE ALL METROID / ORGANISMS
   ON PLANET ZEBES...* in capitals.
2. **Find the screen's text in the ROM.** Plain isomorph search (two
   places hold the same code exactly when they hold the same character)
   found nothing: the intro's font draws small letters as capitals, and
   the string is mixed case. The community's relative search per word
   works: the letters inside a word must be as far apart in code as in the
   alphabet, the word's first letter is left free (it may be a capital, in
   another run), and other characters take a code each. `EXTERMINATE ALL
   METROID` then fits once. Two of the four lines don't fit, and that is a
   finding too: the screen wraps differently from the string, and the
   intro's font draws the string's comma as a full stop. The screen is
   evidence for letters, not for layout or punctuation.
3. **Where the renderer reads the font.** The interpreter runs the scene
   with every CPU load watched; each code it loads from the strings' range
   is paired with the cartridge reads before the next, and each read
   proposes a table base `addr - code * stride`. Over the 16 codes of the
   Start Game box, one base at stride 32 explains 14. The intro itself
   shows no string reads at all: its text is drawn ahead of time, out of
   the watch's sight (DMA and the BIOS's decompression calls aren't seen),
   so the menu was the scene to trace.
4. **Draw every glyph and read it.** Trying layouts on the sheet settles
   the glyph format (here 8x16, 4bpp, the lower tile `0x400` bytes on).
   The sheets follow ASCII and JIS X 0201's order, with kana, symbols and
   button pictures after.
5. **Codes the text uses that no glyph explains**: strings found with the
   guess, letting unknown codes in up to a third of a string. That sorted
   out new line and end (where the screen's lines break and its text
   ends), button pictures in prose, and codes whose low byte is a value,
   seen with many values each (a column, a colour, where a Yes or No goes).
6. **Score**, the only step that reads the real table.

## What it took, and what stops it elsewhere

- The step that does the work is the font: one traced menu box gives the
  font's address, and from there every code's glyph can be read, used on a
  screen or not. Matching screen text to ROM bytes only seeds it (it gives
  a few codes to fit the font with, and the end and new-line codes); the
  `font` step could be seeded from the trace alone, since a text box's
  codes are the halfwords the renderer loads just before its glyph reads.
- A screen can mislead: a font that draws both cases alike, a comma drawn
  like a full stop, text re-wrapped. Read the glyphs, not the screen, for
  everything but finding the strings.
- Two glyphs that look alike (a space and the full-width space, `?` and
  `？`) are told apart only by where they sit in the font; a reader has to
  weigh that, and here didn't.
- A game that compresses its font, or copies it to VRAM by DMA before
  drawing, shows no glyph reads to the watch; then the font has to be
  found in VRAM (tile data that changes as text appears) instead.
- A game with a variable-width or 1bpp font needs `glyphs` to learn those
  formats (it draws 4bpp tiles only).
- Japanese text wasn't read: hiragana (`02xx`) and kanji (`045x`+) are
  hundreds of glyphs, and the readable print leaves Japanese out anyway.
