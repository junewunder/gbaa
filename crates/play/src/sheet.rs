//! Pictures side by side in one PNG, each with its frame number, for a
//! session to read in one look.

use runtime::platform::{Frame, HEIGHT, WIDTH};
use std::path::Path;

const ACROSS: usize = 3;
const SCALE: usize = 2;
const GAP: usize = 6;
/// The strip over each picture that holds its number.
const LABEL: usize = 14;
const BEHIND: [u8; 3] = [32, 32, 40];
const INK: [u8; 3] = [255, 255, 255];

/// The digits, 3 by 5, a row in each three bits from the top.
const DIGITS: [u16; 10] = [
    0b111_101_101_101_111,
    0b010_110_010_010_111,
    0b111_001_111_100_111,
    0b111_001_111_001_111,
    0b101_101_111_001_001,
    0b111_100_111_001_111,
    0b111_100_111_101_111,
    0b111_001_010_010_010,
    0b111_101_111_101_111,
    0b111_101_111_001_111,
];

pub fn rgb(pixel: u16) -> [u8; 3] {
    [pixel, pixel >> 5, pixel >> 10].map(|channel| {
        let channel = (channel & 31) as u8;
        channel << 3 | channel >> 2
    })
}

/// Use the same per-channel tolerance for the count and its illustration.
pub fn differs(a: u16, b: u16) -> bool {
    [0, 5, 10]
        .into_iter()
        .any(|shift| ((a >> shift) & 31u16).abs_diff((b >> shift) & 31u16) > 1)
}

/// The pixels of `after` where it differs from `before` in red, the rest
/// dark: where to look.
pub fn difference(before: &Frame, after: &Frame) -> Box<Frame> {
    let mut out = Box::new(*after);
    for (pixel, was) in out.iter_mut().zip(before) {
        *pixel = if !differs(*pixel, *was) {
            *pixel >> 2 & 0b00111_00111_00111
        } else {
            31
        };
    }
    out
}

/// `count` frames of `total`, evenly apart, the last among them.
pub fn evenly(count: usize, total: usize) -> Vec<usize> {
    let count = count.min(total);
    (1..=count).map(|i| i * total / count).collect()
}

pub fn write(path: &Path, pictures: &[(usize, Box<Frame>)]) -> Result<(), String> {
    let across = pictures.len().clamp(1, ACROSS);
    let (wide, high) = (WIDTH * SCALE + GAP, HEIGHT * SCALE + LABEL + GAP);
    let width = across * wide + GAP;
    let height = pictures.len().div_ceil(across) * high + GAP;
    let mut data: Vec<u8> = BEHIND.repeat(width * height);
    let mut dot = |x: usize, y: usize, colour: [u8; 3]| {
        data[3 * (y * width + x)..][..3].copy_from_slice(&colour);
    };
    for (i, (number, picture)) in pictures.iter().enumerate() {
        let (left, top) = (GAP + i % across * wide, GAP + i / across * high);
        for (n, digit) in number.to_string().bytes().enumerate() {
            let shape = DIGITS[usize::from(digit - b'0')];
            for bit in (0..15).filter(|bit| shape >> (14 - bit) & 1 == 1) {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    dot(left + 8 * n + bit % 3 * 2 + dx, top + bit / 3 * 2 + dy, INK);
                }
            }
        }
        for y in 0..HEIGHT * SCALE {
            for x in 0..WIDTH * SCALE {
                let pixel = picture[y / SCALE * WIDTH + x / SCALE];
                dot(left + x, top + LABEL + y, rgb(pixel));
            }
        }
    }
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut png = png::Encoder::new(std::io::BufWriter::new(file), width as u32, height as u32);
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    png.write_header()
        .and_then(|mut to| to.write_image_data(&data))
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_frame_is_always_looked_at() {
        assert_eq!(evenly(6, 60), [10, 20, 30, 40, 50, 60]);
        assert_eq!(evenly(6, 4), [1, 2, 3, 4]);
        assert_eq!(evenly(3, 100), [33, 66, 100]);
        assert!(evenly(3, 0).is_empty());
    }

    #[test]
    fn a_difference_is_red_and_the_rest_dark() {
        let before = [0x7fff; WIDTH * HEIGHT];
        let mut after = before;
        after[5] = 0;
        after[6] -= 1;
        let shown = difference(&before, &after);
        assert_eq!(rgb(shown[5]), [255, 0, 0]);
        assert_eq!(rgb(shown[6]), [57, 57, 57]);
    }
}
