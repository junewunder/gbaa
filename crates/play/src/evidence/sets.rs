//! Sets of sprite graphics that a table in the ROM lists: every frame a kind
//! of object can show, drawn from the ROM, whether a case showed it or not.
//!
//! Set `n` of a table is a pointer, 0 for none, to
//!
//! - halfwords: palettes, tiles, frames, whether the tiles are LZ77
//! - words: the palettes, the tiles, and a list with a pointer to each frame
//!
//! A frame is its sprites, a part of four halfwords each: OAM attribute 0,
//! attribute 1, attribute 1 when turned left to right, and attribute 2, with
//! tiles and palettes counted from the set's. Attribute 0's bit 12 is set in
//! the last part. The tiles go by rows of 16, each the left half of a row in
//! the sprites' two-dimensional tile map.

use super::look::{CLEAR, SIZES};
use super::program::Program;
use serde::Deserialize;
use std::collections::BTreeSet;

const PARTS: usize = 128;
const LAST: u16 = 1 << 12;
/// Tiles across, in a set's tiles.
const ACROSS: usize = 16;

/// A table of sets.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    /// Where set 0's pointer is.
    pub table: u32,
    pub count: u16,
    /// The kind of object that shows set 0; set `n` is this and `n`'s.
    pub kind: u16,
}

/// A frame, drawn.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    pub wide: usize,
    pub high: usize,
    pub pixels: Vec<u16>,
}

pub struct Set {
    pub at: u32,
    pub tiles_at: u32,
    /// Each different frame, in the list's order.
    pub frames: Vec<Image>,
    /// What the list points to that is no frame.
    pub strays: usize,
}

struct Graphics {
    /// A colour a halfword.
    palettes: Vec<u16>,
    tiles: Vec<u8>,
}

/// One sprite of a frame.
struct Part {
    left: i32,
    top: i32,
    size: (usize, usize),
    flip: (bool, bool),
    tile: usize,
    bank: usize,
}

impl Part {
    fn new([a, b, _, c]: [u16; 4]) -> Option<Part> {
        let sizes = SIZES.get(usize::from(a >> 14))?;
        Some(Part {
            left: i32::from((b << 7) as i16 >> 7),
            top: i32::from(a as i8),
            size: sizes[usize::from(b >> 14)],
            flip: (b >> 12 & 1 == 1, b >> 13 & 1 == 1),
            tile: usize::from(c & 0x3ff),
            bank: usize::from(c >> 12),
        })
    }
}

impl Graphics {
    fn colour(&self, bank: usize, n: usize) -> u16 {
        // A set with no palette of its own shows in greys.
        let grey = (2 * n as u16 + 1) * 0b00001_00001_00001;
        let own = self.palettes.get(16 * bank + n).copied();
        own.unwrap_or(grey) & 0x7fff
    }

    fn draw(&self, parts: &[Part]) -> Option<Image> {
        let left = parts.iter().map(|p| p.left).min()?;
        let top = parts.iter().map(|p| p.top).min()?;
        let right = parts.iter().map(|p| p.left + p.size.0 as i32).max()?;
        let bottom = parts.iter().map(|p| p.top + p.size.1 as i32).max()?;
        let (wide, high) = ((right - left) as usize, (bottom - top) as usize);
        let mut pixels = vec![CLEAR; wide * high];
        // The first part is in front.
        for part in parts.iter().rev() {
            let (w, h) = part.size;
            for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
                let from = if part.flip.0 { w - 1 - x } else { x };
                let down = if part.flip.1 { h - 1 - y } else { y };
                // Rows of 32 tile numbers, of which the set has the first 16.
                let number = part.tile + down / 8 * 32 + from / 8;
                let tile = number / 32 * ACROSS + number % 32;
                let at = 32 * tile + down % 8 * 4 + from % 8 / 2;
                let two = self.tiles.get(at).copied().unwrap_or(0);
                let n = usize::from(two >> (4 * (from & 1)) & 15);
                if n != 0 {
                    let y = (part.top - top) as usize + y;
                    let x = (part.left - left) as usize + x;
                    pixels[y * wide + x] = self.colour(part.bank, n);
                }
            }
        }
        let seen = pixels.iter().any(|p| *p != CLEAR);
        seen.then_some(Image { wide, high, pixels })
    }
}

/// The set at `at`, if what is there is one.
pub fn read(program: &Program, at: u32) -> Option<Set> {
    let bytes = |at: u32, n: usize| {
        let at = at.checked_sub(0x0800_0000)? as usize;
        program.rom.get(at..at.checked_add(n)?)
    };
    let halves = |at: u32, n: usize| {
        let pairs = bytes(at, 2 * n)?.as_chunks::<2>().0;
        Some(pairs.iter().map(|b| u16::from_le_bytes(*b)).collect())
    };
    let header: Vec<u16> = halves(at, 4)?;
    let [palettes, tiles, frames, packed] = header[..].try_into().ok()?;
    let tiles_at = program.word(at + 12)?;
    let graphics = Graphics {
        palettes: match palettes {
            0 => Vec::new(),
            n => halves(program.word(at + 8)?, 16 * usize::from(n))?,
        },
        tiles: match packed {
            0 => bytes(tiles_at, 32 * usize::from(tiles))?.to_vec(),
            _ => {
                let from = tiles_at.checked_sub(0x0800_0000)? as usize;
                assets::graphics::lz77(program.rom.get(from..)?)?.0
            }
        },
    };
    let list = program.word(at + 16)?;
    let (mut images, mut strays) = (Vec::new(), 0);
    if list == 0 {
        let parts = (0..usize::from(tiles)).map(|tile| Part {
            left: (tile % ACROSS * 8) as i32,
            top: (tile / ACROSS * 8) as i32,
            size: (8, 8),
            flip: (false, false),
            tile: tile / ACROSS * 32 + tile % ACROSS,
            bank: 0,
        });
        images.extend(graphics.draw(&parts.collect::<Vec<_>>()));
    } else {
        let mut had = BTreeSet::new();
        for i in 0..u32::from(frames) {
            let frame = program.word(list + 4 * i)?;
            if frame == 0 || !had.insert(frame) {
                continue;
            }
            let mut parts = Vec::new();
            let whole = (0..PARTS as u32).any(|n| {
                let part: Vec<u16> = halves(frame + 8 * n, 4).unwrap_or_default();
                let part = <[u16; 4]>::try_from(part).ok();
                let Some((part, seen)) = part.and_then(|p| Some((p, Part::new(p)?))) else {
                    parts.clear();
                    return true;
                };
                parts.push(seen);
                part[0] & LAST != 0
            });
            if !whole || parts.is_empty() {
                strays += 1;
                continue;
            }
            images.extend(graphics.draw(&parts));
        }
    }
    Some(Set {
        at,
        tiles_at,
        frames: images,
        strays,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROM: u32 = 0x0800_0000;

    /// A set at 0x40 of two frames: one 8 by 8 tile whose left pixel is
    /// colour 1, and the same with its mirror image to its left.
    fn rom() -> Vec<u8> {
        let mut rom = vec![0; 0x420];
        let mut put = |at: usize, halves: &[u16]| {
            for (i, half) in halves.iter().enumerate() {
                rom[at + 2 * i..at + 2 * i + 2].copy_from_slice(&half.to_le_bytes());
            }
        };
        put(0x40, &[1, 17, 4, 0]);
        put(0x48, &[0x80, 0x800, 0x200, 0x800, 0x100, 0x800]);
        put(0x82, &[0x1f]);
        // Tile 16, the first of the second row, which is number 32.
        put(0x200 + 16 * 32, &[1]);
        put(
            0x100,
            &[0x120, 0x800, 0x140, 0x800, 0x120, 0x800, 0x160, 0x800],
        );
        put(0x120, &[0x10fc, 0x1fc, 0, 32]);
        put(0x140, &[0xfc, 0, 0, 32, 0x10fc, 0x11f8, 0, 32]);
        // Of a shape that there isn't.
        put(0x160, &[0xc000, 0, 0, 0]);
        rom
    }

    #[test]
    fn a_frame_is_put_together_from_its_parts() {
        let program = Program::new(Box::leak(rom().into_boxed_slice()), vec![ROM], ROM + 4);
        let set = read(&program.unwrap(), ROM + 0x40).unwrap();
        // The list's third is its first again, and its fourth isn't one.
        assert_eq!((set.frames.len(), set.strays), (2, 1));
        let shown = |image: &Image| -> Vec<usize> {
            let all = image.pixels.iter().enumerate();
            all.filter(|(_, p)| **p == 0x1f).map(|(i, _)| i).collect()
        };
        assert_eq!((set.frames[0].wide, set.frames[0].high), (8, 8));
        assert_eq!(shown(&set.frames[0]), [0]);
        assert_eq!((set.frames[1].wide, set.frames[1].high), (16, 8));
        assert_eq!(shown(&set.frames[1]), [7, 8]);
    }

    #[test]
    fn what_points_out_of_the_rom_is_no_set() {
        let mut rom = rom();
        rom[0x4f] = 0;
        let program = Program::new(Box::leak(rom.into_boxed_slice()), vec![ROM], ROM + 4);
        let program = program.unwrap();
        assert!(read(&program, ROM + 0x40).is_none());
        assert!(read(&program, 0).is_none());
    }
}
