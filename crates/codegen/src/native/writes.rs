//! What RAM a function may store to, itself or through what it calls
//! (unit `native/lift-for-ram-bounds`): a loop counting to a value it
//! loads from RAM each round prints as `for` only where nothing in a
//! round may store to the bound's bytes ([`super::bounds`]).
//!
//! A function's [`Writes`] are the RAM byte ranges its constant-address
//! stores and those Recovery's value sets bound reach, or `any`: a store
//! it can't place, a call through a pointer, a BIOS call that writes
//! memory (all but the arithmetic ones), an I/O store that may start a
//! DMA. A call through a pointer whose callee set the function flow
//! gives complete calls those (unit `native/lift-for-ram-bounds-games`). Its callees' (direct calls, tail jumps and falls into another
//! function) are joined in, to a fixed point; a stand-in's or one outside
//! the context is `any`. Not counted:
//! - a store to its own stack frame (sp-relative, below its entry sp):
//!   a fresh frame no caller's object is in. One to its caller's frame
//!   is `any`;
//! - a store below the sp an `msr` to System or User mode found (unit
//!   `gbaa#31`): in an IRQ handler (IntrMain's `stmdb sp!, {lr}` after
//!   its switch to System mode), that sp is the interrupted code's, the
//!   bottom of its live stack, so below it is a fresh frame too. One at or
//!   above it is `any`;
//! - a store whose address is a sum with a constant outside RAM and I/O
//!   (`0x0600_0000 + y * 480 + x * 2`, a VRAM pixel): the trust is C's,
//!   that pointer arithmetic stays in its object ([`Prov`]), as the
//!   function flow takes a pointer into dull bytes as a number;
//! - the IRQ handlers' stores, which [`ram_writes`] gives on their own:
//!   a loop's check joins them in.
//!
//! A jump by value that isn't a call or a table's (a return) adds
//! nothing.

use super::Holes;
use crate::func::{Ctx, ExitInfo, Func, Plan, exits};
use analysis::ir::{BinOp, Exit, Inst, Op};
use armv4t::sem::{PsrMask, ShiftType};
use std::collections::BTreeMap;

/// Past this many ranges, a function's writes are `any`.
const MAX_RANGES: usize = 64;

/// RAM a function may store to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Writes {
    /// Anywhere.
    pub any: bool,
    /// Byte ranges `lo..hi`, mirrors folded ([`fold`]), sorted and merged.
    pub ranges: Vec<(u32, u32)>,
    /// A block's: it stores to its function's own frame.
    pub stack: bool,
}

impl Writes {
    pub fn any() -> Writes {
        Writes {
            any: true,
            ranges: Vec::new(),
            stack: false,
        }
    }

    /// Nothing in RAM.
    pub fn none(&self) -> bool {
        !self.any && self.ranges.is_empty()
    }

    pub fn add(&mut self, lo: u32, hi: u32) {
        if self.any {
            return;
        }
        for r in fold(lo, hi) {
            self.ranges.push(r);
        }
        self.merge();
    }

    pub fn join(&mut self, o: &Writes) {
        self.stack |= o.stack;
        if self.any {
            return;
        }
        if o.any {
            *self = Writes::any();
            return;
        }
        self.ranges.extend(o.ranges.iter().copied());
        self.merge();
    }

    fn merge(&mut self) {
        self.ranges.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::new();
        for &(a, b) in &self.ranges {
            match out.last_mut() {
                Some(l) if a <= l.1 => l.1 = l.1.max(b),
                _ => out.push((a, b)),
            }
        }
        self.ranges = out;
        if self.ranges.len() > MAX_RANGES {
            *self = Writes::any();
        }
    }

    /// Whether it may store to a byte of `lo..hi` (RAM).
    pub fn hits(&self, lo: u32, hi: u32) -> bool {
        self.any
            || fold(lo, hi)
                .iter()
                .any(|&(a, b)| self.ranges.iter().any(|&(c, d)| a < d && c < b))
    }
}

/// `lo..hi` in RAM with its mirrors folded onto the first copy: EWRAM's
/// 256 KiB at `0x0200_0000`, IWRAM's 32 KiB at `0x0300_0000`; a range
/// that wraps a copy's end, or isn't in RAM, is the whole of its region's.
pub fn fold(lo: u32, hi: u32) -> Vec<(u32, u32)> {
    let region = |a: u32| match a >> 24 {
        0x02 => Some((0x0200_0000u32, 0x4_0000u32)),
        0x03 => Some((0x0300_0000, 0x8000)),
        _ => None,
    };
    let (Some(a), Some(b)) = (region(lo), region(hi.saturating_sub(1).max(lo))) else {
        // Partly outside RAM: all of it.
        return vec![(0x0200_0000, 0x0204_0000), (0x0300_0000, 0x0300_8000)];
    };
    if a != b || hi.saturating_sub(lo) >= a.1 {
        return [a, b].iter().map(|&(base, n)| (base, base + n)).collect();
    }
    let (base, n) = a;
    let l = base + (lo - base) % n;
    let h = l + (hi - lo);
    if h > base + n {
        vec![(base, base + n)]
    } else {
        vec![(l, h)]
    }
}

/// Where a value may point, for a store's address: a constant, or one
/// plus an index (anything not itself a pointer: the trust is C's, that
/// pointer arithmetic stays in its object), scaled as the index may be:
/// GCC makes VRAM's `0x0600_0000 + x * 2` as `(0x0300_0000 + x) << 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prov {
    /// Not reached.
    Bot,
    Const(u32),
    /// The constant plus an index.
    Off(u32),
    /// Anything: a pointer, maybe.
    Any,
    /// The sp of System (or User) mode as an `msr` switched to it, plus
    /// this: an IRQ handler's, the interrupted code's sp, the bottom of
    /// its live stack. Below it is a fresh frame no object is in. Kept
    /// within [`FRESH_REACH`] of it: past that, `Any`.
    Below(i32),
}

/// How far from the switched sp a [`Prov::Below`] reaches, either way: a
/// handler's frame is far smaller than IWRAM's stacks; an address past
/// this made from sp (`sp - 0x7000`) may be a global.
const FRESH_REACH: i32 = 0x400;

/// `Below(o)`, or `Any` past [`FRESH_REACH`] or on overflow.
fn below(o: Option<i32>) -> Prov {
    match o {
        Some(o) if o.unsigned_abs() <= FRESH_REACH as u32 => Prov::Below(o),
        _ => Prov::Any,
    }
}

/// Which region a sum with constant `k` is in: 0 RAM or anything, 1
/// I/O, 2 the display memories, ROM or SRAM.
fn class(k: u32) -> u8 {
    match k >> 24 {
        0x04 => 1,
        0x05..=0x0f => 2,
        _ => 0,
    }
}

impl Prov {
    fn is_const(self) -> bool {
        matches!(self, Prov::Const(_))
    }

    fn join(self, o: Prov) -> Prov {
        match (self, o) {
            (Prov::Bot, x) | (x, Prov::Bot) => x,
            (a, b) if a == b => a,
            (Prov::Const(a) | Prov::Off(a), Prov::Const(b) | Prov::Off(b))
                if class(a) != 0 && class(a) == class(b) =>
            {
                Prov::Off(a.min(b))
            }
            _ => Prov::Any,
        }
    }

    fn add(self, o: Prov) -> Prov {
        match (self, o) {
            (Prov::Bot, _) | (_, Prov::Bot) => Prov::Bot,
            (Prov::Const(a), Prov::Const(b)) => Prov::Const(a.wrapping_add(b)),
            (Prov::Const(a) | Prov::Off(a), Prov::Any)
            | (Prov::Any, Prov::Const(a) | Prov::Off(a)) => Prov::Off(a),
            (Prov::Const(a), Prov::Off(b)) | (Prov::Off(a), Prov::Const(b)) => {
                Prov::Off(a.wrapping_add(b))
            }
            (Prov::Below(o), Prov::Const(k)) | (Prov::Const(k), Prov::Below(o)) => {
                below(o.checked_add(k as i32))
            }
            // Two pointers summed, or two unknowns: nothing known.
            _ => Prov::Any,
        }
    }

    fn sub(self, o: Prov) -> Prov {
        match (self, o) {
            (Prov::Bot, _) | (_, Prov::Bot) => Prov::Bot,
            (Prov::Const(a), Prov::Const(b)) => Prov::Const(a.wrapping_sub(b)),
            (Prov::Off(a), Prov::Const(b)) => Prov::Off(a.wrapping_sub(b)),
            (Prov::Below(o), Prov::Const(k)) => below(o.checked_sub(k as i32)),
            (Prov::Const(a) | Prov::Off(a), Prov::Any) => Prov::Off(a),
            _ => Prov::Any,
        }
    }

    /// Scaled by `f(k)`, the index too.
    fn scale(self, o: Prov, f: impl Fn(u32, u32) -> u32) -> Prov {
        match (self, o) {
            (Prov::Bot, _) | (_, Prov::Bot) => Prov::Bot,
            (Prov::Const(a), Prov::Const(b)) => Prov::Const(f(a, b)),
            (Prov::Off(a), Prov::Const(b)) => Prov::Off(f(a, b)),
            _ => Prov::Any,
        }
    }
}

/// Each value's [`Prov`] in `insts`, from the registers' `regs`; `regs` is
/// left as the block leaves them.
fn provs(insts: &[Inst], regs: &mut [Prov; 16]) -> Vec<Prov> {
    let mut p = vec![Prov::Any; insts.len()];
    for (i, inst) in insts.iter().enumerate() {
        let g = |x: analysis::ir::ValueId| p[x.index()];
        p[i] = match inst.op {
            Op::Const(k) | Op::Pool(k) => Prov::Const(k),
            Op::GetReg(q) => regs[q.index()],
            Op::SetReg(q, x) => {
                let v = g(x);
                regs[q.index()] = match inst.guard {
                    None => v,
                    Some(_) => regs[q.index()].join(v),
                };
                Prov::Any
            }
            // A switch to System or User mode: sp is theirs, the
            // interrupted code's in an IRQ handler.
            Op::SetCpsr { v, mask } => {
                *regs = [Prov::Any; 16];
                if inst.guard.is_none()
                    && mask.contains(PsrMask::CONTROL)
                    && matches!(mode(insts, v), Some(0x10 | 0x1f))
                {
                    regs[13] = Prov::Below(0);
                }
                Prov::Any
            }
            Op::SetUserReg(..) => {
                *regs = [Prov::Any; 16];
                Prov::Any
            }
            Op::Not(x) => match g(x) {
                Prov::Const(k) => Prov::Const(!k),
                _ => Prov::Any,
            },
            Op::Bin(BinOp::Add, a, b) => g(a).add(g(b)),
            Op::Bin(BinOp::Sub, a, b) => g(a).sub(g(b)),
            Op::Bin(BinOp::Mul, a, b) => match (g(a), g(b)) {
                (x, k @ Prov::Const(_)) | (k @ Prov::Const(_), x) => x.scale(k, u32::wrapping_mul),
                _ => Prov::Any,
            },
            // An alignment mask keeps the region.
            Op::Bin(BinOp::And, a, b) => match (g(a), g(b)) {
                (x, Prov::Const(m)) | (Prov::Const(m), x) if m >= 0xff00_0000 || x.is_const() => {
                    x.scale(Prov::Const(m), |k, m| k & m)
                }
                _ => Prov::Any,
            },
            Op::Bin(o, a, b) => match (g(a), g(b)) {
                (Prov::Const(x), Prov::Const(y)) => Prov::Const(match o {
                    BinOp::Or => x | y,
                    BinOp::Xor => x ^ y,
                    _ => unreachable!(),
                }),
                _ => Prov::Any,
            },
            Op::Adc { a, b, c } => match (insts[c.index()].op, insts[b.index()].op) {
                (Op::Bit(true), Op::Not(y)) => g(a).sub(g(y)),
                (Op::Bit(carry), _) => g(a).add(g(b)).add(Prov::Const(u32::from(carry))),
                _ => Prov::Any,
            },
            Op::Shift { kind, v, amount } => match (g(v), g(amount)) {
                (Prov::Const(x), Prov::Const(n)) => {
                    Prov::Const(armv4t::sem::prim::shift(kind, x, n & 0xff, false).0)
                }
                (Prov::Off(x), Prov::Const(n)) if kind == ShiftType::Lsl && n < 32 => {
                    Prov::Off(x << n)
                }
                _ => Prov::Any,
            },
            _ => Prov::Any,
        };
    }
    p
}

/// The mode (the low 5 bits) value `v` of `insts` sets, where its bits
/// are known: `mrs r3, cpsr; bic r3, #0xdf; orr r3, #0x1f` is System.
fn mode(insts: &[Inst], v: analysis::ir::ValueId) -> Option<u32> {
    // (known bits, their values), of the low 5.
    fn bits(insts: &[Inst], v: analysis::ir::ValueId, depth: u32) -> (u32, u32) {
        if depth == 0 {
            return (0, 0);
        }
        let b = |x| bits(insts, x, depth - 1);
        match insts[v.index()].op {
            Op::Const(k) | Op::Pool(k) => (0x1f, k & 0x1f),
            Op::Not(a) => {
                let (k, x) = b(a);
                (k, !x & k)
            }
            Op::Bin(BinOp::Or, a, c) => {
                let ((ka, xa), (kc, xc)) = (b(a), b(c));
                let k = (ka & kc) | (ka & xa) | (kc & xc);
                (k, (xa | xc) & k)
            }
            Op::Bin(BinOp::And, a, c) => {
                let ((ka, xa), (kc, xc)) = (b(a), b(c));
                let k = (ka & kc) | (ka & !xa) | (kc & !xc);
                (k & 0x1f, xa & xc & k)
            }
            _ => (0, 0),
        }
    }
    let (k, x) = bits(insts, v, 8);
    (k == 0x1f).then_some(x)
}

/// The BIOS calls that store nothing: the arithmetic ones, and those that
/// wait for an interrupt (whose handlers [`ram_writes`] gives apart).
fn swi_quiet(comment: u32, thumb: bool) -> bool {
    let n = if thumb {
        comment & 0xff
    } else {
        comment >> 16 & 0xff
    };
    matches!(
        n,
        0x02 | 0x04 | 0x05 | 0x06 | 0x07 | 0x08 | 0x09 | 0x0a | 0x0d
    )
}

/// Calls through a pointer whose callee set is complete: their callees, by
/// site ([`RamWrites::via`]).
type Via = BTreeMap<u32, Vec<u32>>;

/// Successors and the registers whose provenance flows across this
/// edge. Only the stack pointer survives a call in this analysis.
fn flow(ctx: &Ctx, holes: &Holes, x: &ExitInfo) -> (Vec<u32>, u16) {
    match x.plan {
        Plan::Static(t) | Plan::Rekey(t) => (vec![t], u16::MAX),
        Plan::Call { ret, .. }
        | Plan::CallVia { ret, .. }
        | Plan::Swi { next: ret }
        | Plan::Dynamic { ret: Some(ret), .. } => (vec![ret], 1 << 13),
        Plan::Dynamic {
            ret: None, target, ..
        } => (
            super::dyn_targets(ctx, holes, x.at, x.thumb, target)
                .unwrap_or_else(|_| target.into_iter().collect()),
            u16::MAX,
        ),
        Plan::Undefined { .. } | Plan::Unwind => (vec![], 0),
    }
}

/// Which register inputs can affect a store address in this block or
/// its successors. As in `provs`, a load produces Any regardless of its
/// address, and a guard joins with the old register regardless of its
/// value. The stored data itself never contributes to a write range.
fn store_inputs(insts: &[Inst], mut live_at: impl FnMut(usize) -> u16) -> u16 {
    let mut live = 0;
    let mut needed = vec![false; insts.len()];
    for (i, inst) in insts.iter().enumerate().rev() {
        match inst.op {
            Op::Exit(_) => live |= live_at(i),
            Op::Store { addr, .. } => needed[addr.index()] = true,
            Op::SetReg(r, v) if live & (1 << r.index()) != 0 => {
                needed[v.index()] = true;
                if inst.guard.is_none() {
                    live &= !(1 << r.index());
                }
            }
            Op::GetReg(r) if needed[i] => live |= 1 << r.index(),
            Op::Load { .. } => {}
            // A word or halfword load rotates by the low bits of the
            // address. Shifting a load (Any in `provs`) still gives Any
            // for every shift amount, even when it feeds a later store.
            Op::Shift { v, .. } if matches!(insts[v.index()].op, Op::Load { .. }) => {}
            op if needed[i] => {
                for v in op.operands() {
                    needed[v.index()] = true;
                }
            }
            _ => {}
        }
    }
    live
}

fn store_live(
    ctx: &Ctx,
    holes: &Holes,
    f: &Func,
    edges: &BTreeMap<u32, Vec<ExitInfo>>,
) -> BTreeMap<u32, u16> {
    let mut live = BTreeMap::new();
    loop {
        let mut changed = false;
        for (&k, b) in f.blocks.iter().rev() {
            let mut exits = edges[&k].iter().rev();
            let regs = store_inputs(&b.block.insts, |i| {
                let x = exits.next().unwrap();
                debug_assert_eq!(i, x.index);
                let (succs, pass) = flow(ctx, holes, x);
                succs
                    .iter()
                    .fold(0, |m, t| m | live.get(t).copied().unwrap_or(0))
                    & pass
            });
            changed |= live.insert(k, regs) != Some(regs);
        }
        if !changed {
            return live;
        }
    }
}

/// The stores of each of a function's own blocks (a call's, a pointer
/// call's or a BIOS call's `any` among them, a direct callee's not), the
/// functions it runs ([`Writes`]), and the callees of each of its calls
/// through a pointer whose set is complete, by site (not in its block's
/// `any`).
fn local(
    ctx: &Ctx,
    holes: &Holes,
    f: &Func,
    frame: Option<&super::Frame>,
    sites: &BTreeMap<u32, super::fnref::Site>,
) -> (BTreeMap<u32, Writes>, Vec<u32>, Via) {
    let mut by_block = BTreeMap::new();
    let mut callees = Vec::new();
    let mut via = Via::new();
    // Each block's registers' provenance at its start, to a fixed point.
    let mut at_start: BTreeMap<u32, [Prov; 16]> = BTreeMap::new();
    at_start.insert(f.entry, [Prov::Any; 16]);
    let mut todo: Vec<u32> = vec![f.entry];
    let mut ends: BTreeMap<u32, Vec<Prov>> = BTreeMap::new();
    let edges: BTreeMap<_, _> = f.blocks.iter().map(|(&k, b)| (k, exits(ctx, b))).collect();
    let mut live = None;
    let mut steps = 0;
    loop {
        // A block the entry doesn't reach (an extended entry's): from
        // registers that may hold anything.
        if todo.is_empty() {
            let Some(&k) = f.blocks.keys().find(|k| !at_start.contains_key(k)) else {
                break;
            };
            at_start.insert(k, [Prov::Any; 16]);
            todo.push(k);
        }
        let Some(k) = todo.pop() else { break };
        let Some(b) = f.blocks.get(&k) else { continue };
        // A backwards copy can count an Off source pointer down by one
        // word per visit, all the way from ROM to I/O. Only pay for a
        // backwards liveness pass on functions that keep iterating.
        steps += 1;
        if steps == 4 * f.blocks.len() + 64 {
            live = Some(store_live(ctx, holes, f, &edges));
        }
        let mut regs = at_start[&k];
        let p = provs(&b.block.insts, &mut regs);
        ends.insert(k, p);
        for x in &edges[&k] {
            // The registers as the exit leaves them.
            let mut regs = at_start[&k];
            provs(&b.block.insts[..x.index], &mut regs);
            let (succs, pass) = flow(ctx, holes, x);
            let out = std::array::from_fn(|q| {
                if pass & (1 << q) != 0 {
                    regs[q]
                } else {
                    Prov::Any
                }
            });
            for t in succs {
                if !f.blocks.contains_key(&t) {
                    continue;
                }
                let old = at_start.get(&t).copied();
                let new = match old {
                    None => out,
                    Some(o) => std::array::from_fn(|q| o[q].join(out[q])),
                };
                if old != Some(new) {
                    if let (Some(old), Some(live)) = (old, &live)
                        && !(0..16).any(|q| live[&t] & (1 << q) != 0 && old[q] != new[q])
                    {
                        continue;
                    }
                    at_start.insert(t, new);
                    todo.push(t);
                }
            }
        }
    }
    for (&k, b) in &f.blocks {
        let insts = &b.block.insts;
        let w = by_block.entry(k).or_insert_with(Writes::default);
        let p = &ends[&k];
        let mut at = b.block.start;
        for (i, inst) in insts.iter().enumerate() {
            let (width, addr) = match inst.op {
                Op::Insn(a) => {
                    at = a;
                    continue;
                }
                Op::Store { width, addr, .. } => (width, addr),
                _ => continue,
            };
            let n = match width {
                armv4t::sem::Width::Byte => 1u32,
                armv4t::sem::Width::Half => 2,
                armv4t::sem::Width::Word => 4,
            };
            match p[addr.index()] {
                Prov::Const(a) => {
                    let a = a & !(n - 1);
                    match a >> 24 {
                        0x02 | 0x03 => w.add(a, a + n),
                        // DMA's registers: a copy into anywhere.
                        0x04 if (0x0400_00b0..0x0400_00e0).contains(&a) => w.any = true,
                        0x04..=0x0f => {}
                        _ => w.any = true,
                    }
                    continue;
                }
                Prov::Off(k) if class(k) == 2 => continue,
                // Below the sp a switch to System mode found (an IRQ
                // handler's push): a fresh frame, like its own.
                Prov::Below(o) if o.saturating_add(n as i32) <= 0 => {
                    w.stack = true;
                    continue;
                }
                _ => {}
            }
            match ctx.disc.rec.accesses.get(&at) {
                Some(x) if x.stack_only() => {
                    // Its own frame, or its caller's.
                    if frame.is_some_and(|fr| fr.own_at(k, i)) {
                        w.stack = true;
                    } else {
                        w.any = true;
                    }
                }
                Some(x) if !x.top && !x.sp => {
                    if let Some((lo, hi)) = x.hull {
                        match (lo >> 24, hi >> 24) {
                            (0x02 | 0x03, _) | (_, 0x02 | 0x03) | (0x04, _) | (_, 0x04) => {
                                w.add(lo & !(n - 1), hi.saturating_add(n))
                            }
                            (0x05..=0x0f, 0x05..=0x0f) => {}
                            _ => w.any = true,
                        }
                    }
                }
                _ => w.any = true,
            }
            // An I/O hull may reach DMA's registers.
            if let Some(x) = ctx.disc.rec.accesses.get(&at)
                && let Some((lo, hi)) = x.hull
                && lo < 0x0400_00e0
                && hi >= 0x0400_00b0
                && !x.top
                && !x.sp
            {
                w.any = true;
            }
        }
        for x in &edges[&k] {
            match x.plan {
                Plan::Static(t) | Plan::Rekey(t) if !f.blocks.contains_key(&t) => callees.push(t),
                Plan::Static(_) | Plan::Rekey(_) | Plan::Undefined { .. } | Plan::Unwind => {}
                Plan::Call { target, .. } => callees.push(target),
                Plan::Swi { .. } => {
                    if let Op::Exit(Exit::Swi { comment, .. }) = insts[x.index].op
                        && swi_quiet(comment, x.thumb)
                    {
                        continue;
                    }
                    w.any = true;
                }
                // A call through a pointer: its callees where the function
                // flow's set is complete (unit
                // `native/lift-for-ram-bounds-games`), else anywhere.
                Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => {
                    match sites.get(&x.at) {
                        Some(s) if s.complete && !s.tail => {
                            callees.extend(s.callees.iter().copied());
                            via.insert(x.at, s.callees.iter().copied().collect());
                        }
                        _ => w.any = true,
                    }
                }
                Plan::Dynamic {
                    ret: None, target, ..
                } => {
                    if let Ok(ts) = super::dyn_targets(ctx, holes, x.at, x.thumb, target) {
                        callees.extend(ts.into_iter().filter(|t| !f.blocks.contains_key(t)));
                    } else if let Some(t) = target.filter(|t| !f.blocks.contains_key(t)) {
                        callees.push(t);
                    }
                }
            }
        }
    }
    (by_block, callees, via)
}

/// What [`ram_writes`] finds.
#[derive(Default)]
pub struct RamWrites {
    /// Each function's, its callees' joined in, by entry (a function's own
    /// frame left out).
    pub by_fn: BTreeMap<u32, Writes>,
    /// Each block's own, by function and block.
    pub by_block: BTreeMap<(u32, u32), Writes>,
    /// The callees of each call through a pointer whose set the function
    /// flow gives complete (not a tail call), by site: their stores are in
    /// neither the block's `by_block` entry nor (as `any`) marked there.
    pub via: Via,
    /// The IRQ handlers', joined.
    pub irq: Writes,
}

impl RamWrites {
    /// A call's of `k`'s: `any` for one outside every context.
    pub fn call(&self, k: u32) -> Writes {
        self.by_fn.get(&k).cloned().unwrap_or_else(Writes::any)
    }
}

/// [`RamWrites`] over every code context (`codes`: each one's functions
/// and frames), the IRQ handlers' `irq` entries; `sites` the settled
/// function flow's callee sets of the calls through a pointer
/// ([`super::fnref::Flow::sites`]), none where it didn't run or settle.
pub fn ram_writes<'a>(
    codes: impl IntoIterator<Item = (&'a Ctx<'a>, &'a [Func], &'a BTreeMap<u32, super::Frame>)>,
    holes: &Holes,
    irq: impl IntoIterator<Item = u32>,
    sites: &BTreeMap<u32, super::fnref::Site>,
) -> RamWrites {
    let mut by_block = BTreeMap::new();
    let mut via = BTreeMap::new();
    let mut own: BTreeMap<u32, (Writes, Vec<u32>)> = BTreeMap::new();
    for (ctx, funcs, frames) in codes {
        for f in funcs {
            let (bs, cs, vs) = local(ctx, holes, f, frames.get(&f.entry), sites);
            via.extend(vs);
            let mut w = Writes::default();
            for (k, b) in bs {
                w.join(&b);
                by_block.insert((f.entry, k), b);
            }
            w.stack = false;
            if holes.standins.contains_key(&f.entry) {
                w = Writes::any();
            }
            own.insert(f.entry, (w, cs));
        }
    }
    let mut all: BTreeMap<u32, Writes> = own.iter().map(|(&k, (w, _))| (k, w.clone())).collect();
    loop {
        let mut changed = false;
        for (k, (_, cs)) in &own {
            let mut w = all[k].clone();
            for c in cs {
                match all.get(c) {
                    Some(cw) => w.join(cw),
                    None => w = Writes::any(),
                }
            }
            if w != all[k] {
                all.insert(*k, w);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let irq: Vec<u32> = irq.into_iter().collect();
    if std::env::var_os("GBAA_FOR_WHY").is_some() {
        irq_why(&irq, &own, &all, &by_block);
    }
    let mut on_irq = Writes::default();
    for k in irq {
        match all.get(&k) {
            Some(w) => on_irq.join(w),
            None => on_irq = Writes::any(),
        }
    }
    RamWrites {
        by_fn: all,
        by_block,
        via,
        irq: on_irq,
    }
}

/// Why the IRQ handlers may store anywhere (`GBAA_FOR_WHY`): each
/// function they reach whose own blocks may (by block), or a callee no
/// context has, to stderr.
fn irq_why(
    irq: &[u32],
    own: &BTreeMap<u32, (Writes, Vec<u32>)>,
    all: &BTreeMap<u32, Writes>,
    by_block: &BTreeMap<(u32, u32), Writes>,
) {
    let mut seen: Vec<u32> = irq.to_vec();
    let mut todo = seen.clone();
    while let Some(k) = todo.pop() {
        let Some((w, cs)) = own.get(&k) else {
            eprintln!("for-why irq: {k:#010x} in no context: anywhere");
            continue;
        };
        if w.any {
            let blocks: Vec<String> = by_block
                .range((k, 0)..=(k, u32::MAX))
                .filter(|(_, b)| b.any)
                .map(|((_, b), _)| format!("{b:#010x}"))
                .collect();
            eprintln!(
                "for-why irq: {k:#010x} may store anywhere, at {}",
                if blocks.is_empty() {
                    "a stand-in".to_string()
                } else {
                    blocks.join(" ")
                }
            );
        }
        for c in cs {
            if all.get(c).is_some_and(|w| w.any) && !seen.contains(c) {
                seen.push(*c);
                todo.push(*c);
            } else if all.get(c).is_none() {
                eprintln!("for-why irq: {k:#010x} calls {c:#010x}, in no context: anywhere");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_store_addresses_and_needed_successor_inputs_are_live() {
        use analysis::ir::ValueId as V;
        use armv4t::sem::{Reg, Width};
        let inst = |op| Inst { op, guard: None };
        let mut block = [
            inst(Op::GetReg(Reg(0))),
            inst(Op::Load {
                width: Width::Word,
                addr: V(0),
            }),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Store {
                width: Width::Word,
                addr: V(2),
                value: V(1),
            }),
            inst(Op::GetReg(Reg(2))),
            inst(Op::SetReg(Reg(3), V(4))),
            inst(Op::Exit(Exit::Fallthrough(0))),
        ];
        assert_eq!(store_inputs(&block, |_| 0), 1 << 1);
        assert_eq!(store_inputs(&block, |_| 1 << 3), (1 << 1) | (1 << 2));
        block[5].guard = Some(V(1));
        assert_eq!(
            store_inputs(&block, |_| 1 << 3),
            (1 << 1) | (1 << 2) | (1 << 3)
        );
    }

    #[test]
    fn a_rotated_load_has_unknown_provenance_at_every_alignment() {
        use analysis::ir::ValueId as V;
        use armv4t::sem::{Reg, Width};
        let block = [
            Op::GetReg(Reg(2)),
            Op::Load {
                width: Width::Word,
                addr: V(0),
            },
            Op::Shift {
                kind: ShiftType::Ror,
                v: V(1),
                amount: V(0),
            },
            Op::Store {
                width: Width::Word,
                addr: V(2),
                value: V(0),
            },
        ]
        .map(|op| Inst { op, guard: None });
        assert_eq!(store_inputs(&block, |_| 0), 0);
        for n in [Prov::Any, Prov::Const(0), Prov::Const(8), Prov::Off(12)] {
            let mut regs = [Prov::Any; 16];
            regs[2] = n;
            assert_eq!(provs(&block, &mut regs)[2], Prov::Any);
        }
    }

    #[test]
    fn mirrors_fold_and_ranges_merge() {
        assert_eq!(
            fold(0x0300_8010, 0x0300_8012),
            vec![(0x0300_0010, 0x0300_0012)]
        );
        // The BIOS's IRQ vector through IWRAM's last mirror.
        assert_eq!(
            fold(0x03ff_fffc, 0x0400_0000),
            vec![(0x0300_7ffc, 0x0300_8000)]
        );
        // Wrapping a copy's end: all of it.
        assert_eq!(
            fold(0x0300_7ffe, 0x0300_8002),
            vec![(0x0300_0000, 0x0300_8000)]
        );
        // Partly outside RAM: all of both.
        assert_eq!(fold(0x03ff_fffe, 0x0400_0002).len(), 2);
        let mut w = Writes::default();
        w.add(0x0300_0010, 0x0300_0014);
        w.add(0x0300_0014, 0x0300_0016);
        assert_eq!(w.ranges, vec![(0x0300_0010, 0x0300_0016)]);
        assert!(w.hits(0x0300_8015, 0x0300_8016));
        assert!(!w.hits(0x0300_0016, 0x0300_0017));
        assert!(!w.hits(0x0200_0010, 0x0200_0014));
    }

    #[test]
    fn a_sum_with_vram_stays_out_of_ram() {
        let k = Prov::Const;
        assert_eq!(class(0x0600_0000), 2);
        assert_eq!(k(0x0600_0000).add(Prov::Any), Prov::Off(0x0600_0000));
        assert_eq!(
            Prov::Any.add(k(0x0600_0000)).add(k(2)),
            Prov::Off(0x0600_0002)
        );
        // GCC's (0x0300_0000 + x) << 1.
        let gcc = k(0x0300_0000).add(Prov::Any).scale(k(2), u32::wrapping_mul);
        assert_eq!(
            class(match gcc {
                Prov::Off(a) => a,
                _ => 0,
            }),
            2
        );
        assert_eq!(Prov::Off(0x0600_0000).add(Prov::Off(0x10)), Prov::Any);
        assert_eq!(
            Prov::Off(0x0600_0000).join(k(0x0600_0002)),
            Prov::Off(0x0600_0000)
        );
        assert_eq!(Prov::Off(0x0600_0000).join(Prov::Any), Prov::Any);
        assert_eq!(k(1).join(k(2)), Prov::Any);
    }

    /// An IRQ handler's writes, ARM `words` at the ROM's start, the
    /// handler their first.
    fn irq_writes(words: &[u32]) -> Writes {
        use analysis::discovery::{Code, Discovery, Evidence};
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut d = Discovery::default();
        for i in 0..words.len() as u32 {
            let code = Code {
                size: 4,
                thumb: false,
                evidence: Evidence::Confirmed,
            };
            d.code.insert(0x0800_0000 + 4 * i, code);
        }
        d.funcs.insert(0x0800_0000, Evidence::Confirmed);
        let ctx = Ctx::new(&rom, &d);
        let funcs = crate::emit::build_all(&ctx).funcs;
        let frames = BTreeMap::new();
        ram_writes(
            [(&ctx, &funcs[..], &frames)],
            &Holes::default(),
            [0x0800_0000],
            &BTreeMap::new(),
        )
        .irq
    }

    /// IntrMain's shape: `mrs r3, cpsr; bic r3, #0xdf; orr r3, #mode; msr
    /// cpsr_fc, r3`, then `store` (one instruction or more), then `ldm
    /// sp!, {lr}; bx lr`.
    fn intr_main(mode: u32, store: &[u32]) -> Vec<u32> {
        let mut v = vec![0xE10F_3000, 0xE3C3_30DF, 0xE383_3000 | mode, 0xE129_F003];
        v.extend(store);
        v.extend([0xE8BD_4000, 0xE12F_FF1E]);
        v
    }

    #[test]
    fn a_push_after_a_switch_to_system_mode_is_a_fresh_frame() {
        // `stmdb sp!, {lr}` on the interrupted code's System-mode stack:
        // below its sp, nothing. What a loop's RAM bound asks of the IRQ
        // handlers' writes (the lift's bound check joins `irq` into each
        // round's and refuses `any` or a range): neither. No loop is
        // lifted here: the handler's writes alone are checked.
        let w = irq_writes(&intr_main(0x1f, &[0xE92D_4000]));
        assert!(!w.any, "{w:?}");
        assert!(w.none());
        assert!(!w.hits(0x0200_0000, 0x0200_0004));
        // User mode shares the bank.
        assert!(!irq_writes(&intr_main(0x10, &[0xE92D_4000])).any);
    }

    #[test]
    fn a_store_above_the_switched_sp_or_on_another_modes_stack_is_anywhere() {
        // `str lr, [sp, #4]`: the interrupted code's live stack.
        assert!(irq_writes(&intr_main(0x1f, &[0xE58D_E004])).any);
        // Back in IRQ mode (0x92's low bits): its own banked sp, which
        // this handler's frame doesn't place.
        assert!(irq_writes(&intr_main(0x12, &[0xE92D_4000])).any);
        // `sub sp, sp, #0x7000; str lr, [sp]`: past a frame's reach from
        // the switched sp, maybe a global.
        assert!(irq_writes(&intr_main(0x1f, &[0xE24D_DA07, 0xE58D_E000])).any);
        // `sub sp, sp, #0x100; str lr, [sp]`: within it.
        assert!(!irq_writes(&intr_main(0x1f, &[0xE24D_DC01, 0xE58D_E000])).any);
    }
}
