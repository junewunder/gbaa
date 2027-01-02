//! The evidence's pictures: a screen with its marks, and sheets.

use super::look::{CLEAR, Rect, Tile};
use super::sets::Image;
use crate::sheet::rgb;
use runtime::platform::{Frame, HEIGHT, WIDTH};
use std::collections::BTreeMap;
use std::io::BufWriter;
use std::path::Path;

const SCALE: usize = 2;
const MARK: [u8; 3] = [255, 0, 255];
/// Behind a sheet's sprites, and where no tile was seen.
const BEHIND: [u8; 3] = [96, 104, 112];
const UNSEEN: [u8; 3] = [48, 48, 56];
/// A sheet's least width, and tiles across a sheet of tiles.
const SHEET: usize = 480;
const ACROSS: usize = 32;
const GAP: usize = 4;

/// An RGB picture to draw on.
pub struct Canvas {
    wide: usize,
    high: usize,
    data: Vec<[u8; 3]>,
}

impl Canvas {
    fn new(wide: usize, high: usize, colour: [u8; 3]) -> Canvas {
        Canvas {
            wide,
            high,
            data: vec![colour; wide * high],
        }
    }

    fn put(&mut self, x: usize, y: usize, colour: [u8; 3]) {
        self.data[y * self.wide + x] = colour;
    }

    /// As a PNG, of its own palette where 256 colours do.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let mut colours: BTreeMap<[u8; 3], u8> = BTreeMap::new();
        for pixel in &self.data {
            let n = colours.len();
            if n <= 256 && !colours.contains_key(pixel) {
                colours.insert(*pixel, n as u8);
            }
        }
        let file = std::fs::File::create(path).map_err(|e| fail(&e))?;
        let (wide, high) = ((self.wide * SCALE) as u32, (self.high * SCALE) as u32);
        let mut png = png::Encoder::new(BufWriter::new(file), wide, high);
        let few = colours.len() <= 256;
        let mut data = Vec::new();
        for row in self.data.chunks(self.wide) {
            let mut line = Vec::new();
            for pixel in row.iter().flat_map(|p| [p; SCALE]) {
                match few {
                    true => line.push(colours[pixel]),
                    false => line.extend(pixel),
                }
            }
            for _ in 0..SCALE {
                data.extend(&line);
            }
        }
        if few {
            let mut palette: Vec<([u8; 3], u8)> = colours.into_iter().collect();
            palette.sort_by_key(|(_, n)| *n);
            png.set_color(png::ColorType::Indexed);
            png.set_palette(palette.into_iter().flat_map(|(c, _)| c).collect::<Vec<_>>());
        } else {
            png.set_color(png::ColorType::Rgb);
        }
        png.set_depth(png::BitDepth::Eight);
        png.write_header()
            .and_then(|mut to| to.write_image_data(&data))
            .map_err(|e| fail(&e))
    }
}

/// The screen with a line around what the boxes cover.
pub fn screen(image: &Frame, boxes: &[Rect]) -> Canvas {
    let mut canvas = Canvas::new(WIDTH, HEIGHT, MARK);
    let mut inside = vec![false; WIDTH * HEIGHT];
    for b in boxes {
        for y in b.1.max(0)..b.3.min(HEIGHT as i32) {
            for x in b.0.max(0)..b.2.min(WIDTH as i32) {
                inside[y as usize * WIDTH + x as usize] = true;
            }
        }
    }
    let marked = |x: usize, y: usize| {
        if inside[y * WIDTH + x] {
            return false;
        }
        let near = |a: usize, most: usize| a.saturating_sub(1)..(a + 2).min(most);
        near(y, HEIGHT).any(|y| near(x, WIDTH).any(|x| inside[y * WIDTH + x]))
    };
    for (i, pixel) in image.iter().enumerate() {
        let (x, y) = (i % WIDTH, i / WIDTH);
        if !marked(x, y) {
            canvas.put(x, y, rgb(*pixel));
        }
    }
    canvas
}

/// Looks side by side, in rows, and how many each row has.
pub fn looks(looks: &[&Image]) -> (Canvas, Vec<usize>) {
    let wide = looks.iter().map(|l| l.wide + 2 * GAP).max().unwrap_or(1);
    let wide = wide.max(SHEET);
    // (left, top) of each.
    let (mut places, mut rows) = (Vec::new(), vec![0]);
    let (mut x, mut y, mut high) = (GAP, GAP, 0);
    for look in looks {
        if x + look.wide + GAP > wide {
            (x, y, high) = (GAP, y + high + GAP, 0);
            rows.push(0);
        }
        places.push((x, y));
        *rows.last_mut().expect("one") += 1;
        x += look.wide + GAP;
        high = high.max(look.high);
    }
    let mut canvas = Canvas::new(wide, y + high + GAP, BEHIND);
    for (look, (left, top)) in looks.iter().zip(places) {
        for (i, pixel) in look.pixels.iter().enumerate() {
            if *pixel != CLEAR {
                canvas.put(left + i % look.wide, top + i / look.wide, rgb(*pixel));
            }
        }
    }
    (canvas, rows)
}

/// Tiles by their place in their data, in rows of [`ACROSS`].
pub fn tiles(tiles: &[(usize, &Tile)]) -> Canvas {
    let most = tiles.iter().map(|(n, _)| *n).max().unwrap_or(0);
    let mut canvas = Canvas::new(8 * ACROSS, 8 * (most / ACROSS + 1), UNSEEN);
    for (n, tile) in tiles {
        for (i, pixel) in tile.pixels.iter().enumerate() {
            let (x, y) = (n % ACROSS * 8 + i % 8, n / ACROSS * 8 + i / 8);
            let colour = if *pixel == CLEAR { BEHIND } else { rgb(*pixel) };
            canvas.put(x, y, colour);
        }
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_goes_around_all_the_boxes_and_not_between_them() {
        let image = [0; WIDTH * HEIGHT];
        let canvas = screen(&image, &[Rect(8, 8, 16, 16), Rect(16, 8, 24, 16)]);
        let at = |x: usize, y: usize| canvas.data[y * WIDTH + x] == MARK;
        assert!(at(7, 7) && at(24, 16) && at(15, 7));
        assert!(!at(15, 12) && !at(16, 12) && !at(6, 7));
        // One that fills the screen has no line.
        let canvas = screen(&image, &[Rect(-4, 0, 300, 160)]);
        assert!(!canvas.data.contains(&MARK));
    }

    #[test]
    fn looks_that_do_not_fit_go_to_the_next_row() {
        let look = || Image {
            wide: 200,
            high: 10,
            pixels: vec![CLEAR; 2000],
        };
        let all = [look(), look(), look()];
        let (canvas, rows) = looks(&all.iter().collect::<Vec<_>>());
        assert_eq!(rows, [2, 1]);
        assert_eq!((canvas.wide, canvas.high), (SHEET, 3 * GAP + 20));
    }
}
