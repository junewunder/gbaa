//! The guest's memory for checking: flat RAM and ROM, nothing behind the
//! I/O registers, and an undo log so that a run costs only what it wrote.

use crate::value::W;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The regions held as arrays: start, size.
pub const REGIONS: [(u32, u32); 6] = [
    (0x0200_0000, 0x40000),
    (0x0300_0000, 0x8000),
    (0x0400_0000, 0x400),
    (0x0500_0000, 0x400),
    (0x0600_0000, 0x18000),
    (0x0700_0000, 0x400),
];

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
    pub salt: u32,
    /// Something outside the regions was read or written.
    pub strayed: std::cell::Cell<bool>,
}

impl Mem {
    pub fn new(rom: &'static [u8]) -> Mem {
        Mem {
            ram: REGIONS.iter().map(|r| vec![0; r.1 as usize]).collect(),
            rom,
            wild: HashMap::new(),
            undo: vec![],
            loads: None,
            salt: 0,
            strayed: Default::default(),
        }
    }
    fn at(a: u32) -> Option<(usize, usize)> {
        let i = match a >> 24 {
            2 => 0,
            3 => 1,
            4 => 2,
            5 => 3,
            6 => 4,
            7 => 5,
            _ => return None,
        };
        let o = a - REGIONS[i].0;
        (o < REGIONS[i].1).then_some((i, o as usize))
    }
    pub fn get(&self, a: u32) -> u8 {
        if let Some((i, o)) = Mem::at(a) {
            return self.ram[i][o];
        }
        if (0x0800_0000..0x0a00_0000).contains(&a) {
            return self
                .rom
                .get((a - 0x0800_0000) as usize)
                .copied()
                .unwrap_or_else(|| {
                    self.strayed.set(true);
                    0
                });
        }
        self.strayed.set(true);
        self.wild.get(&a).copied().unwrap_or_else(|| {
            // Something steady that isn't all zeros.
            ((a ^ self.salt).wrapping_mul(0x9e37_79b1) >> 27) as u8
        })
    }
    pub fn put(&mut self, a: u32, v: u8) {
        let old = self.get(a);
        if (0x0800_0000..0x0a00_0000).contains(&a) {
            self.strayed.set(true);
            return;
        }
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
        if let Some(l) = &mut self.loads {
            l.push((a, w));
        }
        (0..w.bytes()).fold(0, |s, i| {
            s | (self.get(a.wrapping_add(i)) as u32) << (8 * i)
        })
    }
    pub fn store(&mut self, w: W, a: u32, v: u32) {
        let a = a & !(w.bytes() - 1);
        for i in 0..w.bytes() {
            self.put(a.wrapping_add(i), (v >> (8 * i)) as u8);
        }
    }
    pub fn reset(&mut self) {
        while let Some((a, v)) = self.undo.pop() {
            match Mem::at(a) {
                Some((i, o)) => self.ram[i][o] = v,
                None => {
                    self.wild.insert(a, v);
                }
            }
        }
    }
    /// What changed since the start, outside `skip`: address and byte.
    /// Since `from` writes ago.
    pub fn changed(&self, from: usize, skip: &std::ops::Range<u32>) -> BTreeMap<u32, u8> {
        let mut first: BTreeMap<u32, u8> = BTreeMap::new();
        for &(a, old) in &self.undo[from..] {
            first.entry(a).or_insert(old);
        }
        let at: BTreeSet<u32> = first.keys().copied().collect();
        at.into_iter()
            .filter(|a| !skip.contains(a))
            .map(|a| (a, self.get(a)))
            .filter(|(a, v)| first[a] != *v)
            .collect()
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
