//! A call through a pointer: every function can be called in one shape, by
//! the registers it takes and gives. Only who calls by an address sees them.

use crate::{Exit, Game, JUNK, enter};

/// Where a value is between a function and who calls it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[rustfmt::skip]
pub enum Reg { R0, R1, R2, R3, R4, R5, R6, R7, R8, R9, R10, R11, R12, FlagN, FlagZ, FlagC, FlagV }
pub use Reg::*;

/// What a call to the function at `f` passes, and then what it gives back.
/// The arguments past the fourth are on the stack.
#[derive(Clone, Debug)]
pub struct Regs {
    f: u32,
    has: u32,
    x: [u32; 17],
}

impl Regs {
    pub fn new(f: u32, passed: &[(Reg, u32)]) -> Self {
        let mut r = Regs {
            f,
            has: 0,
            x: [u32::from_le_bytes(JUNK); 17],
        };
        r.set(passed);
        r
    }
    fn set(&mut self, to: &[(Reg, u32)]) {
        for &(at, x) in to {
            self.x[at as usize] = x;
            self.has |= 1 << at as u32;
        }
    }
    /// What is there, if someone put it there.
    pub fn get(&self, at: Reg) -> Option<u32> {
        (self.has >> at as u32 & 1 != 0).then(|| self.x[at as usize])
    }
    /// What the function takes in `at`. C's own four come unset from who
    /// knows of fewer arguments; any other it must have been told.
    pub fn takes(&self, at: Reg) -> u32 {
        match self.get(at) {
            None if at as u32 > 3 => unpassed(self.f, at),
            _ => self.x[at as usize],
        }
    }
    /// The function is done, and gives this; nothing else is left.
    pub fn gives(&mut self, all: &[(Reg, u32)]) {
        self.has = 0;
        self.set(all);
    }
}

/// Stands where a call of the function at `f` has nothing for `at`.
pub fn unpassed<T>(f: u32, at: Reg) -> T {
    panic!("{f:#x} reads {at:?}, and its caller passes none")
}

/// A function by what it takes and gives in registers.
pub type Function = fn(&mut Regs, &mut Game) -> Result<(), Exit>;
/// One, and its address.
pub type Entry = (u32, Function);

/// Calls the function at `f` by the registers it takes and gives:
/// `let [v1, v2] = call_with(p, [(R0, a), (R4, b)], [R0, R4], g)?;`
pub fn call_with<const P: usize, const N: usize>(
    f: u32,
    passed: [(Reg, u32); P],
    wanted: [Reg; N],
    g: &mut Game,
) -> Result<[u32; N], Exit> {
    let mut r = Regs::new(f, &passed);
    enter(f, &mut r, g)?;
    Ok(wanted.map(|at| match r.get(at) {
        Some(x) => x,
        None => panic!("{f:#x} leaves nothing in {at:?}, and its caller reads it"),
    }))
}
