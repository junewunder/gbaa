//! The guest's memory for checking: flat RAM and ROM, nothing behind the
//! I/O registers, and an undo log so that a run costs only what it wrote.

use crate::inputs::Rng;
use crate::value::W;
use armv4t::decode::{Instr, decode_arm, decode_thumb};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasher, Hasher};

/// Where runs have their stack: nothing else of a game is there, so what is
/// in it is a frame's.
pub const STACK: (u32, u32) = (0x0100_0000, 0x8000);

pub fn stack(a: u32) -> bool {
    a.wrapping_sub(STACK.0) < STACK.1
}

/// The address the machine has what is at `a` at: RAM and video memory are
/// there again and again.
pub fn real(a: u32) -> u32 {
    let o = a & 0x00ff_ffff;
    let o = match a >> 24 {
        2 => o & 0x3_ffff,
        3 => o & 0x7fff,
        5 | 7 => o & 0x3ff,
        6 if o & 0x1_8000 == 0x1_8000 => o & 0x1_7fff,
        6 => o & 0x1_ffff,
        _ => o,
    };
    a & 0xff00_0000 | o
}

/// Whether what is at `a` is a device's: a register of the console, or of what
/// a cartridge has to save in and its clock. Some of those are only halves:
/// any other program has code there, or nothing. It sees every access.
pub fn device(a: u32, w: W) -> bool {
    if !matches!(a >> 24, 4 | 8 | 0xd | 0xe) {
        return false;
    }
    let all = [
        0x0400_0000..0x0400_0400,
        // How the console has its own memory.
        0x0400_0800..0x0400_0804,
        0x0e00_0000..0x0e01_0000,
    ];
    // The clock, and EEPROM.
    let halves = [0x0800_00c4..0x0800_00ca, 0x0d00_0000..0x0e00_0000];
    all.iter().any(|r| r.contains(&a)) || w == W::H && halves.iter().any(|r| r.contains(&a))
}

/// An access to a [`device`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touch {
    pub at: u32,
    pub w: W,
    /// What it stores, if it does.
    pub put: Option<u32>,
    /// How many writes there were before it.
    pub undo: usize,
}

/// The regions held as arrays: start, size.
pub const REGIONS: [(u32, u32); 7] = [
    STACK,
    (0x0200_0000, 0x40000),
    (0x0300_0000, 0x8000),
    (0x0400_0000, 0x400),
    (0x0500_0000, 0x400),
    (0x0600_0000, 0x18000),
    (0x0700_0000, 0x400),
];

/// What is in `size` bytes at `at` before anything is put there: a word in
/// four is 0, one in four has small numbers, the others anything. What
/// reads the wrong place, or too little of it, shows.
fn noise(at: u32, size: u32) -> Vec<u8> {
    let mut r = Rng(at as u64);
    let word = |_| {
        let x = r.word();
        match r.below(4) {
            0 => 0,
            1 => x & 0x000f_000f,
            _ => x,
        }
        .to_le_bytes()
    };
    (0..size / 4).flat_map(word).collect()
}

/// Hashes addresses, and values of a function: nobody picks them to clash, and
/// there are very many. The order of such a map is never gone by.
#[derive(Clone, Copy, Default)]
pub struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u32(*b as u32));
    }
    fn write_u32(&mut self, x: u32) {
        let y = (self.0 ^ x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = y ^ y >> 32;
    }
    fn write_u8(&mut self, x: u8) {
        self.write_u32(x as u32);
    }
    fn write_usize(&mut self, x: usize) {
        self.write_u32(x as u32);
        if x >> 32 != 0 {
            self.write_u32((x >> 32) as u32);
        }
    }
}

impl BuildHasher for Quick {
    type Hasher = Quick;
    fn build_hasher(&self) -> Quick {
        Quick(0)
    }
}

fn decode(pc: u32, thumb: bool, raw: u32) -> Instr {
    match thumb {
        true => decode_thumb(raw as u16, pc),
        false => decode_arm(raw, pc),
    }
}

#[derive(Clone)]
pub struct Mem {
    pub ram: Vec<Vec<u8>>,
    pub rom: &'static [u8],
    /// Bytes anywhere else that were written: a wild pointer still behaves
    /// the same for both sides.
    pub wild: HashMap<u32, u8, Quick>,
    pub undo: Vec<(u32, u8)>,
    /// Loaded addresses since the last reset, if asked for.
    pub loads: Option<Vec<(u32, W)>>,
    /// The accesses to devices that are still to be looked at.
    pub touches: Vec<Touch>,
    /// Not 0: each load from a device gives something else than the last
    /// did, by this and by how many there were from its address, which are
    /// counted. What is there is a register's that stands still.
    pub fresh: u64,
    reads: HashMap<u32, u32, Quick>,
    /// How many they are in all.
    pub asked: u32,
    pub salt: u32,
    /// Words nobody is to use while there are any, and whether someone did.
    pub shut: BTreeSet<u32>,
    pub touched: bool,
    /// Whether a run of the tree went from one thing to elsewhere than where
    /// the machine has it from there: an index past what it goes into.
    pub astray: bool,
    /// An address, until ARM code loads or stores there by another register
    /// than sp.
    pub sought: Option<u32>,
    /// Loads and bytes stored so far, over all runs, with what else costs
    /// as much as one, and how many of them there may be: what a function's
    /// check costs, whatever the clock says.
    pub work: u64,
    pub most: u64,
    /// What ARM code decides by, if asked for.
    pub asks: Option<crate::lent::Asks>,
    /// What ARM code goes through, if asked for.
    pub steps: Option<crate::carried::Steps>,
    /// Code in work RAM, which stays as it is, and whether anything else was to
    /// be put there.
    pub code: std::ops::Range<u32>,
    pub over: bool,
    decoded: Decoded,
}

/// Instructions of the ROM, decoded, each at the place its address gives it:
/// (address and state, what it is, its bits). The ROM stays as it is, so
/// what was decoded for one function is right for any other.
#[derive(Clone)]
struct Decoded(Vec<(u32, Instr, u32)>);

const DECODED: usize = 1 << 13;

impl Mem {
    pub fn new(rom: &'static [u8]) -> Mem {
        Mem {
            ram: REGIONS.iter().map(|r| noise(r.0, r.1)).collect(),
            rom,
            wild: HashMap::default(),
            undo: vec![],
            loads: None,
            touches: vec![],
            fresh: 0,
            reads: HashMap::default(),
            asked: 0,
            salt: 0,
            shut: BTreeSet::new(),
            touched: false,
            astray: false,
            sought: None,
            work: 0,
            most: u64::MAX,
            asks: None,
            steps: None,
            code: 0..0,
            over: false,
            decoded: Decoded(vec![(u32::MAX, decode_thumb(0, 0), 0); DECODED]),
        }
    }
    /// As new, for another function: no verdict goes by which were checked
    /// before it, or how many at once. (What is in memory [`Mem::reset`]
    /// puts back after every run.)
    pub fn begin(&mut self) {
        debug_assert!(self.undo.is_empty() && self.wild.is_empty());
        self.reset();
        self.loads = None;
        self.asks = None;
        self.steps = None;
        self.code = 0..0;
        self.salt = 0;
        self.shut.clear();
        self.touched = false;
        self.astray = false;
        self.sought = None;
        self.work = 0;
        self.most = u64::MAX;
    }
    fn at(a: u32) -> Option<(usize, usize)> {
        let a = real(a);
        let i = (a >> 24).checked_sub(1)? as usize;
        if i >= REGIONS.len() {
            return None;
        }
        let o = a - REGIONS[i].0;
        (o < REGIONS[i].1).then_some((i, o as usize))
    }
    pub fn get(&self, a: u32) -> u8 {
        if let Some((i, o)) = Mem::at(a) {
            return self.ram[i][o];
        }
        if (0x0800_0000..0x0a00_0000).contains(&a) {
            let at = (a - 0x0800_0000) as usize;
            return self.rom.get(at).copied().unwrap_or(0);
        }
        self.wild.get(&a).copied().unwrap_or_else(|| {
            // Something steady that isn't all zeros.
            ((a ^ self.salt).wrapping_mul(0x9e37_79b1) >> 27) as u8
        })
    }
    /// What is at `a`, a multiple of its width: no thing of the machine's
    /// ends in the middle of a word.
    fn whole(&self, w: W, a: u32) -> u32 {
        let n = w.bytes() as usize;
        let has = match Mem::at(a) {
            Some((i, o)) => self.ram[i].get(o..o + n),
            None if matches!(a >> 24, 8 | 9) => {
                let o = (a - 0x0800_0000) as usize;
                self.rom.get(o..o + n)
            }
            None => None,
        };
        match has {
            Some(&[a]) => a as u32,
            Some(&[a, b]) => u16::from_le_bytes([a, b]) as u32,
            Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
            _ => (0..w.bytes()).fold(0, |s, i| {
                s | (self.get(a.wrapping_add(i)) as u32) << (8 * i)
            }),
        }
    }
    pub fn put(&mut self, a: u32, v: u8) {
        if self.code.contains(&real(a)) {
            // The same again is its copy being put there.
            self.over |= self.get(real(a)) != v;
            return;
        }
        let a = real(a);
        let old = self.get(a);
        if (0x0800_0000..0x0a00_0000).contains(&a) {
            return;
        }
        self.work += 1;
        self.touched |= stack(a) && self.shut.contains(&(a & !3));
        self.undo.push((a, old));
        match Mem::at(a) {
            Some((i, o)) => self.ram[i][o] = v,
            None => {
                self.wild.insert(a, v);
            }
        }
    }
    pub fn load(&mut self, w: W, a: u32) -> u32 {
        let a = a & !(w.bytes() - 1);
        self.work += 1;
        self.touched |= stack(a) && self.shut.contains(&(a & !3));
        if let Some(l) = &mut self.loads {
            l.push((a, w));
        }
        self.touch(w, a, None);
        let there = self.whole(w, a);
        match self.fresh != 0 && device(a, w) {
            true => self.next(w, a, there),
            false => there,
        }
    }
    /// The instruction at `pc`, and its bits. It counts as the two loads it
    /// takes: one to look at it, one to run it.
    pub fn fetch(&mut self, pc: u32, thumb: bool) -> (Instr, u32) {
        let (w, a) = match thumb {
            true => (W::H, pc & !1),
            false => (W::W, pc & !3),
        };
        if a >> 24 != 8 || device(a, w) {
            self.load(w, a);
            let raw = self.load(w, a);
            return (decode(pc, thumb, raw), raw);
        }
        self.work += 2;
        if let Some(l) = &mut self.loads {
            // Who asks what was loaded last counts these too.
            l.extend([(a, w); 2]);
        }
        // `pc` itself: an ARM one may be off its alignment.
        let key = pc << 1 | thumb as u32;
        let at = (pc >> 1) as usize % DECODED;
        let d = &mut self.decoded.0[at];
        if d.0 != key {
            let rom = &self.rom;
            let byte = |i| rom.get((a - 0x0800_0000 + i) as usize).copied();
            let raw = (0..w.bytes()).fold(0, |s, i| s | (byte(i).unwrap_or(0) as u32) << (8 * i));
            *d = (key, decode(pc, thumb, raw), raw);
        }
        (d.1, d.2)
    }
    /// Devices start over with what they give.
    pub fn forget_asked(&mut self) {
        self.reads.clear();
        self.asked = 0;
    }
    /// What a device gives this time where `there` is what it stands at.
    fn next(&mut self, w: W, a: u32, there: u32) -> u32 {
        let n = self.reads.entry(a).or_default();
        *n += 1;
        self.asked += 1;
        let mut r = Rng(self.fresh ^ (a as u64) << 32 ^ *n as u64);
        let x = match r.below(4) {
            0 => there,
            1 => there ^ 1 << r.below(8 * w.bytes() as usize),
            2 => r.word() % 16,
            _ => r.word(),
        };
        x & w.mask()
    }
    fn touch(&mut self, w: W, at: u32, put: Option<u32>) {
        if device(at, w) {
            let undo = self.undo.len();
            self.touches.push(Touch { at, w, put, undo });
        }
    }
    /// What `f` does, which isn't the function's own doing.
    pub fn aside<R>(&mut self, f: impl FnOnce(&mut Mem) -> R) -> R {
        let (n, fresh) = (self.touches.len(), std::mem::take(&mut self.fresh));
        let r = f(self);
        self.fresh = fresh;
        self.touches.truncate(n);
        r
    }
    /// What the CPU has in the register after its load: off its alignment
    /// a word or a half comes turned, and a half with its sign
    /// (`signed`) is the one byte there, with its.
    pub fn register(&mut self, w: W, a: u32, signed: bool) -> u32 {
        let v = self.load(w, a);
        match (w, a % w.bytes()) {
            (_, 0) => v,
            (W::H, _) if signed => (v >> 8) as i8 as i32 as u32,
            (_, n) => v.rotate_right(8 * n),
        }
    }
    /// A store off its alignment goes to the multiple below, as the CPU's.
    pub fn store(&mut self, w: W, a: u32, v: u32) {
        let a = a & !(w.bytes() - 1);
        self.touch(w, a, Some(v & w.mask()));
        for i in 0..w.bytes() {
            self.put(a.wrapping_add(i), (v >> (8 * i)) as u8);
        }
    }
    /// `x`, which is a word that nothing set.
    pub fn given(&mut self, x: u32) -> u32 {
        if let Some(s) = &mut self.steps {
            s.give(x);
        }
        x
    }
    /// Whether there was as much work as there may be.
    pub fn spent(&self) -> bool {
        self.work >= self.most
    }
    /// Takes back what was written since there were `n` writes.
    pub fn back(&mut self, n: usize) {
        while self.undo.len() > n {
            let (a, v) = self.undo.pop().unwrap();
            match Mem::at(a) {
                Some((i, o)) => self.ram[i][o] = v,
                None => {
                    self.wild.insert(a, v);
                }
            }
        }
    }
    pub fn reset(&mut self) {
        while let Some((a, v)) = self.undo.pop() {
            if let Some((i, o)) = Mem::at(a) {
                self.ram[i][o] = v;
            }
        }
        // Forgotten, not put back: what was there goes by the run's salt.
        self.wild.clear();
        self.touches.clear();
        self.fresh = 0;
        self.forget_asked();
    }
    /// What was written since `from` writes into the run, of what is asked
    /// for: address and byte, though it is what was there before.
    pub fn written(&self, from: usize, asked: impl Fn(u32) -> bool) -> BTreeMap<u32, u8> {
        let at = self.undo[from..].iter().map(|u| u.0);
        at.filter(|&a| asked(a)).map(|a| (a, self.get(a))).collect()
    }
}

impl armv4t::interp::Bus for Mem {
    fn load(&mut self, w: armv4t::sem::Width, a: u32) -> u32 {
        Mem::load(self, width(w), a)
    }
    fn store(&mut self, w: armv4t::sem::Width, a: u32, v: u32) {
        Mem::store(self, width(w), a, v);
    }
}

fn width(w: armv4t::sem::Width) -> W {
    match w {
        armv4t::sem::Width::Byte => W::B,
        armv4t::sem::Width::Half => W::H,
        armv4t::sem::Width::Word => W::W,
    }
}
