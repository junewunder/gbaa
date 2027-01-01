//! The guest's memory for checking: flat RAM and ROM, nothing behind the
//! I/O registers, and an undo log so that a run costs only what it wrote.

use crate::inputs::Rng;
use crate::value::W;
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
/// a cartridge has to save in and its clock, whose are halves where any
/// other program has code. It sees every access.
pub fn device(a: u32, w: W) -> bool {
    let all = [0x0400_0000..0x0400_0400, 0x0e00_0000..0x0e01_0000];
    all.iter().any(|r| r.contains(&a)) || w == W::H && (0x0800_00c4..0x0800_00ca).contains(&a)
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

#[derive(Clone)]
pub struct Mem {
    pub ram: Vec<Vec<u8>>,
    pub rom: &'static [u8],
    /// Bytes anywhere else that were written: a wild pointer still behaves
    /// the same for both sides.
    pub wild: HashMap<u32, u8>,
    pub undo: Vec<(u32, u8)>,
    /// Loaded addresses since the last reset, if asked for.
    pub loads: Option<Vec<(u32, W)>>,
    /// The accesses to devices that are still to be looked at.
    pub touches: Vec<Touch>,
    pub salt: u32,
    /// Words nobody is to use while there are any, and whether someone did.
    pub shut: BTreeSet<u32>,
    pub touched: bool,
    /// Whether a run of the tree went from one thing to elsewhere than where
    /// the machine has it from there: an index past what it goes into.
    pub astray: bool,
    /// Loads and bytes stored so far, over all runs, with what else costs
    /// as much as one, and how many of them there may be: what a function's
    /// check costs, whatever the clock says.
    pub work: u64,
    pub most: u64,
}

impl Mem {
    pub fn new(rom: &'static [u8]) -> Mem {
        Mem {
            ram: REGIONS.iter().map(|r| noise(r.0, r.1)).collect(),
            rom,
            wild: HashMap::new(),
            undo: vec![],
            loads: None,
            touches: vec![],
            salt: 0,
            shut: BTreeSet::new(),
            touched: false,
            astray: false,
            work: 0,
            most: u64::MAX,
        }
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
    pub fn put(&mut self, a: u32, v: u8) {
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
        (0..w.bytes()).fold(0, |s, i| {
            s | (self.get(a.wrapping_add(i)) as u32) << (8 * i)
        })
    }
    fn touch(&mut self, w: W, at: u32, put: Option<u32>) {
        if device(at, w) {
            let undo = self.undo.len();
            self.touches.push(Touch { at, w, put, undo });
        }
    }
    /// What `f` does, which isn't the function's own doing.
    pub fn aside<R>(&mut self, f: impl FnOnce(&mut Mem) -> R) -> R {
        let n = self.touches.len();
        let r = f(self);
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
