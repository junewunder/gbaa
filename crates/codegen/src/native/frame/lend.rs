//! Stack slots lent to callees, and the parameters that borrow them
//! (`native/lift-stack-arrays`).
//!
//! A **borrowed parameter** is one of a direct callee's r0-r3 whose value
//! the callee only adds constants to, loads and stores through at a
//! constant offset or at an index ([`W::Idx`]: plus a value not made from
//! it, in one block; printed `pN.idx(i)`, which the `Lent`'s length
//! checks), tests for null (its flags against 0: a frame address is
//! never 0 nor negative, so they are constants), and passes in r0-r3 to
//! another borrowed parameter: no store of it, no return of it in a
//! register a caller may read after ([`LendEnv::read_after`]: for the
//! lift, what the callee's shape gives back, so a struct return's hidden
//! pointer, left in r0 and read by no caller, is no use), no other
//! compare or arithmetic that reaches an effect, no BIOS or pointer call
//! with it, no two values met at a join that something then uses (the
//! three widenings: `native/lift-lend-wider`). A function whose address is a word
//! of the ROM (a pointer call may reach it) borrows nothing, and nor does
//! one whose summary has a hole, nor one a tail call or a fall enters (its
//! registers come by `Regs`, which can't hold a host local; the lift's
//! `skip` adds others, `native::code_lends`). At least one caller must lend a frame
//! address or forward a borrow. Other direct callers keep the guest
//! address, including null, in the same Lent type. A frame address that
//! fails the slot checks stays in guest memory along with its aliases.
//!
//! A **lent slot** escapes only so ([`Kind::Call`] alone, every pass of
//! an address below or in it an exact frame address in r0-r3 of a direct
//! call, [`Frame::lends`], to a borrowed parameter). The sets are the
//! greatest such, found by taking out what fails until nothing does. A
//! slot accessed at an offset its width doesn't divide isn't lent (the
//! hardware's rounding picks its bytes). An address passed to a borrower
//! with an access at an index reaches up to the saved registers (or the
//! entry sp), as one passed any other way; or, inside a C variable the
//! names files place in the frame, to its end ([`Frame::object_end`]).
//! The lift prints each function's lent objects ([`Lends::objects`]) as
//! host locals and its borrowed parameters as `Lent`s
//! (`native/lift-lent-print`).
//!
//! Each function's run tracks, through registers only, which values are a
//! parameter (or the entry sp) plus a constant; a parameter spilled to the
//! frame, or met with another value where the result is used, isn't
//! borrowed. The frame's own run ([`super::frames`]) places the slots.
//!
//! `GBAA_LEND_DEBUG=1` prints, per function, its pointer parameters and
//! why each escaped (`guard`: a compare that reaches a branch; `store
//! value`; `load addr`/`store addr`: arithmetic past a constant offset or
//! an index; `index`: used as one; `return`), each frame address passed to a callee (`lends … to`, or
//! `otherwise`), and each parameter the program's rules take out (by its
//! callers or passes, or a spill a lent address reaches); the lift, each
//! borrower `native::code_lends` skips, and why.
//!
//! As printed (`native/lift-lent-print`): an object is a local `lN: [u8;
//! N]`, lent as `Lent::of(&mut lN, offset)`; a borrowed parameter is `pN:
//! Lent<'_>`, its accesses `pN.ld16(g, k, F)`, passed on as `pN.at(k)`; where
//! the body still reads rN as it came (a copy kept across a call, a null
//! check), rN is `pN.addr()`, the guest address or a nonzero local
//! address with the same low bits for load rotations. An
//! object of its DWARF variable's type, and the parameters it reaches, are
//! typed instead (`native/lift-stack-typed-locals`, `native::lent_types`).

use super::{Edge, FBlock, Frame, Kind, StackParams};
use analysis::ir::{BinOp, Op};
use std::collections::{BTreeMap, BTreeSet};

/// What a value is, for the run: parameter `r` (r0-r3; 13 the entry sp)
/// plus a constant, a constant, made from parameters (a bit each) by
/// arithmetic, or anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum W {
    Arg(u8, i32),
    /// Parameter `r` plus a constant plus an index: the value of inst
    /// `i` of this block, made from the parameters `m` (a bit each), none
    /// of them `r`. An access through it is a checked one (the `Lent`'s
    /// length); it doesn't leave its block ([`W::plain`]).
    Idx(u8, i32, u32, u8),
    Const(u32),
    /// All contributing parameters and those used as bases of variable subtractions.
    Mixed(u8, u8),
    Other,
}

impl W {
    /// The parameters r0-r3 it is made from, a bit each.
    fn params(self) -> u8 {
        match self {
            W::Arg(r, _) if r < 4 => 1 << r,
            W::Idx(r, _, _, m) => 1 << r | m,
            W::Mixed(m, _) => m,
            _ => 0,
        }
    }

    /// Itself outside its block: an index's value is the block's own.
    fn plain(self) -> W {
        match self {
            W::Idx(..) => W::mixed(self.params()),
            w => w,
        }
    }

    /// Parameter `r` (r0-r3) as it came: the borrowed pointer a null
    /// check tests (`native/lift-lend-wider`). A frame address is never
    /// 0 and below 0x8000_0000, so the test's flags are constants.
    fn is_ptr(self) -> bool {
        matches!(self, W::Arg(r, 0) if r < 4)
    }

    fn mixed(m: u8) -> W {
        if m == 0 { W::Other } else { W::Mixed(m, 0) }
    }

    /// A known pointer base, excluding parameters used only to compute
    /// an index or an alignment adjustment.
    fn base(self) -> u8 {
        match self {
            W::Arg(r, _) | W::Idx(r, ..) if r < 4 => 1 << r,
            _ => 0,
        }
    }

    fn backward(self) -> u8 {
        match self {
            W::Mixed(_, m) => m,
            _ => 0,
        }
    }

    fn with_backward(self, mask: u8) -> W {
        match self {
            W::Mixed(m, old) => W::Mixed(m, old | mask),
            _ => self,
        }
    }

    fn join(self, o: W) -> W {
        if self == o {
            self
        } else {
            W::mixed(self.params() | o.params()).with_backward(self.backward() | o.backward())
        }
    }
}

fn add(a: W, b: W, sub: bool) -> W {
    match (a, b) {
        (W::Arg(r, k), W::Const(c)) => W::Arg(
            r,
            if sub {
                k.wrapping_sub(c as i32)
            } else {
                k.wrapping_add(c as i32)
            },
        ),
        (W::Const(c), W::Arg(r, k)) if !sub => W::Arg(r, k.wrapping_add(c as i32)),
        (W::Const(a), W::Const(b)) => W::Const(if sub {
            a.wrapping_sub(b)
        } else {
            a.wrapping_add(b)
        }),
        (W::Idx(r, k, i, m), W::Const(c)) => W::Idx(
            r,
            if sub {
                k.wrapping_sub(c as i32)
            } else {
                k.wrapping_add(c as i32)
            },
            i,
            m,
        ),
        (W::Const(c), W::Idx(r, k, i, m)) if !sub => W::Idx(r, k.wrapping_add(c as i32), i, m),
        _ => W::mixed(a.params() | b.params()).with_backward(a.backward() | b.backward()),
    }
}

/// `a + b`, `b` the value of inst `bi`: a parameter plus an index where
/// one is a parameter `r` plus a constant and the other neither a
/// constant nor made from `r` (`p[i]`, `&s->cells[i & 7]`).
fn add_index(a: W, b: W, ai: u32, bi: u32) -> W {
    let idx = |p: W, x: W, xi: u32| match (p, x) {
        (W::Arg(r, k), W::Other | W::Mixed(..))
            if r < 4 && x.backward() == 0 && x.params() & 1 << r == 0 =>
        {
            Some(W::Idx(r, k, xi, x.params()))
        }
        _ => None,
    };
    idx(a, b, bi)
        .or_else(|| idx(b, a, ai))
        .unwrap_or_else(|| add(a, b, false))
}

/// An exit, by its (block, inst index).
type At = (u32, usize);

/// The end of the bytes reached through a parameter with an access at an
/// index ([`W::Idx`]): its lent object's end, which the `Lent` checks.
const OPEN: i32 = i32::MAX;

/// A load or store through a parameter: (parameter, offset, width).
type Through = (u8, i32, u8);

/// Bytes `lo..hi` from an address.
type Span = (i32, i32);

/// A borrowed parameter passed on ([`Lends::passes`]): the callee's
/// register, the caller's own parameter, the constant added.
pub type Pass = (u8, u8, i32);

/// What one function's run found.
#[derive(Clone, Debug, Default)]
struct FnRun {
    /// Its parameters (a bit each) that aren't borrowed by what it does
    /// with them itself.
    escaped: u8,
    /// The bytes it reaches through each parameter: the lowest and the
    /// end of the highest offset.
    reach: BTreeMap<u8, (i32, i32)>,
    /// What each direct call (and tail call to a known function) passes
    /// in the callee's parameters r0-r3: (callee, its register, the
    /// value), by the exit's (block, inst index).
    passes: BTreeMap<At, (u32, Vec<(u8, W)>)>,
    /// Its loads and stores through a parameter, by (block, inst index):
    /// (parameter, offset, width).
    through: BTreeMap<(u32, usize), (u8, i32, u8)>,
    /// Of `through`, those at an index: the index's inst in the block.
    index: BTreeMap<At, u32>,
    /// Parameters in addresses with no known lower bound (e.g. q - i).
    unbounded: u8,
    /// Indexed accesses whose index may be negative as an i32.
    signed: BTreeSet<At>,
    /// The parameters (a bit each) spilled to each frame word: borrowed
    /// only if no lent address reaches it.
    spills: Vec<(u8, i32)>,
    /// Why each parameter escaped, for `GBAA_LEND_DEBUG`: (block, what).
    whys: Vec<(u8, &'static str)>,
    /// The exits of `passes` that are tail calls (or falls into another
    /// function's entry): the callee's registers come by `Regs`, which
    /// can't hold a host local, so it borrows nothing there.
    tails: BTreeSet<At>,
}

fn esc(out: &mut FnRun, m: u8, why: &'static str) {
    if m & !out.escaped != 0 {
        out.whys.push((m & !out.escaped, why));
    }
    out.escaped |= m;
}

/// What the program's run needs of the rest of it.
pub trait LendEnv {
    /// The registers r0-r3 a direct call to `f` reads (bit `n` for rN),
    /// and whether they are known (its summary has no hole).
    fn params(&self, f: u32) -> (u8, bool);
    /// The registers r0-r3 a caller may read after `f` returns.
    fn read_after(&self, f: u32) -> u8;
    /// The registers r4-r11 a direct call to `f` passes it (bit `n` for
    /// rN), which it reads as they came.
    fn takes(&self, f: u32) -> u16;
    /// Whether a pointer call may reach `f`.
    fn taken(&self, f: u32) -> bool;
}

#[derive(Clone, PartialEq, Eq)]
struct State {
    regs: [W; 16],
    /// The parameters each flag (N, Z, C, V) was made from: a compare's
    /// flags, or a flag-setting add's never read.
    flags: [u8; 4],
    /// What the run knows its frame's words hold, by offset from the
    /// entry sp: a parameter spilled (agbcc keeps one there across calls).
    words: BTreeMap<i32, W>,
}

/// `frame`: the function's own, whose escaping slots a callee may write
/// (a word spilled there isn't known after a call).
fn run(
    entry: u32,
    blocks: &BTreeMap<u32, FBlock>,
    frame: Option<&Frame>,
    stack: &StackParams,
    env: &dyn LendEnv,
) -> FnRun {
    // A word a callee may write other than through a lent address (which
    // the program's lends check after: [`FnRun::spills`]).
    let escapes = |k: i32| {
        frame.is_none_or(|f| {
            f.lost
                || f.slots.iter().any(|s| {
                    s.escapes & !(Kind::Call as u8) != 0 && s.lo < k + 4 && k < s.hi.max(s.lo + 1)
                })
        })
    };
    let mut out = FnRun::default();
    let mut unknown_words = BTreeSet::new();
    let mut regs = [W::Other; 16];
    for (r, w) in regs.iter_mut().enumerate().take(4) {
        *w = W::Arg(r as u8, 0);
    }
    regs[13] = W::Arg(13, 0);
    let mut ins: BTreeMap<u32, State> = BTreeMap::new();
    let mut work = Vec::new();
    if blocks.contains_key(&entry) {
        ins.insert(
            entry,
            State {
                regs,
                flags: [0; 4],
                words: BTreeMap::new(),
            },
        );
        work.push(entry);
    }
    let mut steps = 0;
    let flow = |to: u32, s: &State, ins: &mut BTreeMap<u32, State>, work: &mut Vec<u32>| {
        if !blocks.contains_key(&to) {
            return;
        }
        // An index is its block's value alone.
        let s = &State {
            regs: s.regs.map(W::plain),
            flags: s.flags,
            words: s.words.iter().map(|(k, v)| (*k, v.plain())).collect(),
        };
        let next = match ins.get(&to) {
            Some(old) => State {
                regs: std::array::from_fn(|r| old.regs[r].join(s.regs[r])),
                flags: std::array::from_fn(|f| old.flags[f] | s.flags[f]),
                words: old
                    .words
                    .iter()
                    .filter_map(|(k, v)| Some((*k, v.join(*s.words.get(k)?))))
                    .collect(),
            },
            None => s.clone(),
        };
        if ins.get(&to) != Some(&next) {
            ins.insert(to, next);
            work.push(to);
        }
    };
    while let Some(key) = work.pop() {
        steps += 1;
        if steps > 64 * blocks.len() + 64 {
            out.escaped = 0xf;
            break;
        }
        let b = &blocks[&key];
        let mut s = ins[&key].clone();
        let mut vals = vec![W::Other; b.insts.len()];
        let mut return_word: Option<W> = None;
        for (i, inst) in b.insts.iter().enumerate() {
            let val = |x: analysis::ir::ValueId| vals[x.index()];
            // A skipped instruction's timing: no use of what it reads.
            if let (Some(g), false) = (inst.guard, matches!(inst.op, Op::Timing(_))) {
                esc(&mut out, val(g).params(), "guard");
            }
            let guarded = inst.guard.is_some();
            let nonnegative = |x: u32| match b.insts[x as usize].op {
                Op::Bin(BinOp::And, a, b) => [val(a), val(b)]
                    .iter()
                    .any(|v| matches!(*v, W::Const(0..=0x7fff_ffff))),
                Op::Load { width, .. } => super::width(width) < 4,
                _ => false,
            };
            let v = match inst.op {
                Op::Const(c) | Op::Pool(c) => W::Const(c),
                Op::Bit(x) => W::Const(x as u32),
                // sp is word-aligned: a frame address's low bits are known.
                Op::Bin(BinOp::And, a, c)
                    if matches!((val(a), val(c)), (W::Arg(13, _), W::Const(0..=3))) =>
                {
                    match (val(a), val(c)) {
                        (W::Arg(_, k), W::Const(c)) => W::Const(k as u32 & c),
                        _ => unreachable!(),
                    }
                }
                // A rotation's amount, from a known one.
                Op::Shift {
                    kind: armv4t::sem::ShiftType::Lsl,
                    v,
                    amount,
                } if matches!((val(v), val(amount)), (W::Const(_), W::Const(0..=31))) => {
                    match (val(v), val(amount)) {
                        (W::Const(x), W::Const(n)) => W::Const(x << n),
                        _ => unreachable!(),
                    }
                }
                // An unaligned load's rotation, from the address's low
                // bits: a borrowed access is checked aligned, so these
                // are known, not a use of the pointer.
                Op::Bin(BinOp::And, a, c)
                    if matches!(val(a), W::Arg(..)) && matches!(val(c), W::Const(0..=3)) =>
                {
                    W::Other
                }
                // `adds r4, r0, #0` (agbcc's move): its carry and
                // overflow are clear whatever r0 is.
                Op::AdcCarry { b, c, .. } | Op::AdcOverflow { b, c, .. }
                    if val(b) == W::Const(0) && val(c) == W::Const(0) =>
                {
                    W::Const(0)
                }
                // A null check of a borrowed pointer (`cmp r0, #0`, or
                // flags set by a move): never 0, never negative, and its
                // subtract of 0 carries and doesn't overflow, whatever it is.
                Op::IsZero(x) | Op::TestBit { v: x, n: 31 } if val(x).is_ptr() => W::Const(0),
                Op::AdcCarry { a, b, c }
                    if val(a).is_ptr() && val(b) == W::Const(!0) && val(c) == W::Const(1) =>
                {
                    W::Const(1)
                }
                Op::AdcOverflow { a, b, c }
                    if val(a).is_ptr() && val(b) == W::Const(!0) && val(c) == W::Const(1) =>
                {
                    W::Const(0)
                }
                Op::GetReg(r) => s.regs[r.index()],
                Op::GetFlag(f) => W::mixed(s.flags[f as usize]),
                Op::SetFlag(f, x) => {
                    let m = val(x).params();
                    s.flags[f as usize] = if guarded { s.flags[f as usize] | m } else { m };
                    W::Other
                }
                Op::YieldFlag(..) => W::Other,
                Op::Bin(BinOp::Add, a, c) => add_index(val(a), val(c), a.0, c.0),
                Op::Bin(BinOp::Sub, a, c) => {
                    let w = add(val(a), val(c), true);
                    if matches!(val(c), W::Const(_)) {
                        w
                    } else {
                        w.with_backward(val(a).base())
                    }
                }
                // agbcc's `adds r0, r0, r3`: an index too.
                Op::Adc { a, b, c } if val(c) == W::Const(0) => add_index(val(a), val(b), a.0, b.0),
                // `sub r0, #4` is `r0 + !4 + 1`.
                Op::Adc { a, b: rhs, c } => {
                    // Subtraction with flags uses a + !rhs + carry.
                    let w = add(add(val(a), val(rhs), false), val(c), false);
                    if matches!(b.insts[rhs.index()].op, Op::Not(_))
                        && !matches!(val(rhs), W::Const(_))
                    {
                        w.with_backward(val(a).base())
                    } else {
                        w
                    }
                }
                Op::Shift { v, amount, .. } if val(amount) == W::Const(0) => val(v),
                Op::Not(a) if matches!(val(a), W::Const(_)) => match val(a) {
                    W::Const(c) => W::Const(!c),
                    _ => unreachable!(),
                },
                Op::Select { c, a, b } => {
                    let m = val(c).params();
                    let j = val(a).join(val(b));
                    if m == 0 {
                        j
                    } else {
                        W::mixed(m | j.params()).with_backward(j.backward())
                    }
                }
                Op::Load { width, addr } => {
                    match val(addr) {
                        W::Arg(r, k) if r < 4 => {
                            let n = super::width(width);
                            reach(&mut out, r, k, n);
                            out.through.insert((key, i), (r, k, n));
                        }
                        W::Idx(r, k, x, m) => {
                            let n = super::width(width);
                            reach(&mut out, r, k, n);
                            out.reach.get_mut(&r).unwrap().1 = OPEN;
                            out.through.insert((key, i), (r, k, n));
                            out.index.insert((key, i), x);
                            if !nonnegative(x) {
                                out.signed.insert((key, i));
                            }
                            esc(&mut out, m, "index");
                        }
                        W::Arg(13, k) => {
                            // Only an intact word carries pointer provenance.
                            // Partial reads could expose a synthetic local address.
                            let word = k & !3;
                            match s.words.get(&word).copied() {
                                Some(w) if k == word && super::width(width) == 4 => {
                                    return_word = Some(w)
                                }
                                Some(w) => esc(&mut out, w.params(), "partial spill reload"),
                                None => {
                                    unknown_words.insert(word);
                                }
                            }
                        }
                        w => {
                            out.unbounded |= w.backward();
                            esc(&mut out, w.params(), "load addr");
                        }
                    }
                    return_word.take().unwrap_or(W::Other)
                }
                Op::Store { width, addr, value } => {
                    match val(addr) {
                        W::Arg(r, k) if r < 4 => {
                            let n = super::width(width);
                            reach(&mut out, r, k, n);
                            out.through.insert((key, i), (r, k, n));
                        }
                        W::Idx(r, k, x, m) => {
                            let n = super::width(width);
                            reach(&mut out, r, k, n);
                            out.reach.get_mut(&r).unwrap().1 = OPEN;
                            out.through.insert((key, i), (r, k, n));
                            out.index.insert((key, i), x);
                            if !nonnegative(x) {
                                out.signed.insert((key, i));
                            }
                            esc(&mut out, m, "index");
                        }
                        W::Arg(13, k) => {
                            let n = super::width(width) as i32;
                            s.words.retain(|&o, _| o + 4 <= k || k + n <= o);
                            // A spill to a word nothing else reaches.
                            if n == 4 && k & 3 == 0 && !guarded && !escapes(k) {
                                let m = val(value).params();
                                if m != 0 {
                                    out.spills.push((m, k));
                                }
                                s.words.insert(k, val(value));
                                vals[i] = W::Other;
                                continue;
                            }
                        }
                        w => {
                            out.unbounded |= w.backward();
                            esc(&mut out, w.params(), "store addr");
                        }
                    }
                    esc(&mut out, val(value).params(), "store value");
                    W::Other
                }
                Op::SetReg(r, x) => {
                    let r = r.index();
                    s.regs[r] = if guarded {
                        s.regs[r].join(val(x))
                    } else {
                        val(x)
                    };
                    W::Other
                }
                Op::Exit(_) => {
                    exit(&mut out, entry, (key, i), &b.edges[&i], &s, env);
                    match &b.edges[&i] {
                        Edge::Goto(ks) | Edge::TailOr(ks) => {
                            for &k in ks {
                                flow(k, &s, &mut ins, &mut work);
                            }
                        }
                        Edge::Call { ret, target } => {
                            // Stack parameters carry guest addresses, never a Lent.
                            // Passing a spilled parameter here ends its borrow.
                            if let Some(ps) = target.and_then(|t| stack.get(&t))
                                && let Some((Some(sp), ..)) =
                                    frame.and_then(|f| f.calls.get(&(key, i)))
                            {
                                for &(lo, n) in ps {
                                    if n == 4 {
                                        let k = sp + lo;
                                        if let Some(w) = s.words.get(&k) {
                                            esc(&mut out, w.params(), "stack argument");
                                        } else {
                                            unknown_words.insert(k);
                                        }
                                    }
                                }
                            }
                            let mut after = s.clone();
                            for r in [0, 1, 2, 3, 12, 14] {
                                after.regs[r] = W::Other;
                            }
                            after.words.retain(|&k, _| !escapes(k));
                            flow(*ret, &after, &mut ins, &mut work);
                        }
                        Edge::Swi(next) => {
                            let mut after = s.clone();
                            for r in &mut after.regs[..4] {
                                *r = W::Other;
                            }
                            flow(*next, &after, &mut ins, &mut work);
                        }
                        Edge::Return | Edge::Tail(_) | Edge::Stop => {}
                    }
                    W::Other
                }
                // A pure op makes a value of what it reads; an effect
                // (a flag, the CPSR, a jump's target) with a parameter in
                // it is a use the lift can't print for a borrowed one.
                ref op => {
                    let m = op.operands().iter().fold(0, |m, &x| m | val(x).params());
                    if op.is_root() {
                        esc(&mut out, m, "effect");
                    }
                    W::mixed(m).with_backward(
                        op.operands()
                            .iter()
                            .fold(0, |mask, &x| mask | val(x).backward()),
                    )
                }
            };
            vals[i] = v;
        }
    }
    // Only a mixed address can hide a subtraction. Include mixed
    // arguments as the next function may dereference them.
    for (_, args) in out.passes.values() {
        for &(_, w) in args {
            out.unbounded |= w.backward();
        }
    }
    out.signed
        .retain(|at| !forward_index(entry, blocks, *at, out.index[at]));
    // A join or guarded store can lose a word. Include spills from
    // every path, even those visited after the reload or stack argument.
    let lost = out
        .spills
        .iter()
        .filter(|(_, k)| unknown_words.contains(k))
        .fold(0, |m, (bits, _)| m | bits);
    esc(&mut out, lost, "unknown spill");
    out
}

/// A one-block byte walk (e.g. memcpy) starts at zero and accesses
/// every index before advancing by one. No valid walk of a frame object
/// can reach the sign bit: it would first have to access 2 GiB in order.
/// Check *all* ways in, including exits before the access.
fn forward_index(entry: u32, blocks: &BTreeMap<u32, FBlock>, (key, i): At, x: u32) -> bool {
    use crate::native::bounds::{Sym, eval};
    let body = &blocks[&key];
    let Op::GetReg(reg) = body.insts[x as usize].op else {
        return false;
    };
    if key == entry
        || body.insts[i].guard.is_some()
        || !body
            .edges
            .values()
            .any(|e| matches!(e, Edge::Goto(ts) if ts.contains(&key)))
    {
        return false;
    }
    let r = reg.index();
    for (&from, block) in blocks {
        for (&end, edge) in &block.edges {
            match edge {
                Edge::Goto(ts) | Edge::TailOr(ts) if ts.contains(&key) => {}
                Edge::Call { ret, .. } | Edge::Swi(ret) if *ret == key => return false,
                _ => continue,
            }
            let mut regs = std::array::from_fn(|j| Some(Sym::reg(j)));
            let vals = eval(block.insts, &mut regs, end);
            if from == key {
                let mut step = Sym::reg(r);
                step.add = 1;
                if end <= i || vals[x as usize] != Some(Sym::reg(r)) || regs[r] != Some(step) {
                    return false;
                }
            } else if regs[r] != Some(Sym::konst(0)) {
                return false;
            }
        }
    }
    true
}

fn reach(out: &mut FnRun, r: u8, k: i32, n: u8) {
    let e = out.reach.entry(r).or_insert((k, k + n as i32));
    e.0 = e.0.min(k);
    e.1 = e.1.max(k + n as i32);
}

fn exit(out: &mut FnRun, entry: u32, at: (u32, usize), e: &Edge, s: &State, env: &dyn LendEnv) {
    let any = |regs: u16| {
        (0..16)
            .filter(|r| regs & 1 << r != 0 && *r != 13)
            .fold(0, |m, r| m | s.regs[r].params())
    };
    match e {
        Edge::Call {
            target: Some(t), ..
        }
        | Edge::Tail(Some(t)) => {
            let (params, _) = env.params(*t);
            let passed = (0..4u8)
                .filter(|r| params & 1 << r != 0)
                .map(|r| (r, s.regs[r as usize].plain()))
                .collect();
            out.passes.insert(at, (*t, passed));
            if let Edge::Tail(_) = e {
                out.tails.insert(at);
            }
            // r4-r11 a callee takes, r12, lr: not a borrowed parameter.
            let rest = env.takes(*t);
            esc(out, any(rest), "call rest");
        }
        Edge::Call { target: None, .. } | Edge::Tail(None) => esc(out, any(0x5fff), "ptr call"),
        Edge::Swi(_) => esc(out, any(0xf), "swi"),
        // What callers read of r0-r3 after it returns.
        Edge::Return => esc(out, any(env.read_after(entry) as u16), "return"),
        Edge::Goto(_) | Edge::TailOr(_) | Edge::Stop => {}
    }
    if let Edge::TailOr(_) = e {
        esc(out, any(0x5fff), "tailor");
    }
}

/// The program's borrowed parameters and lent slots.
#[derive(Clone, Debug, Default)]
pub struct Lends {
    /// Each function's borrowed parameters, a bit each (rN, r0-r3); only
    /// functions with one.
    pub borrowed: BTreeMap<u32, u8>,
    /// Borrowed parameters that may also carry guest addresses, directly
    /// or via another borrower. Their accesses can have bus effects.
    pub mixed: BTreeSet<(u32, u8)>,
    /// Slots reached outside the usual forward object by guest accesses.
    pub guest_slots: BTreeMap<u32, BTreeSet<i32>>,
    /// Each function's lent slots, by their `lo` ([`Frame::slots`]).
    pub lent: BTreeMap<u32, BTreeSet<i32>>,
    /// The pointer parameters considered: r0-r3 a function reads that some
    /// load or store reaches through, or some call passes on.
    pub pointers: usize,
    /// Each function's loads and stores through a borrowed parameter, by
    /// (block, inst index): (parameter, offset, width).
    pub through: BTreeMap<u32, BTreeMap<At, Through>>,
    /// Of `through`, those at an index (`pN.ld8x(k, i, F)`, checked
    /// against the `Lent`'s length): the index's inst in the block.
    pub index: BTreeMap<u32, BTreeMap<At, u32>>,
    /// The bytes each borrowed parameter reaches, by (function, register).
    pub reach: BTreeMap<(u32, u8), (i32, i32)>,
    /// Each function's lent objects, the host locals `native/lift-lent-print`
    /// prints: bytes `lo..hi` from the entry sp, the lent slots and the
    /// bytes their borrowers reach from each address lent, overlapping
    /// ones one object.
    pub objects: BTreeMap<u32, Vec<(i32, i32)>>,
    /// Each function's lent addresses passed to a borrowed parameter, by
    /// its call's exit: (the callee's register, the frame offset).
    pub lent_passes: BTreeMap<u32, BTreeMap<At, Vec<(u8, i32)>>>,
    /// Each function's borrowed parameters passed on to a borrowed
    /// parameter, by its call's exit: (the callee's register, its own
    /// parameter, the constant added).
    pub passes: BTreeMap<u32, BTreeMap<At, Vec<Pass>>>,
    /// The callee of each call in `lent_passes` and `passes`, by
    /// (function, its call's exit).
    pub callee: BTreeMap<(u32, At), u32>,
}

impl Lends {
    /// The sp-relative accesses into lent slots.
    pub fn accesses(&self, frames: &BTreeMap<u32, Frame>) -> usize {
        let mut n = 0;
        for (f, lent) in &self.lent {
            let fr = &frames[f];
            for p in fr.places.values() {
                if let super::Place::Exact(o, w) = p
                    && fr
                        .slots
                        .iter()
                        .any(|s| lent.contains(&s.lo) && s.lo < o + *w as i32 && *o < s.hi)
                {
                    n += 1;
                }
            }
        }
        n
    }
}

/// What [`lent_slots`] finds in one frame.
#[derive(Clone, Debug, Default)]
struct FrameLends {
    /// The lent slots, by `lo`.
    lent: BTreeSet<i32>,
    /// The frame addresses lent: each passed exactly, only to borrowed
    /// parameters, the bytes they reach all lent slots.
    good: BTreeSet<i32>,
    /// The slots some passed address may reach (lent or not), by `lo`. A
    /// slot that escapes by calls alone and isn't here escaped only by
    /// the frame's guess at an object's size: a lent address reaches no
    /// further than its borrowers do.
    reached: BTreeSet<i32>,
    /// The lent objects ([`Lends::objects`]).
    objects: Vec<(i32, i32)>,
}

/// Guest accesses a forward host slice cannot represent. Follow offsets
/// even through escaped parameters, independently of borrower selection.
/// A changing recursive offset or an excessively large graph falls back
/// to the whole frame.
fn access_bounds(
    runs: &BTreeMap<u32, FnRun>,
    t: u32,
    reg: u8,
    base: i32,
    sp: Option<i32>,
) -> Vec<Span> {
    let mut work = vec![(t, reg, base)];
    let mut seen = BTreeSet::new();
    let mut guest = Vec::new();
    while let Some((f, p, b)) = work.pop() {
        if !seen.insert((f, p, b)) {
            continue;
        }
        if seen.len() > 256 {
            return vec![(i32::MIN, OPEN)];
        }
        let Some(run) = runs.get(&f) else { continue };
        if run.unbounded & (1 << p) != 0 {
            return vec![(sp.unwrap_or(i32::MIN), OPEN)];
        }
        for (at, &(r, k, n)) in &run.through {
            if r != p {
                continue;
            }
            let start = b.wrapping_add(k);
            // No live caller object can extend below the call's SP.
            // At an interior pointer an arbitrary signed index may
            // reach any earlier slot, even for a single-byte access.
            if run.signed.contains(at) && sp != Some(start) {
                guest.push((sp.unwrap_or(i32::MIN).min(start), OPEN));
            } else if n > 1 && run.index.contains_key(at) {
                guest.push((start & !3, OPEN));
            } else if start < base && run.index.contains_key(at) {
                guest.push((start, OPEN));
            } else if start < base || start.rem_euclid(n as i32) != 0 {
                // An interior pointer can reach before object(base)
                // even with an aligned access. Compare against the
                // original argument after adding all forwarding offsets.
                let lo = start & -(n as i32);
                guest.push((lo, lo.saturating_add(n as i32)));
            }
        }
        for (callee, args) in run.passes.values() {
            for &(r, w) in args {
                if let W::Arg(q, k) = w
                    && q == p
                {
                    work.push((*callee, r, b.wrapping_add(k)));
                }
            }
        }
    }
    guest
}

/// The slots of `fr` lent, given what each of its calls' r0-r3 borrows
/// reach (`reach(exit, register)`, the bytes;
/// `None` if it isn't a borrowed parameter). A slot is lent when it
/// escapes by calls alone, lies below the entry sp, some lent address
/// reaches it and no other passed address may: an address passed any
/// other way reaches up to the saved registers, as the frame takes any
/// escape's object ([`super::resolve`]); a lent one only the bytes its
/// borrowers reach.
fn lent_slots(
    fr: &Frame,
    guest: &BTreeSet<usize>,
    ranges: &[Span],
    reach: impl Fn(&At, u8) -> Option<Span>,
) -> FrameLends {
    if fr.lost {
        return FrameLends::default();
    }
    // The slots an address passed any other way may reach, by index.
    let object = |k: i32| -> Vec<usize> {
        let Some(first) = fr
            .slots
            .iter()
            .position(|s| s.lo <= k && k < s.hi.max(s.lo + 1))
        else {
            return Vec::new();
        };
        let mut v = vec![first];
        let var = fr.object_end(k);
        for (j, s) in fr.slots.iter().enumerate().skip(first + 1) {
            if s.saved || (k < 0 && s.lo >= 0) || var.is_some_and(|e| s.lo >= e) {
                break;
            }
            v.push(j);
        }
        v
    };
    // The slots bytes `lo..hi` overlap.
    let span = |lo: i32, hi: i32| -> Vec<usize> {
        (0..fr.slots.len())
            .filter(|&j| {
                let s = &fr.slots[j];
                s.lo < hi && lo < s.hi.max(s.lo + 1)
            })
            .collect()
    };
    // Each address passed: the bytes it reaches if lent so far.
    let mut bases: BTreeMap<i32, Option<(i32, i32)>> =
        fr.passed_else.iter().map(|&k| (k, None)).collect();
    // The end of the object an address passed any other way at `k`
    // may reach, the saved registers' start (or the entry sp's): where
    // an indexed borrower's reach ends ([`OPEN`]).
    let end = |k: i32| {
        let first = *object(k).first()?;
        let top = fr.slots[first..]
            .iter()
            .find(|s| s.saved || (k < 0 && s.lo >= 0))
            .map(|s| s.lo)?;
        // Or the end of the C variable holding it ([`Frame::object_end`]).
        Some(fr.object_end(k).map_or(top, |e| e.min(top)))
    };
    for (at, ps) in &fr.lends {
        for &(reg, k) in ps {
            let r = reach(at, reg)
                .and_then(|(lo, hi)| match hi {
                    OPEN => Some((k + lo, end(k + lo)?)),
                    _ => Some((k + lo, k + hi)),
                })
                .filter(|&(_, hi)| hi <= 0);
            let e = bases.entry(k).or_insert(r);
            *e = match (*e, r) {
                (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                _ => None,
            };
        }
    }
    // A slot some access reaches at an offset its width doesn't divide:
    // the hardware's rounding picks its bytes, which a host local's
    // don't follow (as for [`Frame::locals`]).
    let odd = |j: usize| {
        let s = &fr.slots[j];
        fr.places.values().any(|p| {
            matches!(p, super::Place::Exact(o, n)
                if s.lo <= *o && *o < s.hi && o.rem_euclid(*n as i32) != 0)
        })
    };
    loop {
        let mut lent: BTreeSet<usize> = (0..fr.slots.len())
            .filter(|j| !guest.contains(j))
            .filter(|&j| fr.slots[j].escapes == Kind::Call as u8 && fr.slots[j].lo < 0 && !odd(j))
            .collect();
        for (&k, r) in &bases {
            if r.is_none() {
                for j in object(k) {
                    lent.remove(&j);
                }
            }
        }
        let mut changed = false;
        // A field accessed only by callees need have no caller slot.
        // Check the bytes themselves, including objects rejected on an
        // earlier iteration and therefore accessed through guest pointers.
        let bus = bases
            .iter()
            .filter(|(_, r)| r.is_none())
            .map(|(&k, _)| (k, end(k).unwrap_or(0)))
            .collect::<Vec<_>>();
        for r in bases.values_mut() {
            if let Some((lo, hi)) = *r
                && (!span(lo, hi).iter().all(|j| lent.contains(j))
                    || lo < hi && ranges.iter().chain(&bus).any(|&(a, b)| lo < b && a < hi))
            {
                *r = None;
                changed = true;
            }
        }
        if !changed {
            let mut reached = guest.clone();
            let mut good_slots = BTreeSet::new();
            for (&k, r) in &bases {
                match r {
                    Some((lo, hi)) => {
                        let sp = span(*lo, *hi);
                        good_slots.extend(sp.iter().copied());
                        reached.extend(sp);
                    }
                    None => reached.extend(object(k)),
                }
            }
            let lent: BTreeSet<usize> = lent.intersection(&good_slots).copied().collect();
            let spans = bases
                .values()
                .flatten()
                .copied()
                .chain(lent.iter().map(|&j| (fr.slots[j].lo, fr.slots[j].hi)));
            return FrameLends {
                objects: merge(spans),
                lent: lent.iter().map(|&j| fr.slots[j].lo).collect(),
                good: bases
                    .iter()
                    .filter(|(_, r)| r.is_some())
                    .map(|(&k, _)| k)
                    .collect(),
                reached: reached.iter().map(|&j| fr.slots[j].lo).collect(),
            };
        }
    }
}

/// `spans` with the overlapping ones made one, empty ones left out.
fn merge(spans: impl Iterator<Item = Span>) -> Vec<Span> {
    let mut v: Vec<Span> = spans.filter(|(lo, hi)| lo < hi).collect();
    v.sort();
    let mut out: Vec<Span> = Vec::new();
    for (lo, hi) in v {
        match out.last_mut() {
            Some(l) if lo < l.1 => l.1 = l.1.max(hi),
            _ => out.push((lo, hi)),
        }
    }
    out
}

/// The bytes each borrowed parameter reaches, through itself and the
/// borrowed parameters it passes itself on to, from its value: by
/// (function, register). One whose reach doesn't settle (a recursion
/// passing itself on further each time) is removed from the candidates
/// before retrying. Missing reach otherwise means no bytes touched.
fn reaches(
    runs: &BTreeMap<u32, FnRun>,
    borrowed: &mut BTreeMap<u32, u8>,
) -> Option<BTreeMap<(u32, u8), Span>> {
    let mut out: BTreeMap<(u32, u8), (i32, i32)> = BTreeMap::new();
    for (f, m) in borrowed.iter() {
        for (p, r) in &runs[f].reach {
            if m & 1 << p != 0 {
                out.insert((*f, *p), *r);
            }
        }
    }
    for round in 0..64 {
        let mut expanding = Vec::new();
        let mut changed = false;
        for (f, m) in borrowed.iter() {
            for (c, ps) in runs[f].passes.values() {
                for (r, w) in ps {
                    let W::Arg(p, k) = *w else { continue };
                    if p >= 4 || m & 1 << p == 0 {
                        continue;
                    }
                    let Some(&(lo, hi)) = out.get(&(*c, *r)) else {
                        continue;
                    };
                    let (lo, hi) = (lo + k, if hi == OPEN { OPEN } else { hi + k });
                    // A first insertion on the last round must also
                    // remove a candidate before the caller retries.
                    let old = out.get(&(*f, p)).copied();
                    let new = old.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi)));
                    if old != Some(new) {
                        out.insert((*f, p), new);
                        if round == 63 {
                            expanding.push((*f, p));
                        }
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            return Some(out);
        }
        for (f, p) in expanding {
            *borrowed.get_mut(&f).unwrap() &= !(1 << p);
        }
    }
    borrowed.retain(|_, m| *m != 0);
    None
}

/// The program's lends, from its functions' blocks and frames.
pub fn lends(
    funcs: &[(u32, BTreeMap<u32, FBlock>)],
    frames: &BTreeMap<u32, Frame>,
    stack: &StackParams,
    env: &dyn LendEnv,
) -> Lends {
    let runs: BTreeMap<u32, FnRun> = funcs
        .iter()
        .map(|(e, bs)| (*e, run(*e, bs, frames.get(e), stack, env)))
        .collect();
    // Who calls each function, and how: (caller, exit).
    let mut callers: BTreeMap<u32, Vec<(u32, At)>> = BTreeMap::new();
    for (f, r) in &runs {
        for (at, (t, _)) in &r.passes {
            callers.entry(*t).or_default().push((*f, *at));
        }
    }
    if std::env::var_os("GBAA_LEND_DEBUG").is_some() {
        for (f, fr) in frames {
            for (at, ps) in &fr.lends {
                let t = runs.get(f).and_then(|r| r.passes.get(at)).map(|(t, _)| *t);
                eprintln!("lend {f:#x}: lends {ps:?} to {t:x?} at {at:x?}");
            }
            if !fr.passed_else.is_empty() {
                eprintln!("lend {f:#x}: passes {:?} otherwise", fr.passed_else);
            }
        }
    }
    let mut pointers = 0;
    let mut borrowed: BTreeMap<u32, u8> = BTreeMap::new();
    for (f, r) in &runs {
        let (params, known) = env.params(*f);
        let used: u8 = r.reach.keys().fold(0, |m, &p| m | 1 << p)
            | r.passes
                .values()
                .flat_map(|(_, ps)| ps.iter())
                .fold(0, |m, (_, w)| m | w.params());
        let ptrs = params & used;
        pointers += ptrs.count_ones() as usize;
        if std::env::var_os("GBAA_LEND_DEBUG").is_some() {
            eprintln!(
                "lend {f:#x}: params {params:#x} known {known} pointers {used:#x} escaped {:#x} {:?} taken {}",
                r.escaped,
                r.whys,
                env.taken(*f)
            );
        }
        let ok = if known && !env.taken(*f) && callers.contains_key(f) {
            ptrs & !r.escaped
        } else {
            0
        };
        if ok != 0 {
            borrowed.insert(*f, ok);
        }
    }
    // Compute exclusions once, before any iteration drops a borrower.
    let mut guest = BTreeMap::new();
    let mut ranges = BTreeMap::new();
    let mut refused = BTreeSet::new();
    for (&f, fr) in frames {
        let bytes = ranges.entry(f).or_insert_with(Vec::new);
        let slots = guest.entry(f).or_insert_with(BTreeSet::new);
        for (at, args) in &fr.lends {
            let Some(&(t, _)) = runs.get(&f).and_then(|r| r.passes.get(at)) else {
                continue;
            };
            let sp = fr.calls.get(at).and_then(|c| c.0);
            for &(reg, k) in args {
                for (lo, hi) in access_bounds(&runs, t, reg, k, sp) {
                    refused.insert((f, *at, reg));
                    bytes.push((lo, hi));
                    for (j, s) in fr.slots.iter().enumerate() {
                        if !s.saved && s.lo < hi && lo < s.hi.max(s.lo + 1) {
                            slots.insert(j);
                        }
                    }
                }
            }
        }
    }
    loop {
        let mut changed = false;
        let Some(reach) = reaches(&runs, &mut borrowed) else {
            continue;
        };
        let mut fl: BTreeMap<u32, FrameLends> = BTreeMap::new();
        for (f, fr) in frames {
            let t_of =
                |at: &(u32, usize)| runs.get(f).and_then(|r| r.passes.get(at)).map(|(t, _)| *t);
            let l = lent_slots(fr, &guest[f], &ranges[f], |at, reg| {
                if refused.contains(&(*f, *at, reg)) {
                    return None;
                }
                let t = t_of(at)?;
                borrowed.get(&t).filter(|m| *m & 1 << reg != 0)?;
                let bytes = reach.get(&(t, reg)).copied().unwrap_or((0, 0));
                Some(bytes)
            });
            fl.insert(*f, l);
        }
        // A spilled parameter, in a word a passed address may reach.
        for (f, r) in &runs {
            for &(m, k) in &r.spills {
                let hit = fl.get(f).is_some_and(|l| {
                    frames[f].slots.iter().any(|s| {
                        l.reached.contains(&s.lo) && s.lo < k + 4 && k < s.hi.max(s.lo + 1)
                    })
                });
                if let Some(b) = borrowed.get_mut(f).filter(|b| **b & m != 0 && hit) {
                    if std::env::var_os("GBAA_LEND_DEBUG").is_some() {
                        eprintln!(
                            "lend {f:#x}: {m:#x} unborrowed: spilled at sp{k:+} a lent address reaches"
                        );
                    }
                    *b &= !m;
                    changed = true;
                }
            }
        }
        // Seed from actual frame arguments, then follow forwarded
        // parameters. A recursive cycle alone cannot supply a local.
        let mut work = Vec::new();
        for (f, l) in &fl {
            for (at, args) in &frames[f].lends {
                if let Some((t, _)) = runs.get(f).and_then(|run| run.passes.get(at)) {
                    for &(r, k) in args {
                        if l.good.contains(&k) {
                            work.push((*t, r));
                        }
                    }
                }
            }
        }
        let mut supplied = BTreeSet::new();
        while let Some((f, p)) = work.pop() {
            if !borrowed.get(&f).is_some_and(|m| m & 1 << p != 0) || !supplied.insert((f, p)) {
                continue;
            }
            for (t, args) in runs[&f].passes.values() {
                for &(r, w) in args {
                    if matches!(w, W::Arg(q, _) if q == p) {
                        work.push((*t, r));
                    }
                }
            }
        }
        // Only change a signature when a caller can actually lend.
        // Tail entries still come by Regs. Every onward use of a host
        // pointer must itself be borrowed, even for a mixed callee.
        let mut next = borrowed.clone();
        for (t, m) in &borrowed {
            for reg in 0..4u8 {
                if m & 1 << reg == 0 {
                    continue;
                }
                let ok_callers = supplied.contains(&(*t, reg))
                    && callers[t].iter().all(|(f, at)| !runs[f].tails.contains(at));
                let ok_passes = runs[t].passes.values().all(|(c, ps)| {
                    ps.iter().all(|(r, w)| match w {
                        W::Arg(p, _) if *p == reg => {
                            borrowed.get(c).is_some_and(|cm| cm & 1 << r != 0)
                        }
                        W::Mixed(mm, _) if mm & 1 << reg != 0 => false,
                        _ => true,
                    })
                });
                if !(ok_callers && ok_passes) && std::env::var_os("GBAA_LEND_DEBUG").is_some() {
                    eprintln!(
                        "lend {t:#x}: r{reg} unborrowed: callers {ok_callers} passes on {ok_passes}"
                    );
                }
                if !(ok_callers && ok_passes) {
                    let e = next.get_mut(t).unwrap();
                    *e &= !(1 << reg);
                    changed = true;
                }
            }
        }
        next.retain(|_, m| *m != 0);
        borrowed = next;
        if !changed {
            let through: BTreeMap<u32, BTreeMap<At, Through>> = borrowed
                .iter()
                .map(|(f, m)| {
                    let t = runs[f]
                        .through
                        .iter()
                        .filter(|(_, (p, _, _))| m & 1 << p != 0)
                        .map(|(k, v)| (*k, *v))
                        .collect();
                    (*f, t)
                })
                .collect();
            let index = borrowed
                .keys()
                .map(|f| {
                    let t = &through[f];
                    let i: BTreeMap<At, u32> = runs[f]
                        .index
                        .iter()
                        .filter(|(at, _)| t.contains_key(at))
                        .map(|(at, x)| (*at, *x))
                        .collect();
                    (*f, i)
                })
                .collect();
            let borrows = |t: u32, r: u8| borrowed.get(&t).is_some_and(|m| m & 1 << r != 0);
            let mut lent_passes: BTreeMap<u32, BTreeMap<At, Vec<(u8, i32)>>> = BTreeMap::new();
            let mut callee: BTreeMap<(u32, At), u32> = BTreeMap::new();
            for (f, l) in &fl {
                for (at, ps) in &frames[f].lends {
                    let Some((t, _)) = runs.get(f).and_then(|r| r.passes.get(at)) else {
                        continue;
                    };
                    let v: Vec<(u8, i32)> = ps
                        .iter()
                        .filter(|(r, k)| borrows(*t, *r) && l.good.contains(k))
                        .copied()
                        .collect();
                    if !v.is_empty() {
                        lent_passes.entry(*f).or_default().insert(*at, v);
                        callee.insert((*f, *at), *t);
                    }
                }
            }
            let mut passes: BTreeMap<u32, BTreeMap<At, Vec<Pass>>> = BTreeMap::new();
            for (f, m) in &borrowed {
                for (at, (t, ps)) in &runs[f].passes {
                    let v: Vec<Pass> = ps
                        .iter()
                        .filter_map(|(r, w)| match *w {
                            W::Arg(p, k) if p < 4 && m & 1 << p != 0 && borrows(*t, *r) => {
                                Some((*r, p, k))
                            }
                            _ => None,
                        })
                        .collect();
                    if !v.is_empty() {
                        passes.entry(*f).or_default().insert(*at, v);
                        callee.insert((*f, *at), *t);
                    }
                }
            }
            // A field touched only through a callee has no caller
            // slot, but its nonempty slice still needs storage.
            let objects = fl
                .iter()
                .filter(|(_, l)| !l.objects.is_empty())
                .map(|(f, l)| (*f, l.objects.clone()))
                .collect();
            let lent = fl
                .into_iter()
                .filter(|(_, l)| !l.lent.is_empty())
                .map(|(f, l)| (f, l.lent))
                .collect();
            // Seed guest arguments from the same two exceptions the
            // printer uses: an actual local or a forwarded borrow.
            let mut mixed = BTreeSet::new();
            let mut forwards = Vec::new();
            for (&t, &mask) in &borrowed {
                for &(f, at) in &callers[&t] {
                    for r in 0..4 {
                        if mask & 1 << r == 0 {
                            continue;
                        }
                        if let Some(&(_, p, _)) = passes
                            .get(&f)
                            .and_then(|m| m.get(&at))
                            .and_then(|ps| ps.iter().find(|x| x.0 == r))
                        {
                            forwards.push(((f, p), (t, r)));
                        } else if !lent_passes
                            .get(&f)
                            .and_then(|m| m.get(&at))
                            .is_some_and(|ps| ps.iter().any(|x| x.0 == r))
                        {
                            mixed.insert((t, r));
                        }
                    }
                }
            }
            loop {
                let n = mixed.len();
                for &(from, to) in &forwards {
                    if mixed.contains(&from) {
                        mixed.insert(to);
                    }
                }
                if n == mixed.len() {
                    break;
                }
            }
            return Lends {
                borrowed,
                mixed,
                guest_slots: guest
                    .into_iter()
                    .filter(|(_, js)| !js.is_empty())
                    .map(|(f, js)| (f, js.into_iter().map(|j| frames[&f].slots[j].lo).collect()))
                    .collect(),
                lent,
                pointers,
                through,
                index,
                reach,
                objects,
                lent_passes,
                passes,
                callee,
            };
        }
    }
}

/// The lift's [`LendEnv`]: from the summaries and the shapes; a
/// function's address is taken as for the frames
/// ([`super::FromSummaries`]), and a stand-in (`skip`) borrows nothing.
/// A shaped function's parameters are its shape's, known (the lift passes
/// those alone, whatever holes its summary has that don't touch them:
/// agbcc's `rect_union` masks a saved r8), and what a caller may read
/// after it is what its shape gives back (`native/lift-returns-read`): a
/// struct return's hidden pointer, returned in r0 and read by no caller,
/// prints as no result, so returning it is no use of it.
struct FromSummaries<'a> {
    sums: &'a crate::saves::Summaries,
    shapes: &'a BTreeMap<u32, crate::native::shape::Shape>,
    taken: BTreeSet<u32>,
    skip: &'a BTreeSet<u32>,
}

impl LendEnv for FromSummaries<'_> {
    fn params(&self, f: u32) -> (u8, bool) {
        if let Some(c) = self.shapes.get(&f) {
            return (c.params & 0xf, true);
        }
        match self.sums.get(f) {
            Some(s) => (s.params & 0xf, s.holes.is_empty() && !s.stopped),
            None => (0xf, false),
        }
    }

    fn takes(&self, f: u32) -> u16 {
        match self.sums.get(f) {
            Some(s) => (s.may_take() as u16) << 4,
            None => 0xff0,
        }
    }

    fn read_after(&self, f: u32) -> u8 {
        if let Some(c) = self.shapes.get(&f) {
            return c.results & 0xf;
        }
        match self.sums.get(f) {
            Some(s) if s.holes.is_empty() => ((s.read_after | s.results) & 0xf) as u8,
            _ => 0xf,
        }
    }

    fn taken(&self, f: u32) -> bool {
        self.taken.contains(&f) || self.skip.contains(&f)
    }
}

/// The lends of one lifted context's functions, whose `frames` are
/// [`super::of_code`]'s; `shapes`: the lift's; `skip`: the stand-ins.
pub fn of_code(
    ctx: &crate::func::Ctx,
    funcs: &[crate::func::Func],
    sums: &crate::saves::Summaries,
    shapes: &BTreeMap<u32, crate::native::shape::Shape>,
    frames: &BTreeMap<u32, Frame>,
    stack: &StackParams,
    skip: &BTreeSet<u32>,
) -> Lends {
    let all: BTreeSet<u32> = funcs.iter().map(|f| f.entry).collect();
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = funcs
        .iter()
        .map(|f| (f.entry, super::fblocks(ctx, f, &all)))
        .collect();
    let env = FromSummaries {
        sums,
        shapes,
        taken: super::taken(&all, ctx.rom),
        skip,
    };
    lends(&fs, frames, stack, &env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backward_reach_includes_the_forwarding_offset() {
        let mut forward = FnRun::default();
        forward.passes.insert((1, 0), (2, vec![(0, W::Arg(1, -2))]));
        let mut leaf = FnRun::default();
        leaf.through.insert((2, 0), (0, 1, 1));
        let runs = BTreeMap::from([(1, forward), (2, leaf)]);
        assert_eq!(access_bounds(&runs, 1, 1, -7, Some(-12)), vec![(-8, -7)]);
    }

    #[test]
    fn first_reach_on_last_round_still_makes_progress() {
        let mut runs = BTreeMap::new();
        let mut borrowed = BTreeMap::new();
        for f in 0..=64 {
            let mut run = FnRun::default();
            if f == 64 {
                run.reach.insert(0, (0, 4));
            } else {
                run.passes.insert((f, 0), (f + 1, vec![(0, W::Arg(0, 0))]));
            }
            runs.insert(f, run);
            borrowed.insert(f, 1);
        }
        assert!(reaches(&runs, &mut borrowed).is_none());
        assert!(!borrowed.contains_key(&0));
        assert_eq!(reaches(&runs, &mut borrowed).unwrap()[&(1, 0)], (0, 4));
    }
}
