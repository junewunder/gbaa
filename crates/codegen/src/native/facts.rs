//! What a function's flow proves before its blocks print: the writes left
//! out as dead, its registers' field types and bases, and the I/O stores
//! whose `bank_sp` is redundant.

use super::*;

/// The facts `rN == rM + k` of one function ([`field_base::facts`]), by
/// key: at each block's start, and on each edge, by its blocks.
#[derive(Default)]
pub(super) struct FieldFacts {
    /// None are printed: a function in the `match` form for a save or
    /// restore, or with patched versions of its blocks.
    pub(super) off: bool,
    pub(super) inc: BTreeMap<u32, BTreeSet<field_base::Fact>>,
    pub(super) on: BTreeMap<(u32, u32), BTreeSet<field_base::Fact>>,
}

/// An object's start as a printed pointer: a register's local, or a
/// constant (named as data where it is, [`named`]).
fn base_text(b: field_base::Base) -> String {
    match b {
        field_base::Base::Reg(m) => format!("r{m}"),
        field_base::Base::Const(c) => format!("{c:#x}u32"),
    }
}

/// Whether an untyped store at `w` ([`FnPrinter::vsa_where`]) may reach
/// I/O, where it may set `IME` again and run a handler on the current
/// stack: so the lift banks sp before it. Not a stack store, nor one at a
/// constant or computed range wholly outside I/O.
pub(super) fn store_may_reach_io(w: Where) -> bool {
    match w {
        Where::Sp => false,
        Where::Const(r) | Where::Computed(r) => metrics::REGIONS[r] == "io",
        _ => true,
    }
}

impl FnPrinter<'_, '_> {
    /// Where the exit at inst `i` of block `b` (an index into `keys`)
    /// goes on in the function, for [`fields::flow`] and
    /// [`proven_types::flow`]: a call at its return site, with its callee.
    fn flow_succs(
        &self,
        keys: &[u32],
        index: &BTreeMap<u32, usize>,
        xs: &[Vec<ExitInfo>],
        b: usize,
        i: usize,
    ) -> Vec<(usize, fields::After)> {
        let Some(x) = xs[b].iter().find(|x| x.index == i) else {
            return Vec::new();
        };
        let to = |k: u32, after| index.get(&k).map(|&s| (s, after)).into_iter().collect();
        match x.plan {
            Plan::Static(k) | Plan::Rekey(k) => to(k, fields::After::Jump),
            Plan::Call { target, ret } => to(ret, fields::After::Call(Some(target))),
            Plan::CallVia { ret, .. }
            | Plan::Dynamic { ret: Some(ret), .. }
            | Plan::Swi { next: ret } => to(ret, fields::After::Call(None)),
            Plan::Dynamic {
                ret: None, target, ..
            } => {
                let thumb = self.f.blocks[&keys[b]].block.thumb;
                dyn_targets(self.ctx, self.holes, x.at, thumb, target)
                    .map(|ts| {
                        ts.into_iter()
                            .filter_map(|t| Some((*index.get(&t)?, fields::After::Jump)))
                            .collect()
                    })
                    .unwrap_or_default()
            }
            Plan::Undefined { .. } | Plan::Unwind => Vec::new(),
        }
    }

    /// The frame's word slot the access at inst `i` of block `b` is of.
    fn flow_slot(&self, keys: &[u32], b: usize, i: usize) -> Option<i32> {
        let (l, d, n) = self.frame?.local_at(&self.locals, keys[b], i)?;
        (l.word && d == 0 && n == 4).then_some(l.lo)
    }

    /// What this function does with its parameters, with no names file's
    /// type ([`proven_types`]; unit `native/lift-proven-pointer-types`):
    /// kept for the whole program's score, where the names files give
    /// one to score against.
    pub(super) fn proven_facts(&mut self) {
        if self.holes.types.is_none() {
            return;
        }
        let mut keys: Vec<u32> = vec![self.f.entry];
        keys.extend(self.f.blocks.keys().copied().filter(|&k| k != self.f.entry));
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = keys
            .iter()
            .map(|k| exits(self.ctx, &self.f.blocks[k]))
            .collect();
        let insts: Vec<&[Inst]> = keys
            .iter()
            .map(|k| &self.f.blocks[k].block.insts[..])
            .collect();
        let facts = proven_types::flow(
            &insts,
            |b, i| self.flow_succs(&keys, &index, &xs, b, i),
            |b, i| self.flow_slot(&keys, b, i),
        );
        self.soft.proven.insert(self.f.entry, facts);
    }

    /// The accesses of this function whose address the names files type
    /// ([`fields::flow`]; unit `native/lift-typed-access`), by block and
    /// inst. An exit goes on where [`FnPrinter::dead_writes`] has it: a
    /// call at its return site, with the callee's r0. Then those of them
    /// that index an element ([`fields::Indexed`]).
    #[allow(clippy::type_complexity)]
    pub(super) fn field_types(
        &self,
    ) -> (
        BTreeMap<(u32, usize), fields::At>,
        BTreeMap<(u32, usize), fields::Indexed>,
        BTreeMap<(u32, usize), fields::Indexed>,
        BTreeMap<(u32, usize), fields::Indexed>,
    ) {
        let Some(maps) = self.holes.fields.as_deref() else {
            return Default::default();
        };
        let mut keys: Vec<u32> = vec![self.f.entry];
        keys.extend(self.f.blocks.keys().copied().filter(|&k| k != self.f.entry));
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = keys
            .iter()
            .map(|k| exits(self.ctx, &self.f.blocks[k]))
            .collect();
        let insts: Vec<&[Inst]> = keys
            .iter()
            .map(|k| &self.f.blocks[k].block.insts[..])
            .collect();
        // The pointers stepped beside a `for`'s variable
        // ([`FnPrinter::ptr_cands`]).
        let mut steps = fields::Steps::default();
        for c in &self.ptr_cands {
            for k in &c.round {
                steps
                    .reads
                    .insert((index[k], c.reg), (c.by as i32).unsigned_abs());
            }
            steps.skip.insert((index[&c.latch], c.step));
        }
        // The registers an access's index may name where its block
        // doesn't read them (readable/index-fold-unread-register): r0-r12
        // live into the block, so every write that reaches it prints as
        // the register's local (none left out as dead, no block's own
        // `let`), but a pointer stepped beside a `for`, whose local keeps
        // its value from before the loop. None where [`field_base`]'s
        // printing is off (a catch point's, a restore's, variants').
        let stepped: u32 = self.ptr_cands.iter().fold(0, |m, c| m | live::reg(c.reg));
        let named: Vec<u16> = match self.field_in.off {
            true => Vec::new(),
            false => keys
                .iter()
                .map(|k| {
                    let l = self.live_in.get(k).copied().unwrap_or(0);
                    (l & 0x1fff & !stepped) as u16
                })
                .collect(),
        };
        let at = fields::flow_stepped(
            maps,
            self.f.entry,
            &insts,
            |b, i| self.flow_succs(&keys, &index, &xs, b, i),
            |b, i| self.flow_slot(&keys, b, i),
            &steps,
            &named,
        );
        let key = |(b, i): (usize, usize)| (keys[b], i);
        (
            at.access.into_iter().map(|(k, a)| (key(k), a)).collect(),
            at.index.into_iter().map(|(k, x)| (key(k), x)).collect(),
            // Only one used other than as an access's address, which
            // prints the element's field ([`fields::pointer_indexed`]).
            at.value
                .into_iter()
                .filter(|&((b, i), _)| {
                    let v = ValueId(i as u32);
                    insts[b].iter().any(|inst| match inst.op {
                        Op::Load { .. } => false,
                        Op::Store { value, .. } => value == v,
                        // A halfword or word access's alignment mask, or
                        // its rotate's amount.
                        Op::Bin(BinOp::And, a, m)
                            if a == v
                                && matches!(insts[b][m.index()].op,
                                    Op::Const(k) | Op::Pool(k) if [1, 3, !1, !3].contains(&k)) =>
                        {
                            false
                        }
                        ref op => op.operands().contains(&v),
                    })
                })
                .filter(|((b, _), x)| {
                    let global = konst(insts[*b], x.base).is_some();
                    fields::address_indexed(&maps.types, x, global, "", "", "").is_some()
                })
                .map(|(k, x)| (key(k), x))
                .collect(),
            at.stepped.into_iter().map(|(k, x)| (key(k), x)).collect(),
        )
    }

    /// The writes of r0-r12 and the flags nothing printed reads after
    /// them, by block ([`live::dead`]; unit `native/lift-dead-writes`), as
    /// [`FnPrinter::exit`] prints each exit: a jump to a block reads what
    /// it does; a return its results; a direct call its parameters (a
    /// shaped callee's; all of r0-r3 for a four-register one) and the
    /// r4-r11 its callee takes, then what its return site reads; a call through
    /// `call_fn` r0-r11 (a `[[takes]]` site passes some of r4-r11); a
    /// `swi` r0-r3; anything into another function's extended entry, or
    /// that this function can't follow, everything. `--keep-dead-writes`
    /// prints them all the same, counted (`dead_flag_writes`).
    ///
    /// Also the writes of r0-r12 only their own block reads
    /// ([`live::block_local`]), which print as `let`s.
    #[allow(clippy::type_complexity)]
    pub(super) fn dead_writes(
        &self,
    ) -> (
        BTreeMap<u32, Vec<bool>>,
        BTreeMap<u32, live::Live>,
        BTreeMap<u32, Vec<Option<live::Local>>>,
    ) {
        let keys: Vec<u32> = self.f.blocks.keys().copied().collect();
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = self
            .f
            .blocks
            .values()
            .map(|gb| exits(self.ctx, gb))
            .collect();
        let insts: Vec<&[Inst]> = self
            .f
            .blocks
            .values()
            .map(|gb| &gb.block.insts[..])
            .collect();
        // (What it gives back of r4-r11, its returns read too.)
        // (And the flags it gives back: [`flag_gives`].)
        let results = live::low(self.returned())
            | live::high(self.gives(self.f.entry))
            | self
                .flags_given(self.f.entry)
                .fold(0, |l, fl| l | live::flag(fl));
        // What a direct call of `k` passes of r4-r11, and what it sets of
        // them after (given back: live before it too, so never a block's
        // own `let`).
        let high = |k: u32| live::high(self.passed(k) | self.echoes(k) | self.gives(k));
        let plain = |k: u32| self.passed(k) | self.echoes(k) | self.gives(k) == 0;
        let out = |b: usize, i: usize| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return (Vec::new(), live::ALL);
            };
            // Going on at `k`: its block, or (into another function, a
            // hole) everything.
            let to = |k: u32| match index.get(&k) {
                Some(&s) => (vec![s], 0),
                None => (Vec::new(), live::ALL),
            };
            let then = |k: u32, reads: live::Live| {
                let (s, l) = to(k);
                (s, l | reads)
            };
            match x.plan {
                Plan::Static(k) | Plan::Rekey(k) => to(k),
                // A call whose return site is no function's code (it never
                // returns): the `unreachable!` after it reads nothing
                // ([`FnPrinter::call_then`]).
                Plan::Call { target, ret }
                    if !index.contains_key(&ret) && !self.all.contains(&ret) =>
                {
                    let reads = match self.shape(target) {
                        Some(c) if plain(target) => {
                            live::low(c.params & !self.lent_regs(keys[b], i))
                        }
                        _ => live::low(0xf) | high(target),
                    };
                    (Vec::new(), reads)
                }
                // A shaped callee's call prints its parameters only, and
                // a `Lent` for each it borrows (native/lift-lent-print).
                Plan::Call { ret, .. } if self.divs.contains_key(&x.at) => then(ret, live::low(3)),
                Plan::Call { target, ret } => match self.shape(target) {
                    Some(c) if plain(target) => {
                        then(ret, live::low(c.params & !self.lent_regs(keys[b], i)))
                    }
                    _ => then(ret, live::low(0xf) | high(target)),
                },
                Plan::CallVia { reg, ret, .. } => then(
                    ret,
                    live::low(0xf) | live::high(0xff) | live::reg(reg.index()),
                ),
                Plan::Dynamic { ret: Some(ret), .. } => {
                    then(ret, live::low(0xf) | live::high(0xff))
                }
                // A plain return ([`FnPrinter::exit`]): its results.
                Plan::Dynamic { ret: None, .. } if !self.reads_target(x) => (Vec::new(), results),
                Plan::Dynamic {
                    ret: None, target, ..
                } => {
                    let thumb = self.f.blocks[&keys[b]].block.thumb;
                    let Ok(ts) = dyn_targets(self.ctx, self.holes, x.at, thumb, target) else {
                        return (Vec::new(), live::ALL);
                    };
                    // The return, or a tail call through `call_fn`; a
                    // closed table's targets only.
                    let fallback = if closed_jump(self.ctx, x.at, thumb) {
                        0
                    } else {
                        results | live::low(0xf)
                    };
                    let mut out = (Vec::new(), fallback);
                    for t in ts {
                        let (s, l) = to(t);
                        out.0.extend(s);
                        out.1 |= l;
                    }
                    out
                }
                Plan::Swi { next } => {
                    let reads = match self.f.blocks[&keys[b]].block.insts[x.index].op {
                        Op::Exit(Exit::Swi { comment, .. }) => {
                            swi_reads(runtime::bios::number(comment, x.thumb))
                        }
                        _ => 0xf,
                    };
                    then(next, live::low(reads))
                }
                Plan::Undefined { trap: true } => (Vec::new(), 0),
                Plan::Undefined { trap: false } => (Vec::new(), live::ALL),
                // A context restore's jump passes r0-r12 and sp on
                // ([`FnPrinter::exit`]).
                Plan::Unwind => {
                    let sets = self.jumps.unwinds.get(&x.at).copied().unwrap_or(0);
                    let mut l = live::low(0xf) | live::reg(13);
                    for r in (4..13).filter(|r| sets & 1 << r != 0) {
                        l |= live::reg(r);
                    }
                    (Vec::new(), l)
                }
            }
        };
        // The exits that print their reads through the block's names
        // ([`FnPrinter::reg`]): a direct call but a taker's (its
        // arguments; it sets its results) returning to a block of this
        // function's, and a plain return.
        let by_name = |b: usize, i: usize| {
            let x = xs[b].iter().find(|x| x.index == i)?;
            match x.plan {
                Plan::Call { target, ret } if plain(target) && index.contains_key(&ret) => {
                    Some(live::low(
                        self.shape(target)
                            .map_or(0xf, |c| c.results | self.clobbers(target)),
                    ))
                }
                Plan::Dynamic { ret: None, .. } if !self.reads_target(x) => Some(0),
                _ => None,
            }
        };
        // What an exit sets as printed: such a call's results (and what
        // its callee clobbers unread: [`FnPrinter::clobbers`]), and a BIOS
        // call's ([`swi_writes`]).
        let kills = |b: usize, i: usize| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return 0;
            };
            match (x.plan, &insts[b][i].op) {
                (Plan::Swi { .. }, Op::Exit(Exit::Swi { comment, .. })) => {
                    live::low(swi_writes(runtime::bios::number(*comment, x.thumb)))
                }
                _ => by_name(b, i).unwrap_or(0),
            }
        };
        let (dead, live_in) = live::dead_and_live_killing(&insts, out, kills);
        let local = live::block_local(&insts, &live_in, out, by_name);
        (
            keys.iter().copied().zip(dead).collect(),
            keys.iter().copied().zip(live_in).collect(),
            keys.into_iter().zip(local).collect(),
        )
    }

    /// The facts `rN == rM + k` at each block's start and on each edge
    /// ([`field_base`]), by key, over the edges [`FnPrinter::dead_writes`]'
    /// liveness takes ([`FnPrinter::field_edges`]).
    pub(super) fn field_bases(&self) -> FieldFacts {
        let keys: Vec<u32> = self.f.blocks.keys().copied().collect();
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = self
            .f
            .blocks
            .values()
            .map(|gb| exits(self.ctx, gb))
            .collect();
        let insts: Vec<&[Inst]> = self
            .f
            .blocks
            .values()
            .map(|gb| &gb.block.insts[..])
            .collect();
        let edges = |b: usize, i: usize| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return Vec::new();
            };
            self.field_edges(keys[b], x)
                .into_iter()
                .filter_map(|(k, kills)| {
                    Some(field_base::Edge {
                        to: *index.get(&k)?,
                        kills,
                    })
                })
                .collect()
        };
        let Some(&entry) = index.get(&self.f.entry) else {
            return FieldFacts::default();
        };
        let f = field_base::facts(&insts, entry, edges);
        FieldFacts {
            off: false,
            inc: f
                .inc
                .into_iter()
                .zip(keys.iter().copied())
                .filter_map(|(f, k)| Some((k, f?)))
                .filter(|(_, f)| !f.is_empty())
                .collect(),
            on: f
                .edges
                .into_iter()
                .map(|((a, b), f)| ((keys[a], keys[b]), f))
                .collect(),
        }
    }

    /// Where exit `x` of block `key` goes on, by key (some maybe no block
    /// of this function's), as [`FnPrinter::dead_writes`]' liveness has
    /// it, each with the registers its printed exit sets (bit `n` for
    /// rN): a direct call's r0-r3, r12 and the r4-r11 its callee takes or
    /// gives back; a call through a pointer or `call_fn` everything; a
    /// BIOS call r0-r3 and r12.
    fn field_edges(&self, key: u32, x: &ExitInfo) -> Vec<(u32, u16)> {
        const LOW: u16 = 0x100f;
        match x.plan {
            Plan::Static(k) | Plan::Rekey(k) => vec![(k, 0)],
            Plan::Call { target, ret } => {
                let high = self.passed(target) | self.echoes(target) | self.gives(target);
                vec![(ret, LOW | u16::from(high) << 4)]
            }
            Plan::CallVia { ret, .. } | Plan::Dynamic { ret: Some(ret), .. } => {
                vec![(ret, u16::MAX)]
            }
            Plan::Dynamic { ret: None, .. } if !self.reads_target(x) => Vec::new(),
            Plan::Dynamic {
                ret: None, target, ..
            } => {
                let thumb = self.f.blocks[&key].block.thumb;
                match dyn_targets(self.ctx, self.holes, x.at, thumb, target) {
                    Ok(ts) => ts.into_iter().map(|t| (t, 0)).collect(),
                    Err(_) => Vec::new(),
                }
            }
            Plan::Swi { next } => vec![(next, LOW)],
            Plan::Undefined { .. } | Plan::Unwind => Vec::new(),
        }
    }

    /// The start of the object `x` points `k` bytes into at inst `at` of
    /// the block printing now, printed, for an access's pointer
    /// ([`field_base::base_of`]): a constant (`gLevel + 0x54`, 0x54 into
    /// a `t::Level`, is `gLevel`, named as data where it is), or a
    /// register the block's start has live, so that its variable holds
    /// the value.
    pub(super) fn field_base(&self, at: usize, x: ValueId, k: u32) -> Option<String> {
        if self.field_in.off {
            return None;
        }
        let insts = &self.f.blocks[&self.cur].block.insts;
        if let Some(c) = konst(insts, x) {
            return Some(base_text(field_base::Base::Const(c.wrapping_sub(k))));
        }
        // A block no fact reaches still has its own sums.
        let none = BTreeSet::new();
        let inc = self.field_in.inc.get(&self.cur).unwrap_or(&none);
        let live = self.live_in.get(&self.cur).copied()?;
        field_base::base_of(insts, inc, at, x, k, live & !self.steps_left_out()).map(base_text)
    }

    /// The start of the object a `for`'s stepped pointer (register `reg`
    /// of the loop whose round is `round`, [`counted::Stepped`]) points
    /// `k` bytes into before the loop, printed: from the facts on the
    /// edges into the round ([`field_base::base_in`]), a constant or a
    /// register live at the round's start that nothing in the round
    /// writes, the printed exits included.
    pub(super) fn stepped_base(&self, reg: usize, round: &[u32], k: u32) -> Option<String> {
        if self.field_in.off {
            return None;
        }
        let inside: BTreeSet<u32> = round.iter().copied().collect();
        let mut on: Option<BTreeSet<field_base::Fact>> = None;
        let mut ok = live::ALL;
        for ((a, b), f) in &self.field_in.on {
            if !inside.contains(a) && inside.contains(b) {
                on = Some(match on {
                    None => f.clone(),
                    Some(o) => o.intersection(f).copied().collect(),
                });
                ok &= self.live_in.get(b).copied().unwrap_or(0);
            }
        }
        for &b in round {
            let gb = self.f.blocks.get(&b)?;
            for inst in &gb.block.insts {
                if let Op::SetReg(r, _) = inst.op {
                    ok &= !live::reg(r.index());
                }
            }
            for x in exits(self.ctx, gb) {
                for (_, kills) in self.field_edges(b, &x) {
                    ok &= !u32::from(kills);
                }
            }
        }
        field_base::base_in(&on?, reg as u8, k, ok & !self.steps_left_out()).map(base_text)
    }

    /// The registers a `for` steps whose step is left out (its variable,
    /// a pointer stepped beside it): their locals don't follow the
    /// machine's, so none is a base for [`FnPrinter::field_base`].
    fn steps_left_out(&self) -> u32 {
        let reg = |b: u32, i: usize| match self.f.blocks.get(&b).map(|gb| gb.block.insts[i].op) {
            Some(Op::SetReg(r, _)) => 1 << r.index(),
            _ => 0,
        };
        let fors = self.steps.iter().map(|(&b, &i)| reg(b, i));
        let ptrs = self
            .ptr_steps
            .iter()
            .flat_map(|(&b, is)| is.iter().map(move |&i| (b, i)))
            .map(|(b, i)| reg(b, i));
        fors.chain(ptrs).fold(0, |m, r| m | r)
    }

    /// Which stores of a block print a `bank_sp` before them (`cur` the
    /// block; `typed`, `objs` and `refs` from [`FnPrinter::accesses`]):
    /// those that may reach I/O ([`store_may_reach_io`]), as
    /// [`FnPrinter::block`] prints them, but a stack local's; none in a
    /// frameless function ([`FnPrinter::needs_bank`]).
    pub(super) fn store_banks(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        objs: &[Option<Obj>],
        refs: &[Option<HeapRef>],
    ) -> Vec<bool> {
        let mut pc = 0;
        insts
            .iter()
            .enumerate()
            .map(|(i, inst)| {
                if let Op::Insn(a) = inst.op {
                    pc = a;
                }
                let Op::Store { addr, .. } = inst.op else {
                    return false;
                };
                let local = self.in_local(i);
                let io = !local
                    && typed[i].is_none()
                    && objs[i].is_none()
                    && refs[i].is_none_or(|r| r.named)
                    && store_may_reach_io(self.vsa_where(insts, addr, pc));
                io && self.needs_bank()
            })
            .collect()
    }

    /// The stores and waits whose `bank_sp` is redundant, by block ([`banks::redundant`];
    /// unit `native/lift-bank-sp-once`): on every way to it the bank holds
    /// the same `r13`. Only a plain jump to one of the function's blocks
    /// keeps the bank; a call, a `swi`, a wait or anything leaving the
    /// function doesn't.
    pub(super) fn redundant_banks(&mut self) -> BTreeMap<u32, Vec<bool>> {
        let keys: Vec<u32> = self.f.blocks.keys().copied().collect();
        // Block 0 is the entry.
        let mut order = vec![self.f.entry];
        order.extend(keys.iter().copied().filter(|&k| k != self.f.entry));
        let index: BTreeMap<u32, usize> = order.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let cur = self.cur;
        let mut banks = Vec::new();
        for &k in &order {
            self.cur = k;
            let insts = &self.f.blocks[&k].block.insts;
            let (typed, objs, refs) = self.accesses(insts);
            banks.push(self.store_banks(insts, &typed, &objs, &refs));
        }
        self.cur = cur;
        let xs: Vec<Vec<ExitInfo>> = order
            .iter()
            .map(|k| exits(self.ctx, &self.f.blocks[k]))
            .collect();
        let insts: Vec<&[Inst]> = order
            .iter()
            .map(|k| &self.f.blocks[k].block.insts[..])
            .collect();
        let redundant = banks::redundant(&insts, &banks, |b, i| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return Vec::new();
            };
            let at = |k: u32, keeps: bool| index.get(&k).map(|&s| (s, keeps));
            match x.plan {
                Plan::Static(k) | Plan::Rekey(k) => at(k, x.idle == Idle::No).into_iter().collect(),
                Plan::Call { ret, .. }
                | Plan::CallVia { ret, .. }
                | Plan::Dynamic { ret: Some(ret), .. }
                | Plan::Swi { next: ret } => at(ret, false).into_iter().collect(),
                Plan::Dynamic {
                    ret: None, target, ..
                } => {
                    let thumb = self.f.blocks[&order[b]].block.thumb;
                    dyn_targets(self.ctx, self.holes, x.at, thumb, target)
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|t| at(t, false))
                        .collect()
                }
                Plan::Undefined { .. } | Plan::Unwind => Vec::new(),
            }
        });
        order.into_iter().zip(redundant).collect()
    }
}
