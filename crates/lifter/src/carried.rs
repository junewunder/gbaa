//! Whether what nothing set is only carried: bytes of the stack that the game
//! copies along with what is beside them, the padding of a struct or the rest
//! of a buffer, and that decide nothing. Runs of the code with other bytes
//! there are laid side by side, step by step, with the functions it calls:
//! what isn't the same in all of them has to be one of those bytes, as it was.

use crate::check::{Checker, Ran, Side};
use crate::inputs::{Input, Junk};
use crate::mem::{Mem, device, stack};
use crate::value::W;
use armv4t::decode::{Addr, AluOp, Cond, Instr, MemSize, MsrSrc, Offset, Operand2, Reg, Shift};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What is in place of each word that nothing set, one of these a run. No
/// byte is the same in the first two.
const FILLS: [Junk; 3] = [Junk::Drawn, Junk::Turned, Junk::Other];

/// How many instructions of a run are kept at most.
const MOST: usize = 100_000;

/// What a run of ARM code went through.
#[derive(Clone, Default)]
pub struct Steps {
    /// Each instruction, and what was in the registers before it.
    of: Vec<Step>,
    /// The words that nothing set, in the order they were given.
    given: Vec<u32>,
    /// There were more.
    over: bool,
}

#[derive(Clone)]
struct Step {
    pc: u32,
    i: Instr,
    /// The BIOS call it is.
    swi: Option<u8>,
    r: [u32; 15],
}

impl Steps {
    pub fn step(&mut self, pc: u32, r: &[u32; 15], i: Instr, swi: Option<u8>) {
        match self.of.len() < MOST {
            true => self.of.push(Step { pc, i, swi, r: *r }),
            false => self.over = true,
        }
    }

    pub fn give(&mut self, x: u32) {
        self.given.push(x);
    }
}

/// A byte in each of the runs.
type Byte = [u8; FILLS.len()];

/// The bytes that nothing set, each by its number.
struct Unset(HashMap<Byte, usize>);

impl Unset {
    /// `None` where the runs weren't given as many.
    fn of(all: &[Steps]) -> Option<Unset> {
        let n = all[0].given.len();
        if all.iter().any(|s| s.given.len() != n) {
            return None;
        }
        let word = |k: usize| std::array::from_fn(|f| all[f].given[k]);
        let bytes = (0..n).flat_map(|k| bytes(word(k)));
        let bytes = bytes.enumerate().filter(|(_, b)| other(b));
        Some(Unset(bytes.map(|(n, b)| (b, n)).collect()))
    }

    /// Whether each byte of a word is the same in all runs, or one of these.
    fn has(&self, x: [u32; FILLS.len()]) -> bool {
        !other(&x) || bytes(x).iter().all(|b| !other(b) || self.0.contains_key(b))
    }
}

fn other<T: PartialEq>(x: &[T]) -> bool {
    x.iter().any(|y| *y != x[0])
}

fn bytes(x: [u32; FILLS.len()]) -> [Byte; 4] {
    std::array::from_fn(|k| std::array::from_fn(|f| (x[f] >> (8 * k)) as u8))
}

/// The `k`th of each.
fn beside<T>(all: [&[T]; FILLS.len()], k: usize) -> [&T; FILLS.len()] {
    all.map(|s| &s[k])
}

/// Which registers an instruction that computes reads.
fn computes(i: &Instr) -> Vec<Reg> {
    match *i {
        Instr::Alu { op, rn, op2, .. } => {
            let mut of = match op2 {
                Operand2::Imm { .. } => vec![],
                Operand2::Reg { rm, .. } => vec![rm],
                Operand2::RegShiftReg { rm, rs, .. } => vec![rm, rs],
            };
            if !matches!(op, AluOp::Mov | AluOp::Mvn) {
                of.push(rn);
            }
            of
        }
        Instr::Mul { rm, rs, acc, .. } => [rm, rs].into_iter().chain(acc).collect(),
        Instr::MulLong {
            acc,
            rd_lo,
            rd_hi,
            rm,
            rs,
            ..
        } => match acc {
            true => vec![rm, rs, rd_lo, rd_hi],
            false => vec![rm, rs],
        },
        Instr::Msr {
            src: MsrSrc::Reg(rm),
            ..
        } => vec![rm],
        _ => vec![],
    }
}

/// Which registers say where it goes, or what memory it uses.
fn leads(i: &Instr) -> Vec<Reg> {
    match *i {
        Instr::Load { addr, .. } | Instr::Store { addr, .. } => match addr {
            Addr {
                rn,
                offset: Offset::Reg { rm, .. },
                ..
            } => vec![rn, rm],
            Addr { rn, .. } => vec![rn],
        },
        Instr::Block { rn, .. } | Instr::Swap { rn, .. } => vec![rn],
        Instr::Bx { rm, .. } => vec![rm],
        Instr::ThumbBlLo { .. } => vec![Reg::Lr],
        _ => vec![],
    }
}

/// How many registers a BIOS call goes by.
fn takes(swi: u8) -> usize {
    match swi {
        0 | 2 | 3 | 5 => 0,
        1 | 8 | 9 => 1,
        4 | 6 | 7 | 0xa | 0x11..=0x18 => 2,
        0xf => 4,
        _ => 3,
    }
}

/// The flags that were set by what nothing set.
#[derive(Clone, Copy, Default)]
struct Flags {
    /// Negative and zero, and carry and overflow.
    nz: bool,
    cv: bool,
}

impl Flags {
    fn told(self, c: Cond) -> bool {
        match c {
            Cond::Al | Cond::Nv => false,
            Cond::Eq | Cond::Ne | Cond::Mi | Cond::Pl => self.nz,
            Cond::Cs | Cond::Cc | Cond::Vs | Cond::Vc => self.cv,
            _ => self.nz || self.cv,
        }
    }

    /// After an instruction that reads what nothing set (`junk`), or doesn't.
    fn set(&mut self, i: &Instr, junk: bool) {
        match *i {
            Instr::Alu { op, s, op2, .. } => {
                let compares = matches!(op, AluOp::Tst | AluOp::Teq | AluOp::Cmp | AluOp::Cmn);
                if !s && !compares {
                    return;
                }
                let plain = match op2 {
                    Operand2::Imm { rotate, .. } => rotate == 0,
                    Operand2::Reg { shift, .. } => shift == Shift::Lsl(0),
                    Operand2::RegShiftReg { .. } => true,
                };
                let bits = matches!(
                    op,
                    AluOp::And
                        | AluOp::Eor
                        | AluOp::Tst
                        | AluOp::Teq
                        | AluOp::Orr
                        | AluOp::Mov
                        | AluOp::Bic
                        | AluOp::Mvn
                );
                self.nz = junk;
                // Those leave the overflow, and may leave the carry.
                self.cv = junk || self.cv && bits && plain;
            }
            Instr::Mul { s: true, .. } | Instr::MulLong { s: true, .. } => {
                self.nz = junk;
                self.cv |= junk;
            }
            Instr::Msr { .. } => self.nz |= junk,
            _ => {}
        }
    }
}

/// What nothing set, if all these runs of one input do the same but for
/// carrying it: no step of them compares it, computes with it, goes or looks
/// somewhere by it or gives it to a device.
fn alike(all: &[Steps]) -> Option<Unset> {
    let n = all[0].of.len();
    if all.iter().any(|s| s.over || s.of.len() != n) {
        return None;
    }
    let unset = Unset::of(all)?;
    let mut flags = Flags::default();
    for k in 0..n {
        let at = beside(std::array::from_fn(|f| &all[f].of[..]), k);
        let Step { pc, i, swi, .. } = at[0];
        if at.iter().any(|s| s.pc != *pc) {
            return None;
        }
        // The pc itself is the same.
        let reg = |r: usize| at.map(|s| s.r.get(r).copied().unwrap_or(*pc));
        let junk = |r: Reg| other(&reg(r as usize));
        // What the step before made of it shows here.
        if !(0..15).all(|r| unset.has(reg(r))) {
            return None;
        }
        if let Some(swi) = swi {
            if (0..takes(*swi)).any(|r| other(&reg(r))) {
                return None;
            }
            continue;
        }
        let carry = match i {
            Instr::Alu { op, op2, .. } => {
                let rrx = matches!(
                    op2,
                    Operand2::Reg {
                        shift: Shift::Rrx,
                        ..
                    }
                );
                rrx || matches!(op, AluOp::Adc | AluOp::Sbc | AluOp::Rsc)
            }
            Instr::Mrs { .. } => true,
            _ => false,
        };
        if flags.told(i.cond()) || carry && flags.cv || leads(i).into_iter().any(junk) {
            return None;
        }
        if to_device(i, &at[0].r).is_some_and(junk) {
            return None;
        }
        flags.set(i, computes(i).into_iter().any(junk));
    }
    Some(unset)
}

/// The register that `i` stores in a device, if it does.
fn to_device(i: &Instr, r: &[u32; 15]) -> Option<Reg> {
    let Instr::Store { size, rd, addr, .. } = *i else {
        return None;
    };
    let w = match size {
        MemSize::Word => W::W,
        MemSize::Half | MemSize::SignedHalf => W::H,
        _ => W::B,
    };
    let of = |x: Reg| r.get(x as usize).copied().unwrap_or(0);
    let at = match addr.offset {
        Offset::Imm(o) => of(addr.rn).wrapping_add(o as u32),
        Offset::Reg { rm, .. } => of(addr.rn).wrapping_add(of(rm)),
    };
    device(at, w).then_some(rd)
}

/// A run of the code on `i` with each of [`FILLS`], and what it went through.
fn runs(c: &Checker, base: &mut Mem, i: &Input) -> Option<([Ran; FILLS.len()], Vec<Steps>)> {
    let mut steps = vec![];
    let all = FILLS.map(|junk_is| {
        let i = Input {
            junk_is,
            ..i.clone()
        };
        base.steps = Some(Steps::default());
        let r = c.arm(base, &i, None);
        steps.push(base.steps.take().unwrap());
        base.reset();
        r.ok()
    });
    let [Some(x), Some(y), Some(z)] = all else {
        return None;
    };
    Some(([x, y, z], steps))
}

/// The bytes that nothing set and that the run on `i` only carries out of the
/// function, if that is all it does with them. `ours` has to bring out the
/// very same.
pub fn carried(c: &Checker, base: &mut Mem, i: &Input, side: &mut Side) -> Option<BTreeSet<usize>> {
    let (code, steps) = runs(c, base, i)?;
    let unset = alike(&steps)?;
    for (junk_is, code) in FILLS.into_iter().zip(&code) {
        let i = Input {
            junk_is,
            ..i.clone()
        };
        let ours = side(c, base, &i);
        base.reset();
        if c.differ(code, &ours.ok()?, false).is_some() {
            return None;
        }
    }
    out(c, &code, &unset)
}

/// Those of `unset` that get out of the function in runs of it. `None` if
/// something else gets out that isn't the same in them all.
fn out(c: &Checker, runs: &[Ran; FILLS.len()], unset: &Unset) -> Option<BTreeSet<usize>> {
    let mut all = BTreeSet::new();
    let mut word = |x: [u32; FILLS.len()]| {
        for b in bytes(x).iter().filter(|b| other(*b)) {
            all.insert(*unset.0.get(b)?);
        }
        Some(())
    };
    let n = runs[0].0.events.len();
    if runs.iter().any(|r| r.0.events.len() != n) {
        return None;
    }
    let mut mems: Vec<[&BTreeMap<u32, u8>; FILLS.len()]> = vec![];
    for k in 0..n {
        let e = beside(runs.each_ref().map(|r| &r.0.events[..]), k);
        // A BIOS call's are looked at where it is made.
        let bits = c.callee(e[0].to).map_or(&[][..], |c| &c.bits);
        for (a, _) in bits.iter().enumerate().filter(|b| *b.1 != 0) {
            word(e.map(|e| e.args.get(a).copied().unwrap_or(0)))?;
        }
        mems.push(e.map(|e| &e.mem));
        for d in 0..e[0].regs.len() {
            if e.iter().any(|e| e.regs.len() <= d) {
                return None;
            }
            mems.push(e.map(|e| &e.regs[d].mem));
        }
    }
    let ends: Option<Vec<&crate::check::End>> = runs.iter().map(|r| r.1.as_ref()).collect();
    if let Some(ends) = ends {
        let end: [&crate::check::End; FILLS.len()] = ends.try_into().ok()?;
        mems.push(end.map(|e| &e.mem));
        for n in 0..end[0].ret.len() {
            word(end.map(|e| e.ret.get(n).copied().unwrap_or(0)))?;
        }
    }
    for m in mems {
        for a in m[0].keys().filter(|a| !stack(**a)) {
            word([*m[0].get(a)?, *m[1].get(a)?, *m[2].get(a)?].map(u32::from))?;
        }
    }
    Some(all)
}
