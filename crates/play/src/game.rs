//! One run of a game: a machine started from a file, driven frame by
//! frame, and what a watcher sees in it.

use crate::expr::{Condition, Memory, Place, name_at};
use codegen::names::SourceMap;
use runtime::debug::{Access, Debugger, Watch};
use runtime::platform::{AudioChunk, Frame, HEIGHT, Platform, WIDTH};
use runtime::{Machine, Timing};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The sound of a frame as `route-check --native` compares it: what the
/// FIFOs gave (A, B) at each pop, and the PSG's samples (left, right).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sound {
    pub fifo: Vec<(i8, i8)>,
    pub psg: Vec<(i16, i16)>,
}

/// The front end: this frame's keys in, the last picture out.
pub struct Pad {
    pub keys: u16,
    pub picture: Box<Frame>,
    /// The sound since it was last taken, for a watcher that sets this and
    /// takes it. Otherwise it is dropped.
    pub sound: Option<Sound>,
}

impl Default for Pad {
    fn default() -> Pad {
        Pad {
            keys: 0,
            picture: vec![0; WIDTH * HEIGHT]
                .into_boxed_slice()
                .try_into()
                .expect("a frame's size"),
            sound: None,
        }
    }
}

impl Platform for Pad {
    fn present(&mut self, frame: &Frame) {
        self.picture.copy_from_slice(frame);
    }

    fn keys(&mut self) -> u16 {
        self.keys
    }

    fn audio(&mut self, chunk: &AudioChunk<'_>) {
        if let Some(sound) = &mut self.sound {
            sound.fifo.extend_from_slice(chunk.fifo);
            sound.psg.extend_from_slice(chunk.psg);
        }
    }
}

pub type Game = Machine<Pad>;

impl Memory for Game {
    fn read8(&self, addr: u32) -> u8 {
        self.bus.read8(addr)
    }
}

/// A machine at reset, with mGBA's timing as every check runs
/// (docs/tools/commands.md), so a playthrough can be held against it.
pub fn boot(rom: Vec<u8>) -> Box<Game> {
    let mut game = Box::new(Machine::new(
        Box::leak(rom.into_boxed_slice()),
        Pad::default(),
    ));
    game.set_timing(Timing::Exact);
    game
}

pub fn load(game: &mut Game, state: &[u8]) -> Result<(), String> {
    if runtime::snap::is_ours(state) {
        game.load_state(state).map_err(|e| e.to_string())
    } else {
        game.load_mgba_state(state).map_err(|e| e.to_string())
    }
}

/// Put a cartridge save in, as a `.sav` beside the ROM is.
pub fn insert_save(game: &mut Game, sav: &[u8]) {
    let save = &mut game.bus.save;
    let n = sav.len().min(save.kind.file_size());
    save.data[..n].copy_from_slice(&sav[..n]);
    save.dirty = false;
}

pub fn state(game: &mut Game) -> Vec<u8> {
    let mut bytes = Vec::new();
    game.save_state(&mut |part| bytes.extend_from_slice(part));
    bytes
}

/// A picture's hash as `--hash` prints it: FNV-1a 64 over each pixel's two
/// little-endian bytes (desktop's `frame_hash`; that crate builds SDL).
pub fn hash(frame: &[u16]) -> u64 {
    extend_hash(0xcbf2_9ce4_8422_2325, frame)
}

/// Continue the hash over another picture in a sequence.
pub fn extend_hash(seed: u64, frame: &[u16]) -> u64 {
    frame
        .iter()
        .flat_map(|pixel| pixel.to_le_bytes())
        .fold(seed, |h, byte| {
            (h ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

/// What to look for while playing.
#[derive(Default)]
pub struct Asked {
    /// Variables whose every change is told.
    pub watch: Vec<String>,
    /// Variables whose writers are named.
    pub writes: Vec<String>,
    /// Functions whose calls are told, by key.
    pub calls: Vec<(u32, String)>,
    /// Keep the set of functions that ran.
    pub functions: bool,
    pub until: Option<Condition>,
}

impl Asked {
    fn needs_each_instruction(&self) -> bool {
        self.functions || !self.writes.is_empty() || !self.calls.is_empty()
    }
}

/// One function's stores to a watched variable.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Writer {
    pub times: u32,
    pub first_frame: usize,
    /// The last value it wrote, and where from.
    pub last: u32,
    pub at: u32,
}

/// What was seen.
#[derive(Default)]
pub struct Seen {
    /// (frame, variable, before, after)
    pub changes: Vec<(usize, String, String, String)>,
    /// By variable, then by the function that wrote.
    pub writers: BTreeMap<String, BTreeMap<String, Writer>>,
    /// (frame, function, r0-r3, caller)
    pub calls: Vec<(usize, String, [u32; 4], String)>,
    pub functions: BTreeSet<u32>,
    /// The frame the condition held after, counted from 1.
    pub met: Option<usize>,
}

struct Eyes<'a> {
    map: &'a SourceMap,
    asked: &'a Asked,
    entries: &'a HashSet<u32>,
    /// Each watched variable's bytes, found afresh at a frame's start.
    ranges: Vec<(u32, u32)>,
    pc: u32,
    frame: usize,
    seen: &'a mut Seen,
}

impl Watch for Eyes<'_> {
    fn access(&mut self, access: Access) {
        if !access.write {
            return;
        }
        for (i, &(at, size)) in self.ranges.iter().enumerate() {
            if access.addr >= at + size || access.addr + access.width <= at {
                continue;
            }
            let by = match name_at(self.map, self.pc) {
                Some(name) => name.split('+').next().unwrap_or(&name).to_string(),
                None => format!("{:#010x}", self.pc),
            };
            let of = self.seen.writers.entry(self.asked.writes[i].clone());
            let writer = of.or_default().entry(by).or_default();
            if writer.times == 0 {
                writer.first_frame = self.frame + 1;
            }
            writer.times += 1;
            writer.last = access.new;
            writer.at = self.pc;
        }
    }
}

impl Debugger<Pad> for Eyes<'_> {
    fn before(&mut self, game: &mut Game) {
        self.pc = game.cpu.pc;
        let key = self.pc & !1 | u32::from(game.cpu.thumb());
        if !self.entries.contains(&key) {
            return;
        }
        if self.asked.functions {
            self.seen.functions.insert(key);
        }
        if let Some((_, name)) = self.asked.calls.iter().find(|(of, _)| *of == key) {
            let r = game.cpu.r;
            let from = name_at(self.map, r[14]).unwrap_or_else(|| format!("{:#010x}", r[14]));
            self.seen
                .calls
                .push((self.frame + 1, name.clone(), [r[0], r[1], r[2], r[3]], from));
        }
    }

    fn watching(&self) -> bool {
        !self.ranges.is_empty()
    }

    fn after(&mut self, _: &mut Game) {}
}

/// Play `keys`, a frame each, then nothing for up to `wait` frames until
/// the condition holds. `picture` sees each frame, counted from 1. Answers
/// the keys of the frames that ran.
pub fn play(
    game: &mut Game,
    map: &SourceMap,
    keys: &[u16],
    wait: usize,
    asked: &Asked,
    mut picture: impl FnMut(usize, &Frame),
) -> Result<(Vec<u16>, Seen), String> {
    let mut seen = Seen::default();
    let entries: HashSet<u32> = if asked.functions {
        map.functions.keys().copied().collect()
    } else {
        asked.calls.iter().map(|(key, _)| *key).collect()
    };
    let shown = |game: &Game, text: &str| match Place::find(map, game, text) {
        Ok(place) => place.show(map, game),
        Err(why) => why,
    };
    let mut values: Vec<String> = asked.watch.iter().map(|text| shown(game, text)).collect();
    let wait = if asked.until.is_some() { wait } else { 0 };
    let mut ran = Vec::new();
    for (frame, held) in keys
        .iter()
        .copied()
        .chain(std::iter::repeat_n(0, wait))
        .enumerate()
    {
        game.platform.keys = held;
        if asked.needs_each_instruction() {
            let ranges = asked.writes.iter().map(|text| {
                Place::find(map, game, text)
                    .map_or((u32::MAX - 4, 0), |place| (place.addr, place.size))
            });
            let mut eyes = Eyes {
                map,
                asked,
                entries: &entries,
                ranges: ranges.collect(),
                pc: 0,
                frame,
                seen: &mut seen,
            };
            game.run_frame_debug(&mut eyes);
        } else {
            game.run_frame();
        }
        if let Some(fault) = &game.fault {
            return Err(format!(
                "the game stopped in frame {} of this step: {fault}. The step is not kept",
                frame + 1
            ));
        }
        ran.push(held);
        picture(frame + 1, &game.platform.picture);
        for (text, before) in asked.watch.iter().zip(&mut values) {
            let now = shown(game, text);
            if now != *before {
                let was = std::mem::replace(before, now.clone());
                seen.changes.push((frame + 1, text.clone(), was, now));
            }
        }
        if asked
            .until
            .as_ref()
            .is_some_and(|until| until.holds(map, game))
        {
            seen.met = Some(frame + 1);
            break;
        }
    }
    Ok((ran, seen))
}
