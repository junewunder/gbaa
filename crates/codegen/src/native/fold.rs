//! Diamonds folded into one block, for a helper declared at one
//! (native/lift-task-struct; [`super::helpers`]).
//!
//! A diamond ([`super::clones::diamonds`]) is a block that leaves at its
//! one guarded exit to one arm and else goes on to the other, the arms
//! only loading and computing and going on to the same block. Katam's
//! `TaskGetStructPtr` is one: the task's `structOffset` as IWRAM bytes or,
//! with `flags & 0x10`, EWRAM words. The helpers' matcher takes
//! expression trees in one block, so a diamond whose fold has a declared
//! helper's text is folded before anything else sees the function: its
//! arms' ops are appended to the head (each register the arms read is
//! the head's value of it), each register or flag either arm writes is
//! written once, `Select { c: guard, a: taken arm's, b: else arm's }`
//! (an arm that doesn't write it gives the head's value), and the head
//! goes on to the join. The arm blocks go. A register one arm leaves is
//! dropped where the join writes it before reading it, else read from
//! the head only where the head wrote it: its entry value (a call's
//! clobbered result) would be read on both paths, a read the summaries
//! take as proven, where the original read it on neither.
//!
//! The fold runs both arms. It is exact only where that reads nothing the
//! diamond didn't: each load of an arm, after value numbering (an op of
//! the same operands is one value; a load joins an earlier one only with
//! no store, PSR or user-bank write between), is the other arm's or the
//! head's (after its last such write), and none reads a constant I/O
//! address. `TaskGetStructPtr`'s arms both load `structOffset`. An arm
//! must be its block's only way in (no other edge, table target or
//! function entry), unguarded, with no store, call or flag yield.

use crate::func::{Ctx, ExitInfo, Func, GBlock, Plan, exits};
use analysis::ir::{Block, Exit, Inst, Op, ValueId};
use armv4t::sem::{Flag, Reg};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// One diamond folded: its head's key, the arms' blocks' keys (gone), the
/// folded head, and the select written to each register, by inst.
#[derive(Clone, Debug)]
pub struct Fold {
    pub head: u32,
    pub gone: Vec<u32>,
    pub block: GBlock,
    pub selects: Vec<usize>,
}

/// Where each block of `f` is entered from: (block key, exit inst), or
/// `None` where an exit's targets aren't all known (a jump through a
/// register no table resolves).
fn preds(ctx: &Ctx, f: &Func) -> Option<BTreeMap<u32, Vec<(u32, usize)>>> {
    let mut out: BTreeMap<u32, Vec<(u32, usize)>> = BTreeMap::new();
    for b in f.blocks.values() {
        for x in exits(ctx, b) {
            let ExitInfo {
                index, at, thumb, ..
            } = x;
            let mut to = Vec::new();
            match x.plan {
                Plan::Static(k) | Plan::Rekey(k) => to.push(k),
                Plan::Call { ret, .. } | Plan::CallVia { ret, .. } => to.push(ret),
                Plan::Swi { next } => to.push(next),
                Plan::Dynamic { ret, target, local } => {
                    to.extend(ret);
                    to.extend(target);
                    if local && target.is_none() {
                        to.extend(ctx.table_targets(at, thumb)?);
                    }
                }
                Plan::Undefined { .. } | Plan::Unwind => {}
            }
            for k in to {
                out.entry(k).or_default().push((b.key, index));
            }
        }
    }
    Some(out)
}

/// Where a block's last exit goes: a constant jump or a fall.
fn next(insts: &[Inst]) -> Option<u32> {
    let last = insts.last()?;
    if last.guard.is_some() {
        return None;
    }
    match last.op {
        Op::Exit(Exit::Fallthrough(a)) => Some(a),
        Op::Exit(Exit::Jump(v)) => match insts[v.index()].op {
            Op::Const(a) | Op::Pool(a) => Some(a),
            _ => None,
        },
        _ => None,
    }
}

/// Whether the op stops a load from joining an earlier one.
fn barrier(op: &Op) -> bool {
    !(super::clones::inside(&Inst {
        op: *op,
        guard: None,
    }) || matches!(
        op,
        Op::SetReg(..)
            | Op::SetFlag(..)
            | Op::GetReg(_)
            | Op::GetFlag(_)
            | Op::Insn(_)
            | Op::Timing(_)
            | Op::YieldFlag(..)
    ))
}

/// The head being folded: its new insts and what the arms see.
struct Merge {
    insts: Vec<Inst>,
    /// Value numbering: an op of the same operands is one value.
    seen: HashMap<Op, ValueId>,
    /// The loads the head did after its last barrier.
    head_loads: BTreeSet<ValueId>,
    regs: [Option<ValueId>; 16],
    flags: [Option<ValueId>; 4],
}

/// One arm's appended values: what it writes, and the loads it reads.
#[derive(Default)]
struct Arm {
    regs: BTreeMap<u8, ValueId>,
    flags: BTreeMap<usize, ValueId>,
    loads: BTreeSet<ValueId>,
}

impl Merge {
    fn push(&mut self, op: Op) -> ValueId {
        let pure = super::clones::inside(&Inst { op, guard: None });
        if pure && let Some(&v) = self.seen.get(&op) {
            return v;
        }
        let v = ValueId(self.insts.len() as u32);
        self.insts.push(Inst { op, guard: None });
        if pure {
            self.seen.insert(op, v);
        }
        v
    }

    fn reg(&mut self, r: Reg) -> ValueId {
        match self.regs[r.index()] {
            Some(v) => v,
            None => {
                let v = self.push(Op::GetReg(r));
                self.regs[r.index()] = Some(v);
                v
            }
        }
    }

    fn flag(&mut self, f: Flag) -> ValueId {
        match self.flags[f.index()] {
            Some(v) => v,
            None => {
                let v = self.push(Op::GetFlag(f));
                self.flags[f.index()] = Some(v);
                v
            }
        }
    }

    /// Append `insts[range]`, an arm (a block's own values below `base`
    /// mapping to `map`'s), into the head: `None` where it does something
    /// an arm can't.
    fn arm(
        &mut self,
        insts: &[Inst],
        range: std::ops::Range<usize>,
        map: &mut [Option<ValueId>],
    ) -> Option<Arm> {
        let mut arm = Arm::default();
        for j in range {
            let inst = insts[j];
            if inst.guard.is_some() {
                return None;
            }
            let mut op = inst.op;
            for x in op.operands_mut() {
                *x = map[x.index()]?;
            }
            let v = match op {
                Op::GetReg(r) => self.reg(r),
                Op::GetFlag(f) => self.flag(f),
                Op::SetReg(r, x) => {
                    arm.regs.insert(r.0, x);
                    continue;
                }
                Op::SetFlag(f, x) => {
                    arm.flags.insert(f.index(), x);
                    continue;
                }
                Op::Insn(_) => {
                    self.insts.push(Inst { op, guard: None });
                    continue;
                }
                // The native lift prints neither.
                Op::Timing(_) | Op::YieldFlag(..) => continue,
                Op::Load { addr, .. } => {
                    if let Op::Const(a) | Op::Pool(a) = self.insts[addr.index()].op
                        && a >> 24 == 0x04
                    {
                        return None;
                    }
                    let v = self.push(op);
                    arm.loads.insert(v);
                    v
                }
                _ if super::clones::inside(&inst) => self.push(op),
                _ => return None,
            };
            map[j] = Some(v);
        }
        Some(arm)
    }
}

/// The diamond with its head at block `h` of `f`, folded, if it is one
/// the fold takes.
fn fold_at(
    h: &GBlock,
    by_start: &HashMap<u32, &GBlock>,
    preds: &BTreeMap<u32, Vec<(u32, usize)>>,
    entries: &BTreeSet<u32>,
) -> Option<Fold> {
    let insts = &h.block.insts;
    let xs: Vec<usize> = (0..insts.len())
        .filter(|&i| matches!(insts[i].op, Op::Exit(_)))
        .collect();
    let [side, end] = xs[..] else { return None };
    if end + 1 != insts.len() {
        return None;
    }
    let (Op::Exit(Exit::Jump(t)), Some(g)) = (insts[side].op, insts[side].guard) else {
        return None;
    };
    let (Op::Const(taken) | Op::Pool(taken)) = insts[t.index()].op else {
        return None;
    };
    let after = next(insts)?;
    let only_from = |b: &GBlock, exit: usize| {
        !entries.contains(&b.key)
            && b.key != h.key
            && preds.get(&b.key).is_some_and(|p| p[..] == [(h.key, exit)])
    };
    let ta = *by_start.get(&taken)?;
    let tinsts = &ta.block.insts;
    if !only_from(ta, side) || ta.block.thumb != h.block.thumb {
        return None;
    }
    let join = next(tinsts)?;
    // The else arm: the head's rest where it writes anything, else the
    // block it goes on to.
    let writes = insts[side + 1..end]
        .iter()
        .any(|i| !matches!(i.op, Op::Insn(_) | Op::Timing(_) | Op::YieldFlag(..)));
    let fall = match writes {
        true => None,
        false => {
            let fa = *by_start.get(&after)?;
            if !only_from(fa, end) || fa.key == ta.key || fa.block.thumb != h.block.thumb {
                return None;
            }
            Some(fa)
        }
    };
    let ejoin = match fall {
        None => after,
        Some(fa) => next(&fa.block.insts)?,
    };
    if ejoin != join
        || join == ta.block.start
        || join == h.block.start
        || fall.is_some_and(|fa| fa.block.start == join)
    {
        return None;
    }
    // The head up to its side exit, as it is.
    let mut m = Merge {
        insts: insts[..side].to_vec(),
        seen: HashMap::new(),
        head_loads: BTreeSet::new(),
        regs: [None; 16],
        flags: [None; 4],
    };
    let (mut head_wrote, mut head_wrote_flag) = ([false; 16], [false; 4]);
    for (i, inst) in insts[..side].iter().enumerate() {
        let v = ValueId(i as u32);
        match inst.op {
            Op::SetReg(r, _) => head_wrote[r.index()] = true,
            Op::SetFlag(fl, _) => head_wrote_flag[fl.index()] = true,
            _ => {}
        }
        if barrier(&inst.op) || inst.guard.is_some() {
            m.seen.clear();
            m.head_loads.clear();
        }
        match inst.op {
            Op::SetReg(r, x) => m.regs[r.index()] = inst.guard.is_none().then_some(x),
            Op::SetFlag(fl, x) => m.flags[fl.index()] = inst.guard.is_none().then_some(x),
            Op::GetReg(r) => m.regs[r.index()] = Some(v),
            Op::GetFlag(fl) => m.flags[fl.index()] = Some(v),
            _ => {}
        }
        // A register a guarded write leaves unknown is never read again:
        // `reg` would read it at the block's start.
        if inst.guard.is_none() && super::clones::inside(inst) {
            m.seen.entry(inst.op).or_insert(v);
            if matches!(inst.op, Op::Load { .. }) {
                m.head_loads.insert(v);
            }
        }
    }
    let guarded: BTreeSet<usize> = insts[..side]
        .iter()
        .filter_map(|i| match (i.op, i.guard) {
            (Op::SetReg(r, _), Some(_)) => Some(r.index()),
            _ => None,
        })
        .collect();
    let guarded_flags: BTreeSet<usize> = insts[..side]
        .iter()
        .filter_map(|i| match (i.op, i.guard) {
            (Op::SetFlag(f, _), Some(_)) => Some(f.index()),
            _ => None,
        })
        .collect();
    let read_guarded = |arm: &[Inst]| {
        arm.iter().any(|i| match i.op {
            Op::GetReg(r) => guarded.contains(&r.index()),
            Op::GetFlag(f) => guarded_flags.contains(&f.index()),
            _ => false,
        })
    };
    // The taken arm.
    if read_guarded(tinsts) {
        return None;
    }
    let mut tmap = vec![None; tinsts.len()];
    let tarm = m.arm(tinsts, 0..tinsts.len() - 1, &mut tmap)?;
    // The else arm: the head's rest reads the head's values as they are.
    let earm = match fall {
        None => {
            if read_guarded(&insts[side + 1..end]) {
                return None;
            }
            let mut map: Vec<Option<ValueId>> = (0..insts.len())
                .map(|i| (i < side).then_some(ValueId(i as u32)))
                .collect();
            m.arm(insts, side + 1..end, &mut map)?
        }
        Some(fa) => {
            let fi = &fa.block.insts;
            if read_guarded(fi) {
                return None;
            }
            let mut map = vec![None; fi.len()];
            m.arm(fi, 0..fi.len() - 1, &mut map)?
        }
    };
    // Exact only where neither arm loads what the other and the head
    // don't.
    let shared = |a: &Arm, b: &Arm| {
        a.loads
            .iter()
            .all(|l| b.loads.contains(l) || m.head_loads.contains(l))
    };
    if !shared(&tarm, &earm) || !shared(&earm, &tarm) {
        return None;
    }
    // A register (or flag) one arm writes and the other leaves: the fold
    // reads its old value on both paths. Where the head never wrote it,
    // that is the block's entry value (a call's clobbered result, say),
    // which no instruction read before: the summaries would take the
    // read as proven. So the join must write it before it reads it (the
    // write is dead, and goes), or the head must have written it.
    let jinsts = by_start.get(&join).map(|b| &b.block.insts[..]);
    let killed = |is_read: &dyn Fn(&Op) -> bool, is_write: &dyn Fn(&Op) -> bool| {
        jinsts.is_some_and(|js| {
            for i in js {
                if is_read(&i.op) || matches!(i.op, Op::Exit(_)) {
                    return false;
                }
                if is_write(&i.op) && i.guard.is_none() {
                    return true;
                }
            }
            false
        })
    };
    let mut selects = Vec::new();
    let regs: BTreeSet<u8> = tarm.regs.keys().chain(earm.regs.keys()).copied().collect();
    for r in regs {
        let both = tarm.regs.contains_key(&r) && earm.regs.contains_key(&r);
        if !both {
            let dead = killed(
                &|op| matches!(op, Op::GetReg(x) if x.0 == r),
                &|op| matches!(op, Op::SetReg(x, _) if x.0 == r),
            );
            if dead {
                continue;
            }
            // The head's value of a register a guarded write left unknown,
            // or its entry value.
            if guarded.contains(&(r as usize)) || !head_wrote[r as usize] {
                return None;
            }
        }
        let old = |m: &mut Merge| m.reg(Reg(r));
        let a = match tarm.regs.get(&r) {
            Some(&v) => v,
            None => old(&mut m),
        };
        let b = match earm.regs.get(&r) {
            Some(&v) => v,
            None => old(&mut m),
        };
        let v = if a == b {
            a
        } else {
            selects.push(m.insts.len());
            m.push(Op::Select { c: g, a, b })
        };
        m.insts.push(Inst {
            op: Op::SetReg(Reg(r), v),
            guard: None,
        });
    }
    let fl: BTreeSet<usize> = tarm
        .flags
        .keys()
        .chain(earm.flags.keys())
        .copied()
        .collect();
    for fi in fl {
        let flag = [Flag::N, Flag::Z, Flag::C, Flag::V]
            .into_iter()
            .find(|f| f.index() == fi)?;
        if !(tarm.flags.contains_key(&fi) && earm.flags.contains_key(&fi)) {
            let dead = killed(
                &|op| {
                    matches!(op, Op::GetFlag(x) if *x == flag)
                        || matches!(op, Op::GetCpsr | Op::GetSpsr)
                },
                &|op| matches!(op, Op::SetFlag(x, _) if *x == flag),
            );
            if dead {
                continue;
            }
            if guarded_flags.contains(&fi) || !head_wrote_flag[fi] {
                return None;
            }
        }
        let a = match tarm.flags.get(&fi) {
            Some(&v) => v,
            None => m.flag(flag),
        };
        let b = match earm.flags.get(&fi) {
            Some(&v) => v,
            None => m.flag(flag),
        };
        let v = if a == b {
            a
        } else {
            m.push(Op::BSelect { c: g, a, b })
        };
        m.insts.push(Inst {
            op: Op::SetFlag(flag, v),
            guard: None,
        });
    }
    m.insts.push(Inst {
        op: Op::Exit(Exit::Fallthrough(join)),
        guard: None,
    });
    let mut insns = h.insns.clone();
    insns.extend(ta.insns.iter().copied());
    let mut gone = vec![ta.key];
    if let Some(fa) = fall {
        insns.extend(fa.insns.iter().copied());
        gone.push(fa.key);
    }
    Some(Fold {
        head: h.key,
        gone,
        block: GBlock {
            key: h.key,
            block: Block {
                start: h.block.start,
                thumb: h.block.thumb,
                insts: m.insts,
            },
            insns,
            end: h.end,
        },
        selects,
    })
}

/// The diamonds of `f` the fold takes (none in a function run from
/// IWRAM, whose blocks have versions).
pub fn folds(ctx: &Ctx, f: &Func) -> Vec<Fold> {
    if f.overlay.is_some() || !f.variants.is_empty() {
        return Vec::new();
    }
    let Some(preds) = preds(ctx, f) else {
        return Vec::new();
    };
    let entries: BTreeSet<u32> = ctx.entries.iter().copied().collect();
    let by_start: HashMap<u32, &GBlock> = f.blocks.values().map(|b| (b.block.start, b)).collect();
    let mut out: Vec<Fold> = Vec::new();
    let mut used: BTreeSet<u32> = BTreeSet::new();
    for h in f.blocks.values() {
        if let Some(d) = fold_at(h, &by_start, &preds, &entries) {
            // One block in one fold only.
            if used.contains(&d.head) || d.gone.iter().any(|k| used.contains(k)) {
                continue;
            }
            used.insert(d.head);
            used.extend(d.gone.iter().copied());
            out.push(d);
        }
    }
    // A head that is another fold's arm was never folded twice; an arm
    // that is another's head neither.
    out
}

/// `f` with `folds` applied.
pub fn apply(f: &mut Func, folds: Vec<Fold>) {
    for d in folds {
        for k in &d.gone {
            f.blocks.remove(k);
        }
        f.blocks.insert(d.head, d.block);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::helpers;
    use analysis::ir::BinOp;
    use armv4t::sem::{ShiftType, Width};

    fn i(op: Op) -> Inst {
        Inst { op, guard: None }
    }

    fn v(n: u32) -> ValueId {
        ValueId(n)
    }

    fn gb(start: u32, insts: Vec<Inst>) -> GBlock {
        GBlock {
            key: start | 1,
            block: Block {
                start,
                thumb: true,
                insts,
            },
            insns: Vec::new(),
            end: start + 2,
        }
    }

    /// `ld16(r2 + off)`'s four insts from `n`: the register, the offset,
    /// the add and the load (its value at `n + 3`).
    fn field(n: u32, off: u32) -> Vec<Inst> {
        vec![
            i(Op::GetReg(Reg(2))),
            i(Op::Const(off)),
            i(Op::Bin(BinOp::Add, v(n), v(n + 1))),
            i(Op::Load {
                width: Width::Half,
                addr: v(n + 2),
            }),
        ]
    }

    /// Katam's lookup: if (ld16(t + 0x12) & 0x10) r0 = ld16(t + 6) * 4 +
    /// 0x2000000 (with r1 = 0x2000000 on the way) else r0 = ld16(t + 6) +
    /// 0x3000000, `t` r2 or, with `cur`, `gCurTask` loaded into r2 by the
    /// head. The else arm loads at `else_off`.
    fn lookup(cur: bool, else_off: u32) -> BTreeMap<u32, GBlock> {
        let mut head = vec![i(Op::Insn(0x200))];
        let t = if cur {
            head.push(i(Op::Pool(0x0300_35d0)));
            head.push(i(Op::Load {
                width: Width::Word,
                addr: v(1),
            }));
            head.push(i(Op::SetReg(Reg(2), v(2))));
            2
        } else {
            head.push(i(Op::GetReg(Reg(2))));
            1
        };
        let b = head.len() as u32;
        head.extend([
            i(Op::Const(0x12)),
            i(Op::Bin(BinOp::Add, v(t), v(b))),
            i(Op::Load {
                width: Width::Half,
                addr: v(b + 1),
            }),
            i(Op::Const(0x10)),
            i(Op::Bin(BinOp::And, v(b + 2), v(b + 3))),
            i(Op::IsZero(v(b + 4))),
            i(Op::Const(0x220)),
            Inst {
                op: Op::Exit(Exit::Jump(v(b + 6))),
                guard: Some(v(b + 5)),
            },
            i(Op::Exit(Exit::Fallthrough(0x210))),
        ]);
        let mut ewram = vec![i(Op::Insn(0x210))];
        ewram.extend(field(1, 6));
        ewram.extend([
            i(Op::Const(2)),
            i(Op::Shift {
                kind: ShiftType::Lsl,
                v: v(4),
                amount: v(5),
            }),
            i(Op::Pool(0x0200_0000)),
            i(Op::SetReg(Reg(1), v(7))),
            i(Op::Bin(BinOp::Add, v(6), v(7))),
            i(Op::SetReg(Reg(0), v(9))),
            i(Op::Const(0x230)),
            i(Op::Exit(Exit::Jump(v(11)))),
        ]);
        let mut iwram = vec![i(Op::Insn(0x220))];
        iwram.extend(field(1, else_off));
        iwram.extend([
            i(Op::Pool(0x0300_0000)),
            i(Op::Bin(BinOp::Add, v(4), v(5))),
            i(Op::SetReg(Reg(0), v(6))),
            i(Op::Exit(Exit::Fallthrough(0x230))),
        ]);
        // The join writes r1 (the EWRAM arm's alone) before it reads it.
        let join = vec![
            i(Op::Insn(0x230)),
            i(Op::Const(0)),
            i(Op::SetReg(Reg(1), v(1))),
            i(Op::Exit(Exit::Fallthrough(0x232))),
        ];
        [(0x200, head), (0x210, ewram), (0x220, iwram), (0x230, join)]
            .into_iter()
            .map(|(a, b)| (a | 1, gb(a, b)))
            .collect()
    }

    fn fold_of(f: &BTreeMap<u32, GBlock>) -> Option<Fold> {
        let h = &f[&0x201];
        let side = h.block.insts.len() - 2;
        let preds = BTreeMap::from([
            (0x221, vec![(0x201, side)]),
            (0x211, vec![(0x201, side + 1)]),
            (0x231, vec![(0x211, 12), (0x221, 8)]),
        ]);
        let by_start: HashMap<u32, &GBlock> = f.values().map(|b| (b.block.start, b)).collect();
        fold_at(h, &by_start, &preds, &BTreeSet::new())
    }

    fn texts(d: &Fold) -> Vec<String> {
        let insts = &d.block.block.insts;
        let (epochs, ats) = crate::native::clones::positions(insts);
        d.selects
            .iter()
            .flat_map(|&s| helpers::regions_at(insts, &epochs, &ats, s))
            .map(|r| r.text())
            .collect()
    }

    #[test]
    fn a_lookup_folds_into_one_select_on_the_task() {
        let d = fold_of(&lookup(false, 6)).expect("folds");
        assert_eq!(d.gone, vec![0x221, 0x211]);
        let insts = &d.block.block.insts;
        // r0's select; r1, the EWRAM arm's alone, dead at the join.
        assert_eq!(d.selects.len(), 1);
        assert!(!insts.iter().any(|x| matches!(x.op, Op::SetReg(Reg(1), _))));
        assert!(matches!(
            insts.last().unwrap().op,
            Op::Exit(Exit::Fallthrough(0x230))
        ));
        // One load of structOffset for both arms.
        let loads = insts
            .iter()
            .filter(|x| matches!(x.op, Op::Load { .. }))
            .count();
        assert_eq!(loads, 2);
        let t = texts(&d);
        assert!(
            t.iter().any(|t| t.contains("a0.wrapping_add(0x12u32)")
                && t.contains("0x2000000u32")
                && t.contains("0x3000000u32")),
            "{t:?}"
        );
    }

    #[test]
    fn the_lookup_of_gcurtask_has_the_task_passed_in_as_its_core() {
        let passed = texts(&fold_of(&lookup(false, 6)).unwrap());
        let cur = texts(&fold_of(&lookup(true, 6)).unwrap());
        // The r0 select's whole region on the task passed is its core
        // with gCurTask loaded in place.
        assert!(passed.iter().any(|p| cur.contains(p)), "{passed:?} {cur:?}");
        assert!(cur.iter().any(|c| c.contains("0x30035d0")), "{cur:?}");
    }

    #[test]
    fn arms_loading_different_fields_are_not_folded() {
        assert!(fold_of(&lookup(false, 8)).is_none());
    }

    #[test]
    fn an_arm_with_another_way_in_is_not_folded() {
        let f = lookup(false, 6);
        let h = &f[&0x201];
        let side = h.block.insts.len() - 2;
        let preds = BTreeMap::from([
            (0x221, vec![(0x201, side), (0x241, 3)]),
            (0x211, vec![(0x201, side + 1)]),
        ]);
        let by_start: HashMap<u32, &GBlock> = f.values().map(|b| (b.block.start, b)).collect();
        assert!(fold_at(h, &by_start, &preds, &BTreeSet::new()).is_none());
    }

    #[test]
    fn a_register_one_arm_writes_and_the_join_reads_is_not_folded() {
        // The head never wrote r1: its old value is the block's entry's.
        let mut f = lookup(false, 6);
        let j = f.get_mut(&0x231).unwrap();
        j.block.insts = vec![
            i(Op::GetReg(Reg(1))),
            i(Op::SetReg(Reg(2), v(0))),
            i(Op::Exit(Exit::Fallthrough(0x232))),
        ];
        assert!(fold_of(&f).is_none());
    }
}
