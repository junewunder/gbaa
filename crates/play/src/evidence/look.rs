//! What is on the screen at a frame's end, and whose it is: the picture a
//! function gets, every look of each kind of object, and the tiles of each
//! background.

use super::program::NONE;
use super::sets::Image;
use super::shadow::Src;
use super::watch::{Object, Recorder, When};
use crate::game::Game;
use runtime::platform::{Frame, HEIGHT, WIDTH};
use runtime::video::Video;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// Frames a function may wait for a better picture than its first.
const PATIENCE: u32 = 600;
/// Looks kept of one kind of object.
const LOOKS: usize = 120;
/// A scene's frame that gets a picture though the scene may end before others.
const SOON: u32 = 8;
/// How often the tiles for the backgrounds' sheets are looked at, in frames.
const BACKGROUNDS: u32 = 4;
/// Transparent, in a [`Look`].
pub const CLEAR: u16 = 0x8000;
const OBJ_VRAM: usize = 0x1_0000;
/// A sprite's width and height by its shape and size bits.
pub const SIZES: [[(usize, usize); 4]; 3] = [
    [(8, 8), (16, 16), (32, 32), (64, 64)],
    [(16, 8), (32, 8), (32, 16), (64, 32)],
    [(8, 16), (8, 32), (16, 32), (32, 64)],
];

/// A box on the screen: left, top, right, bottom, the last two outside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rect(pub i32, pub i32, pub i32, pub i32);

impl Rect {
    fn with(self, other: Rect) -> Rect {
        Rect(
            self.0.min(other.0),
            self.1.min(other.1),
            self.2.max(other.2),
            self.3.max(other.3),
        )
    }

    fn shown(self) -> bool {
        self.0 < WIDTH as i32 && self.1 < HEIGHT as i32 && self.2 > 0 && self.3 > 0
    }

    fn whole(self) -> bool {
        self.0 >= 0 && self.1 >= 0 && self.2 <= WIDTH as i32 && self.3 <= HEIGHT as i32
    }

    /// Off the screen's edges too: a game leaves out an object's sprites
    /// that are past them.
    fn inside(self) -> bool {
        self.0 > 0 && self.1 > 0 && self.2 < WIDTH as i32 && self.3 < HEIGHT as i32
    }
}

/// What a picture marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Marks {
    /// The object the function ran for.
    Object(Object),
    /// What the function had drawn with no object running.
    Drawn(u16),
    /// Background tiles it had loaded or placed.
    Background(u16),
}

pub struct Picture {
    pub when: When,
    pub marks: Marks,
    pub boxes: Vec<Rect>,
    pub image: Arc<Frame>,
    /// How good it is, of 3: 1 is a screen in a fade, 2 has the marked part
    /// over the edge.
    pub quality: u8,
}

/// One way a kind of object, or a function, looked.
pub struct Look {
    pub first: When,
    pub image: Image,
    /// Where its tiles came from.
    pub from: BTreeSet<Src>,
    /// Its colours are the ROM's, not in a fade.
    pub clear: bool,
}

/// A scene's picture.
#[derive(Clone)]
pub struct Shot {
    pub case: u16,
    pub frame: u32,
    pub image: Arc<Frame>,
    pub fading: bool,
}

/// Whose a sprite is, for the sheets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Owner {
    Kind(u16),
    Function(u16),
}

#[derive(Clone)]
pub struct Tile {
    pub pixels: [u16; 64],
    pub clear: bool,
}

#[derive(Default)]
pub struct Looks {
    pub pictures: HashMap<u16, Arc<Picture>>,
    pub looks: BTreeMap<Owner, BTreeMap<Vec<Src>, Look>>,
    /// Background tiles by where they came from, and the frames each scene
    /// was seen for.
    pub tiles: BTreeMap<Src, Tile>,
    pub scenes: BTreeMap<u32, Vec<Shot>>,
    pub scene_frames: BTreeMap<u32, u32>,
    /// The recorder's contexts whose functions all need no picture any more.
    settled: HashSet<u32>,
    /// The frames in which each function had something to show, and the last.
    shown: HashMap<u16, (u32, u32)>,
}

/// A sprite on the screen.
struct Sprite {
    at: Rect,
    tile: usize,
    /// Tiles across.
    across: usize,
    deep: bool,
    bank: usize,
    flip: (bool, bool),
    affine: bool,
    by: u32,
}

fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn sprites(v: &Video, shadow: &super::shadow::Shadow) -> Vec<Sprite> {
    let mut out = Vec::new();
    if v.dispcnt.0 & runtime::ppu::dispcnt::OBJ == 0 {
        return out;
    }
    for i in 0..128 {
        let [a, b, c] = [0, 2, 4].map(|n| half(&v.oam, 8 * i + n));
        let affine = a >> 8 & 1 == 1;
        let (shape, mode) = (usize::from(a >> 14), a >> 10 & 3);
        // Hidden, or a hole in a window.
        if !affine && a >> 9 & 1 == 1 || shape == 3 || mode >= 2 {
            continue;
        }
        let (w, h) = SIZES[shape][usize::from(b >> 14)];
        let double = if affine && a >> 9 & 1 == 1 { 2 } else { 1 };
        let x = i32::from(b & 0x1ff);
        let x = if x >= WIDTH as i32 { x - 512 } else { x };
        let y = i32::from(a & 0xff);
        let y = if y >= HEIGHT as i32 { y - 256 } else { y };
        let at = Rect(x, y, x + (w * double) as i32, y + (h * double) as i32);
        if !at.shown() {
            continue;
        }
        out.push(Sprite {
            at,
            tile: usize::from(c & 0x3ff),
            across: w / 8,
            deep: a >> 13 & 1 == 1,
            bank: usize::from(c >> 12),
            flip: (!affine && b >> 12 & 1 == 1, !affine && b >> 13 & 1 == 1),
            affine,
            by: shadow.by(0x0700_0000 + 8 * i as u32),
        });
    }
    out
}

/// Where tile `n` across and down a sprite is, in VRAM.
fn tile_at(v: &Video, s: &Sprite, column: usize, row: usize) -> usize {
    let units = if s.deep { 2 } else { 1 };
    let along = match v.dispcnt.0 & runtime::ppu::dispcnt::OBJ_1D {
        0 => 32 * row + units * column,
        _ => units * (s.across * row + column),
    };
    OBJ_VRAM + (s.tile + along) % 1024 * 32
}

/// The colour number of a tile's pixel.
fn dot(vram: &[u8], tile: usize, deep: bool, x: usize, y: usize) -> usize {
    if deep {
        return usize::from(vram.get(tile + 8 * y + x).copied().unwrap_or(0));
    }
    let two = vram.get(tile + 4 * y + x / 2).copied().unwrap_or(0);
    usize::from(two >> (4 * (x & 1)) & 15)
}

/// Whether most of the colours at these places in palette memory, those that
/// aren't black, are still as the ROM has them. A fade that the game works out
/// by itself changes them.
fn clear(r: &Recorder, v: &Video, places: impl Iterator<Item = usize>) -> bool {
    let (mut clean, mut all) = (0, 0);
    for at in places {
        let colour = half(&v.palette, at);
        if colour == 0 {
            continue;
        }
        let src = r.shadow.src(0x0500_0000 + at as u32);
        all += 1;
        clean += usize::from(src.known() && (src.packed() || r.in_rom(src.rom) == Some(colour)));
    }
    2 * clean > all
}

/// A screen that is dark or bright on its way in or out, or off.
fn faded(r: &Recorder, v: &Video) -> bool {
    v.dispcnt.0 & runtime::ppu::dispcnt::FORCED_BLANK != 0
        || v.bldcnt >> 7 & 1 == 1 && v.bldy & 31 > 0
        || !clear(r, v, (0..0x400).step_by(2))
}

impl Looks {
    /// Look at the frame that `r` has just played.
    pub fn frame(&mut self, r: &Recorder, game: &mut Game) {
        let picture: Arc<Frame> = Arc::from(game.platform.picture.clone());
        let v = &game.bus.video;
        let scene = self.scene_frames.entry(r.now.scene).or_default();
        *scene += 1;
        let fading = faded(r, v);
        if *scene == SOON || *scene % 60 == 30 {
            let all = self.scenes.entry(r.now.scene).or_default();
            all.push(Shot {
                case: r.now.case,
                frame: r.now.frame,
                image: picture.clone(),
                fading,
            });
        }
        let sprites = sprites(v, &r.shadow);
        self.sprites(r, v, &sprites);
        let mut of: BTreeMap<Marks, Vec<Rect>> = BTreeMap::new();
        for s in &sprites {
            let marks = match r.object(s.by) {
                Some(object) => vec![Marks::Object(object)],
                None => r.chain(s.by).into_iter().map(Marks::Drawn).collect(),
            };
            for m in marks {
                of.entry(m).or_default().push(s.at);
            }
        }
        let mut offers: Vec<(u16, Marks)> = Vec::new();
        // What ran in a frame shows in the next.
        for (&f, objects) in r.ran.iter().flatten() {
            let object = objects.iter().flatten().map(|o| Marks::Object(*o));
            offers.extend(object.map(|m| (f, m)));
        }
        offers.extend(of.keys().filter_map(|m| match m {
            Marks::Drawn(f) => Some((*f, *m)),
            _ => None,
        }));
        for (f, marks) in offers {
            let Some(boxes) = of.get(&marks) else {
                continue;
            };
            if self.wants(f, r.now.frame) {
                let all = boxes.iter().copied().reduce(Rect::with).expect("one");
                let quality = match (fading, all.whole()) {
                    (true, _) => 1,
                    (false, false) => 2,
                    (false, true) => 3,
                };
                self.offer(f, r.now, marks, boxes, &picture, quality);
            }
        }
        self.backgrounds(r, v, &picture, fading);
    }

    /// Whether `f` can have no better picture any more.
    fn done(&self, f: u16) -> bool {
        let waited = self.shown.get(&f).is_some_and(|(n, _)| *n >= PATIENCE);
        let has = self.pictures.get(&f);
        f == NONE || has.is_some_and(|p| waited || p.quality == 3)
    }

    /// Whether to offer `f`, which has something to show, a picture.
    fn wants(&mut self, f: u16, now: u32) -> bool {
        let (frames, last) = self.shown.entry(f).or_default();
        *frames += u32::from(*last != now);
        *last = now;
        !self.done(f)
    }

    fn offer(
        &mut self,
        f: u16,
        when: When,
        marks: Marks,
        boxes: &[Rect],
        image: &Arc<Frame>,
        quality: u8,
    ) {
        if self.pictures.get(&f).is_some_and(|p| p.quality >= quality) {
            return;
        }
        let picture = Picture {
            when,
            marks,
            boxes: boxes.to_vec(),
            image: image.clone(),
            quality,
        };
        self.pictures.insert(f, Arc::new(picture));
    }

    /// Keep each new way an object's sprites look.
    fn sprites(&mut self, r: &Recorder, v: &Video, sprites: &[Sprite]) {
        let mut groups: BTreeMap<(Owner, u8), Vec<&Sprite>> = BTreeMap::new();
        for s in sprites {
            let owner = match r.object(s.by) {
                Some(o) => (Owner::Kind(o.kind), o.slot),
                None => match r.chain(s.by).first() {
                    Some(f) => (Owner::Function(*f), 0),
                    None => continue,
                },
            };
            groups.entry(owner).or_default().push(s);
        }
        for ((owner, _), group) in groups {
            let all = group.iter().map(|s| s.at).reduce(Rect::with).expect("one");
            if !all.inside() || group.iter().any(|s| s.affine) {
                continue;
            }
            let src = |s: &Sprite| r.shadow.src((0x0600_0000 + tile_at(v, s, 0, 0)) as u32);
            let mut from: Vec<Src> = group.iter().map(|s| src(s)).collect();
            from.sort_unstable();
            from.dedup();
            let clear = group.iter().all(|s| {
                let bank = if s.deep { 0 } else { 32 * s.bank };
                clear(r, v, (2..32).step_by(2).map(|at| 0x200 + bank + at))
            });
            let looks = self.looks.entry(owner).or_default();
            let had = looks.get(&from);
            if had.is_some_and(|l| l.clear || !clear) || had.is_none() && looks.len() >= LOOKS {
                continue;
            }
            let first = had.map_or(r.now, |l| l.first);
            let (wide, high) = ((all.2 - all.0) as usize, (all.3 - all.1) as usize);
            let mut pixels = vec![CLEAR; wide * high];
            // The first sprites are in front.
            for s in group.iter().rev() {
                let (w, h) = ((s.at.2 - s.at.0) as usize, (s.at.3 - s.at.1) as usize);
                for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
                    let sx = if s.flip.0 { w - 1 - x } else { x };
                    let sy = if s.flip.1 { h - 1 - y } else { y };
                    let tile = tile_at(v, s, sx / 8, sy / 8);
                    let n = dot(&v.vram, tile, s.deep, sx % 8, sy % 8);
                    if n != 0 {
                        let bank = if s.deep { 0 } else { 16 * s.bank };
                        let to =
                            ((s.at.1 - all.1) as usize + y) * wide + (s.at.0 - all.0) as usize + x;
                        pixels[to] = half(&v.palette, 0x200 + 2 * (bank + n)) & 0x7fff;
                    }
                }
            }
            if pixels.iter().all(|p| *p == CLEAR) {
                continue;
            }
            let look = Look {
                first,
                image: Image { wide, high, pixels },
                from: from.iter().copied().collect(),
                clear,
            };
            looks.insert(from, look);
        }
    }

    /// Give who placed or loaded what the backgrounds show pictures, by every
    /// write of a map or a tile, and now and then keep the tiles.
    fn backgrounds(&mut self, r: &Recorder, v: &Video, image: &Arc<Frame>, fading: bool) {
        let (now, keep) = (r.now.frame, r.now.frame.is_multiple_of(BACKGROUNDS));
        // Of each context, the functions that could do with a picture.
        let mut chains: HashMap<u32, Vec<u16>> = HashMap::new();
        let mut boxes: HashMap<u16, BTreeSet<Rect>> = HashMap::new();
        let mode = v.dispcnt.mode();
        for n in 0..4 {
            let text = mode == 0 || mode == 1 && n < 2;
            if !text || v.dispcnt.0 >> (8 + n) & 1 == 0 {
                continue;
            }
            let bg = &v.bg[n];
            let cnt = usize::from(bg.cnt.0);
            let (tiles, maps) = ((cnt >> 2 & 3) * 0x4000, (cnt >> 8 & 31) * 0x800);
            let (deep, size) = (cnt >> 7 & 1 == 1, cnt >> 14);
            let (left, top) = (usize::from(bg.scroll_x), usize::from(bg.scroll_y));
            for (row, column) in (0..21).flat_map(|y| (0..31).map(move |x| (y, x))) {
                let (x, y) = (left / 8 + column, top / 8 + row);
                let across = if size & 1 == 1 { x / 32 % 2 } else { 0 };
                let down = if size & 2 == 2 { y / 32 % 2 } else { 0 };
                let block = across + down * (1 + (size & 1));
                let at = maps + 0x800 * block + 2 * (y % 32 * 32 + x % 32);
                if at + 1 >= OBJ_VRAM {
                    continue;
                }
                let entry = usize::from(half(&v.vram, at));
                let tile = tiles + (entry & 0x3ff) * if deep { 64 } else { 32 };
                if tile >= OBJ_VRAM {
                    continue;
                }
                let bank = if deep { 0 } else { 16 * (entry >> 12) };
                if keep {
                    self.tile(r, v, tile, deep, bank);
                }
                let (x, y) = (
                    (8 * column) as i32 - (left % 8) as i32,
                    (8 * row) as i32 - (top % 8) as i32,
                );
                let cell = Rect(x, y, x + 8, y + 8);
                if !cell.shown() {
                    continue;
                }
                let size = if deep { 64 } else { 32 };
                let halves = std::iter::once(at).chain((tile..tile + size).step_by(2));
                let mut last = None;
                let mut by: Vec<u32> = Vec::new();
                for at in halves.filter(|at| *at < OBJ_VRAM) {
                    let who = r.shadow.by(0x0600_0000 + at as u32);
                    if last.replace(who) != Some(who) && !self.settled.contains(&who) {
                        by.push(who);
                    }
                }
                if by.is_empty() || (0..64).all(|i| dot(&v.vram, tile, deep, i % 8, i / 8) == 0) {
                    continue;
                }
                for who in by {
                    let chain = chains.entry(who).or_insert_with(|| {
                        let mut chain = r.chain(who);
                        chain.retain(|f| !self.done(*f));
                        if chain.is_empty() {
                            self.settled.insert(who);
                        }
                        chain
                    });
                    for f in chain {
                        boxes.entry(*f).or_default().insert(cell);
                    }
                }
            }
        }
        for (f, cells) in boxes {
            if !self.wants(f, now) {
                continue;
            }
            let cells: Vec<Rect> = cells.into_iter().collect();
            let quality = if fading { 1 } else { 3 };
            self.offer(f, r.now, Marks::Background(f), &cells, image, quality);
        }
    }

    fn tile(&mut self, r: &Recorder, v: &Video, tile: usize, deep: bool, bank: usize) {
        let src = r.shadow.src(0x0600_0000 + tile as u32);
        let had = self.tiles.get(&src);
        if !src.known() || had.is_some_and(|t| t.clear) {
            return;
        }
        let clear = clear(r, v, (1..16).map(|n| 2 * (bank + n)));
        if had.is_some() && !clear {
            return;
        }
        let pixels = std::array::from_fn(|i| match dot(&v.vram, tile, deep, i % 8, i / 8) {
            0 => CLEAR,
            n => half(&v.palette, 2 * (bank + n)) & 0x7fff,
        });
        self.tiles.insert(src, Tile { pixels, clear });
    }
}
