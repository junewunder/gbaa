// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! Counted and bounded loops as `for`: which loops of the plan are one, and
//! the pointers and counters stepped in them.

use super::*;

impl FnPrinter<'_, '_> {
    /// The plan's loops printed as `for` ([`counted`], unit
    /// `native/lift-for-loops`), into `fors`, each one's step into
    /// `steps`. A loop of one block `h`, not the function's entry, whose
    /// first exit is its guarded jump back to itself; one other block
    /// jumps to `h`, by one plain jump, leaving the variable a constant.
    /// The variable, one of r0-r12, is written once in `h` before the
    /// jump back (the step, under a guard too, as an ARM `strcc r3, [r1],
    /// #4` steps) and not read after it in the round; the run from what
    /// the jump in leaves known gives its range, round by round, guards
    /// and all.
    ///
    /// The `for` binding (`mut` where anything printed inside the loop
    /// writes it) shadows the register, and the step is left out. So
    /// after the last round's jump back isn't taken, `h` must write the
    /// register before reading it, or go only by plain jumps to blocks
    /// that don't read it before writing it ([`live`]); and no edge out
    /// of what is printed inside the loop goes to a block that reads it
    /// before writing it, as there the function's own local, which the
    /// loop didn't write, is read.
    ///
    /// `fall` is where falling off `seq` goes, as [`FnPrinter::seq`]
    /// prints it: a loop's, where falling out of it goes (a `for` tested
    /// at its start runs out there). Inside an inlined edge, taken as
    /// nowhere.
    pub(super) fn find_fors(&mut self, seq: &[plan::Node], fall: Option<usize>) {
        let len = seq.len();
        for (i, n) in seq.iter().enumerate() {
            let after = if i + 1 == len { fall } else { None };
            match n {
                plan::Node::Block { exits, .. } => {
                    for e in exits.iter().flat_map(|o| &o.edges) {
                        if let plan::How::Inline(s) = &e.how {
                            self.find_fors(s, None);
                        }
                    }
                }
                plan::Node::Loop { label, body } => {
                    let found = self
                        .counted_loop(*label, body)
                        .map(|(f, h, step)| (f, h, step, None))
                        .or_else(|| self.bounded_loop(*label, body, after));
                    if let Some((f, h, step, top)) = found
                        && !self.steps.contains_key(&h)
                    {
                        self.fors.insert(*label, f);
                        self.steps.insert(h, step);
                        if let Some(y) = top {
                            self.top_fors.insert(*label, y);
                        }
                    }
                    self.find_fors(body, None);
                }
                plan::Node::Labeled { label, body } => self.find_fors(body, Some(*label)),
                plan::Node::Region { .. } => {}
            }
        }
    }

    /// Loop `label` (`body`) as a `for` ([`FnPrinter::find_fors`]), with
    /// its block and the inst of its step.
    fn counted_loop(
        &self,
        label: usize,
        body: &[plan::Node],
    ) -> Option<(counted::For, u32, usize)> {
        let [plan::Node::Block { node, exits: outs }] = body else {
            return None;
        };
        let h = self.key_of(*node);
        if h == self.f.entry {
            return None;
        }
        let gb = &self.f.blocks[&h];
        let insts = &gb.block.insts;
        let xs = exits(self.ctx, gb);
        if xs.len() < 2 || xs.len() != outs.len() {
            return None;
        }
        let back = &xs[0];
        if !matches!(back.plan, Plan::Static(k) | Plan::Rekey(k) if k == h)
            || insts[back.index].guard.is_none()
            || !matches!(&outs[0].edges[..], [plan::Edge { to, how: plan::How::Continue(l) }] if to == node && *l == label)
        {
            return None;
        }
        // The one way in.
        let mut ins = Vec::new();
        for (&k, b) in &self.f.blocks {
            if k == h {
                continue;
            }
            for x in exits(self.ctx, b) {
                if self.jumps(&b.block.insts[x.index].op, &x).contains(&h) {
                    ins.push((k, x));
                }
            }
        }
        let [(p, ref px)] = ins[..] else { return None };
        if !matches!(px.plan, Plan::Static(_) | Plan::Rekey(_)) {
            return None;
        }
        let mut start = counted::State::unknown();
        counted::run(&self.f.blocks[&p].block.insts, &mut start, px.index);
        // The blocks printed inside the loop: those its exits inline; and
        // the edges out of them, to blocks printed outside it.
        let mut inside: Vec<u32> = Vec::new();
        let mut out_to: Vec<usize> = Vec::new();
        let mut todo: Vec<&plan::Node> = Vec::new();
        for e in outs[1..].iter().flat_map(|o| &o.edges) {
            match &e.how {
                plan::How::Inline(s) => todo.extend(s),
                plan::How::Continue(l) if *l == label => return None,
                _ => out_to.push(e.to),
            }
        }
        while let Some(n) = todo.pop() {
            match n {
                plan::Node::Block { node, exits } => {
                    inside.push(self.key_of(*node));
                    for e in exits.iter().flat_map(|o| &o.edges) {
                        match &e.how {
                            plan::How::Inline(s) => todo.extend(s),
                            // Back to `h` (not a way in, as it has one),
                            // or to an inner loop's start.
                            plan::How::Continue(l) if *l == label => return None,
                            plan::How::Continue(l) if inside.contains(&self.key_of(*l)) => {}
                            _ => out_to.push(e.to),
                        }
                    }
                }
                plan::Node::Loop { body, .. } | plan::Node::Labeled { body, .. } => {
                    todo.extend(body)
                }
                plan::Node::Region { .. } => return None,
            }
        }
        let others = |k: &u32| exits(self.ctx, &self.f.blocks[k]);
        for r in 0..13 {
            let bit = live::reg(r);
            let set = |i: &Inst| matches!(i.op, Op::SetReg(q, _) if q.index() == r);
            let get = |i: &Inst| matches!(i.op, Op::GetReg(q) if q.index() == r);
            let writes: Vec<usize> = (0..back.index).filter(|&i| set(&insts[i])).collect();
            let [step] = writes[..] else { continue };
            if insts[step..back.index].iter().any(get) {
                continue;
            }
            // After the jump back, until `h` writes it: no read, and only
            // plain jumps to blocks it isn't live in.
            let mut ok = true;
            for (i, inst) in insts.iter().enumerate().skip(back.index + 1) {
                if get(inst) {
                    ok = false;
                    break;
                }
                if set(inst) && inst.guard.is_none() {
                    break;
                }
                if let Some(x) = xs.iter().find(|x| x.index == i) {
                    let plain = matches!(x.plan, Plan::Static(t) | Plan::Rekey(t)
                        if self.live_in.get(&t).is_some_and(|l| l & bit == 0));
                    if !plain {
                        ok = false;
                        break;
                    }
                }
            }
            let live_out = out_to.iter().any(|&l| {
                self.live_in
                    .get(&self.key_of(l))
                    .is_none_or(|v| v & bit != 0)
            });
            if !ok || live_out {
                continue;
            }
            let Some(vs) = counted::values(insts, back.index, r, start.clone()) else {
                continue;
            };
            let Some(mut f) = counted::For::of(r, &vs) else {
                continue;
            };
            // Whether anything printed inside writes it: a write in `h`
            // or a block inside, or a call's results or a fall's.
            let calls = |xs: &[ExitInfo]| {
                xs.iter().any(|x| {
                    !matches!(x.plan, Plan::Static(t) | Plan::Rekey(t) if self.f.blocks.contains_key(&t))
                })
            };
            f.mutable = writes.len() < insts.iter().filter(|i| set(i)).count()
                || inside
                    .iter()
                    .any(|k| self.f.blocks[k].block.insts.iter().any(set))
                || (r < 4 && (calls(&xs) || inside.iter().any(|k| calls(&others(k)))));
            let mut all = inside.clone();
            all.push(h);
            f.ptrs = self.stepped_in(&f, h, back.index, &[h], &all, h);
            return Some((f, h, step));
        }
        None
    }

    /// The registers loop `f` steps beside its variable by a constant
    /// a round that may print as the element they are
    /// ([`counted::Stepped`]; unit `native/lift-for-index`), for the
    /// typed flow to name ([`FnPrinter::stepped_ptrs`]). The variable
    /// starts at a constant and steps by 1. The register is written once
    /// in a round (`round`, `latch` last), by the latch before its jump
    /// back (`back`): itself plus a constant, unguarded; read nowhere
    /// after that in the latch, nor in what is printed inside the loop
    /// (`inside`) outside a round. Nothing but its reads in a round sees
    /// it: no exit of `inside` reads it (a call's parameters, a return's
    /// results), no call writes it, and it isn't live where an exit
    /// leaves the loop. So the printed register keeps its value from
    /// before the loop, and each read in a round, the element, prints
    /// the guest's value.
    fn stepped_in(
        &self,
        f: &counted::For,
        latch: u32,
        back: usize,
        round: &[u32],
        inside: &[u32],
        h: u32,
    ) -> Vec<counted::Stepped> {
        if self.holes.fields.is_none() || !(f.step == 1 || f.step == -1) {
            return Vec::new();
        }
        let insts = &self.f.blocks[&latch].block.insts;
        let dead_at = |t: u32, bit: live::Live| self.live_in.get(&t).is_some_and(|v| v & bit == 0);
        let konst = |x: ValueId| match insts[x.index()].op {
            Op::Const(c) | Op::Pool(c) => Some(c),
            _ => None,
        };
        let mut out = Vec::new();
        for r in (0..13).filter(|&r| r != f.reg) {
            let bit = live::reg(r);
            let set = |i: &Inst| matches!(i.op, Op::SetReg(q, _) if q.index() == r);
            let get = |i: &Inst| matches!(i.op, Op::GetReg(q) if q.index() == r);
            let sets: usize = round
                .iter()
                .map(|k| {
                    self.f.blocks[k]
                        .block
                        .insts
                        .iter()
                        .filter(|i| set(i))
                        .count()
                })
                .sum();
            if sets != 1 {
                continue;
            }
            let Some(st) = (0..back).find(|&i| set(&insts[i])) else {
                continue;
            };
            if insts[st].guard.is_some() || insts[st + 1..].iter().any(get) {
                continue;
            }
            // Itself plus a constant.
            let Op::SetReg(_, x) = insts[st].op else {
                continue;
            };
            let is_r = |v: ValueId| get(&insts[v.index()]);
            let by = match insts[x.index()].op {
                Op::Bin(BinOp::Add, a, b) if is_r(a) => konst(b),
                Op::Bin(BinOp::Add, a, b) if is_r(b) => konst(a),
                Op::Bin(BinOp::Sub, a, b) if is_r(a) => konst(b).map(u32::wrapping_neg),
                Op::Adc { a, b, c } if is_r(a) => {
                    match (&insts[b.index()].op, &insts[c.index()].op) {
                        (Op::Const(k) | Op::Pool(k), Op::Bit(false)) => Some(*k),
                        (Op::Not(n), Op::Bit(true)) => konst(*n).map(u32::wrapping_neg),
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some(by) = by.filter(|&b| b != 0 && (b as i32).unsigned_abs() <= 0x1_0000) else {
                continue;
            };
            // Read only in a round: not in what runs once the loop is done.
            if inside
                .iter()
                .filter(|k| !round.contains(k))
                .any(|k| self.f.blocks[k].block.insts.iter().any(get))
            {
                continue;
            }
            // No exit sees it but going round again, or where it is dead.
            let leaves = |t: u32| t != h && !inside.contains(&t) && !dead_at(t, bit);
            let mut ok = true;
            for k in inside {
                let on = round.contains(k);
                for x in exits(self.ctx, &self.f.blocks[k]) {
                    ok &= match x.plan {
                        Plan::Static(t) | Plan::Rekey(t) => !leaves(t),
                        Plan::Call { target, ret } => {
                            let hi = live::high(
                                self.passed(target) | self.echoes(target) | self.gives(target),
                            );
                            r >= 4
                                && hi & bit == 0
                                && !leaves(ret)
                                && !(on && self.gives(target) & 1 << (r - 4) != 0)
                        }
                        Plan::Swi { next } => r >= 4 && !leaves(next),
                        Plan::Undefined { trap } => trap,
                        _ => false,
                    };
                }
            }
            if !ok {
                continue;
            }
            // The element's index: rounds gone by, the way it steps; from
            // a start not a constant, the variable's first value, kept
            // before the loop ([`FnPrinter::first_lets`]).
            let up = (f.step > 0) == ((by as i32) > 0);
            let v = format!("r{}", f.reg);
            let first = match f.start {
                Some(k) => format!("{k:#x}u32"),
                None => format!("{v}_first"),
            };
            let index = match (up, f.start) {
                (true, Some(0)) => v,
                (true, _) => format!("{v}.wrapping_sub({first})"),
                (false, _) => format!("{first}.wrapping_sub({v})"),
            };
            out.push(counted::Stepped {
                reg: r,
                latch,
                step: st,
                by,
                round: round.to_vec(),
                index,
            });
        }
        out
    }

    /// The pointers stepped beside a `for`'s variable
    /// ([`FnPrinter::stepped_in`]) the typed flow names an element of at
    /// every read in a round, with the flow over the rest left as they
    /// are: their steps left out, their reads printed as the element
    /// (native/lift-for-index).
    pub(super) fn stepped_ptrs(&mut self) {
        let Some(maps) = self.holes.fields.clone() else {
            return;
        };
        let mut labels: BTreeMap<(u32, usize), usize> = BTreeMap::new();
        let mut cands: Vec<counted::Stepped> = Vec::new();
        for (&l, f) in &self.fors {
            for c in &f.ptrs {
                labels.insert((c.latch, c.step), l);
                cands.push(c.clone());
            }
        }
        // One loop's register only.
        let regs: Vec<(u32, usize)> = cands.iter().map(|c| (c.latch, c.reg)).collect();
        cands.retain(|c| regs.iter().filter(|&&(_, r)| r == c.reg).count() == 1);
        while !cands.is_empty() {
            self.ptr_cands = cands.clone();
            let (at, idx, elem, stepped) = self.field_types();
            let named = |c: &counted::Stepped| {
                c.round.iter().all(|k| {
                    let insts = &self.f.blocks[k].block.insts;
                    let end = if *k == c.latch { c.step } else { insts.len() };
                    (0..end).all(|i| {
                        !matches!(insts[i].op, Op::GetReg(q) if q.index() == c.reg)
                            || stepped.get(&(*k, i)).is_some_and(|x| {
                                fields::address_indexed(&maps.types, x, false, "", "", "").is_some()
                            })
                    })
                })
            };
            let n = cands.len();
            if std::env::var_os("GBAA_STEP_WHY").is_some() {
                for c in &cands {
                    eprintln!(
                        "step-why {:#010x} r{} by {:#x}: named {}",
                        self.f.entry,
                        c.reg,
                        c.by,
                        named(c)
                    );
                }
            }
            cands.retain(named);
            if cands.len() < n {
                continue;
            }
            for c in &cands {
                if c.index.contains("_first") {
                    self.first_lets.insert(labels[&(c.latch, c.step)]);
                }
                self.ptr_steps.entry(c.latch).or_default().push(c.step);
                for (&(k, i), x) in &stepped {
                    let is_c = c.round.contains(&k)
                        && matches!(self.f.blocks[&k].block.insts[i].op, Op::GetReg(q) if q.index() == c.reg);
                    if is_c {
                        self.ptr_reads
                            .insert((k, i), (x.clone(), format!("r{}", c.reg), c.index.clone()));
                        self.ptr_rounds.insert((k, i), (c.reg, c.round.clone()));
                    }
                }
            }
            self.soft.ptrs_stepped += cands.len() as u64;
            (self.field_at, self.field_idx, self.elem_addr) = (at, idx, elem);
            return;
        }
        self.ptr_cands.clear();
    }

    /// Loop `label` (`body`) as a `for` over a range [`bounds::prove`]
    /// proves (unit `native/lift-for-bounds`): a body of any number of
    /// blocks, whose one jump back to its start is its latch's; one way
    /// in from outside it. With its latch's key and the inst of its step.
    ///
    /// The counter is the register written once in a round (the blocks
    /// the latch is reached from without passing the start), by the latch
    /// before its jump back, and by no call there (r0-r3 by any, r4-r11 by
    /// one that gives them back); the bound's register written nowhere in
    /// a round, or the bound loaded from RAM each round, which no store
    /// that may run in a round reaches ([`FnPrinter::loaded_bound`];
    /// unit `native/lift-for-ram-bounds`). The binding shadows the
    /// counter, so: the latch reads it nowhere after its step, and its exits after the step go where it
    /// isn't live; no edge out of what is printed inside goes where it is.
    /// What is printed inside but runs once the loop is done may write it:
    /// the binding is `mut`. A pointer call in a round (whose writes
    /// aren't known) leaves the loop a `loop`.
    ///
    /// The range is tested by the latch's jump back, or by an exit of
    /// the latch's before its unguarded jump back, or by the loop's start
    /// ([`bounds::Test`]; unit `native/lift-for-top-tested`). A start
    /// that tests it runs nothing before its test, but flags dead where
    /// its exit goes (`after`, where falling out of the loop goes, so a
    /// `for` that runs out goes there too: with the label, the fourth
    /// item). Its rounds may be none, as the range's.
    fn bounded_loop(
        &self,
        label: usize,
        body: &[plan::Node],
        after: Option<usize>,
    ) -> Option<(counted::For, u32, usize, Option<usize>)> {
        let r = self.bounded_why(label, body, after);
        if std::env::var_os("GBAA_FOR_WHY").is_some() {
            match &r {
                Err(why) => eprintln!(
                    "for-why {:#010x} 'l{label} at {:#010x}: {why}",
                    self.f.entry,
                    self.key_of(label)
                ),
                Ok((f, _, _, top)) => eprintln!(
                    "for-why {:#010x} 'l{label}: a for, r{} {}{}",
                    self.f.entry,
                    f.reg,
                    f.range(),
                    if top.is_some() {
                        ", tested at its start"
                    } else {
                        ""
                    }
                ),
            }
        }
        r.ok()
    }

    /// [`FnPrinter::bounded_loop`], or why not (`GBAA_FOR_WHY` prints
    /// it).
    fn bounded_why(
        &self,
        label: usize,
        body: &[plan::Node],
        out_to: Option<usize>,
    ) -> Result<(counted::For, u32, usize, Option<usize>), String> {
        let h = self.key_of(label);
        if h == self.f.entry {
            return Err("the entry".into());
        }
        // The blocks printed inside, and each edge out of one: its block,
        // its exit's index among the block's exits, and its target.
        let mut inside: Vec<u32> = Vec::new();
        let mut edges: Vec<(u32, usize, u32)> = Vec::new();
        let mut start_outs: Option<&[plan::Out]> = None;
        let mut todo: Vec<&plan::Node> = body.iter().collect();
        while let Some(n) = todo.pop() {
            match n {
                plan::Node::Block { node, exits: outs } => {
                    let k = self.key_of(*node);
                    inside.push(k);
                    if k == h {
                        start_outs = Some(outs);
                    }
                    for (i, o) in outs.iter().enumerate() {
                        for e in &o.edges {
                            if let plan::How::Inline(s) = &e.how {
                                todo.extend(s);
                            }
                            edges.push((k, i, self.key_of(e.to)));
                        }
                    }
                }
                plan::Node::Loop { body, .. } | plan::Node::Labeled { body, .. } => {
                    todo.extend(body)
                }
                plan::Node::Region { .. } => return Err("a region inside".into()),
            }
        }
        // The one jump back.
        let backs: Vec<&(u32, usize, u32)> = edges.iter().filter(|e| e.2 == h).collect();
        let [&(l, bi, _)] = backs[..] else {
            return Err(format!("{} jumps back", backs.len()));
        };
        // The latch runs once a round: no way round from it back to it
        // but through the start (an inner loop's cycle).
        let mut seen: Vec<u32> = Vec::new();
        let mut go: Vec<u32> = vec![l];
        while let Some(k) = go.pop() {
            for e in edges
                .iter()
                .filter(|e| e.0 == k && e.2 != h && inside.contains(&e.2))
            {
                if e.2 == l {
                    return Err("the latch in an inner loop".into());
                }
                if !seen.contains(&e.2) {
                    seen.push(e.2);
                    go.push(e.2);
                }
            }
        }
        let lb = &self.f.blocks[&l];
        let lxs = exits(self.ctx, lb);
        let back = *lxs.get(bi).ok_or("no exit")?;
        let latch = &lb.block.insts;
        if !matches!(back.plan, Plan::Static(k) | Plan::Rekey(k) if k == h) {
            return Err("jump back not a jump".into());
        }
        // The round: the blocks the latch is reached from without passing
        // the start. The rest printed inside run once the loop is done.
        let mut round: Vec<u32> = vec![l];
        let mut go: Vec<u32> = vec![l];
        while let Some(k) = go.pop() {
            if k == h {
                continue;
            }
            for e in edges.iter().filter(|e| e.2 == k && inside.contains(&e.0)) {
                if !round.contains(&e.0) {
                    round.push(e.0);
                    go.push(e.0);
                }
            }
        }
        // Where the range may be tested: the jump back, guarded; else the
        // latch's last guarded exit before it, or the start's first exit.
        let mut tests: Vec<bounds::Test> = Vec::new();
        let mut top_why = String::new();
        if latch[back.index].guard.is_some() {
            tests.push(bounds::Test::Back);
        } else {
            if let Some(x) = lxs
                .iter()
                .rfind(|x| x.index < back.index && latch[x.index].guard.is_some())
            {
                tests.push(bounds::Test::Exit(x.index));
            }
            match self.start_test(h, l, &round, start_outs, out_to) {
                Ok((e, leaves)) => {
                    top_why = "start tests; ".into();
                    tests.push(bounds::Test::Top(&self.f.blocks[&h].block.insts, e, leaves))
                }
                Err(w) => top_why = format!("start: {w}; "),
            }
        }
        if tests.is_empty() {
            return Err(format!("jump back not a guarded jump; {top_why}"));
        }
        // What each part writes: each register a block sets, or a call or
        // `swi` may (all of them, a pointer call: unknown).
        let (mut written, mut by_calls, mut after): (u16, u16, u16) = (0, 0, 0);
        for k in &inside {
            let b = &self.f.blocks[k];
            let on = round.contains(k);
            let mut w: u16 = 0;
            for i in &b.block.insts {
                match i.op {
                    Op::SetReg(q, _) => w |= 1 << q.index(),
                    Op::SetCpsr { .. } | Op::SetUserReg(..) if on => {
                        return Err("a CPSR write".into());
                    }
                    Op::SetCpsr { .. } | Op::SetUserReg(..) => w = u16::MAX,
                    _ => {}
                }
            }
            let mut c: u16 = 0;
            for x in exits(self.ctx, b) {
                match x.plan {
                    Plan::Static(_) | Plan::Rekey(_) | Plan::Undefined { .. } | Plan::Unwind => {}
                    Plan::Call { target, .. } => c |= 0xf | u16::from(self.gives(target)) << 4,
                    Plan::Swi { .. } => c |= 0xf,
                    Plan::Dynamic { ret: None, .. } => {}
                    // One whose callee set is complete writes what a direct
                    // call of each would (unit
                    // `native/lift-for-ram-bounds-games`).
                    Plan::Dynamic { ret: Some(_), .. } | Plan::CallVia { .. } if on => {
                        let cs = self.ram_writes.via.get(&x.at).ok_or("a pointer call")?;
                        c |= 0xf;
                        for &t in cs {
                            c |= u16::from(self.gives(t)) << 4;
                        }
                    }
                    Plan::Dynamic { ret: Some(_), .. } | Plan::CallVia { .. } => c = u16::MAX,
                }
            }
            if on {
                written |= w;
                by_calls |= c;
            } else {
                after |= w | c;
            }
        }
        // The one way in, from outside.
        let mut ins = Vec::new();
        for (&k, b) in &self.f.blocks {
            if inside.contains(&k) {
                continue;
            }
            for x in exits(self.ctx, b) {
                if self.jumps(&b.block.insts[x.index].op, &x).contains(&h) {
                    ins.push((k, x));
                }
            }
        }
        let [(p, ref px)] = ins[..] else {
            return Err(format!("{} ways in", ins.len()));
        };
        if !matches!(px.plan, Plan::Static(_) | Plan::Rekey(_)) {
            return Err("way in not a jump".into());
        }
        // The block before the way in, by a plain jump its one way in (not
        // the entry, which its caller enters too): its guards and loads
        // hold at the way in ([`bounds::Before`]).
        let before = (p != self.f.entry)
            .then(|| {
                let mut ins = Vec::new();
                for (&k, b) in &self.f.blocks {
                    for x in exits(self.ctx, b) {
                        if self.jumps(&b.block.insts[x.index].op, &x).contains(&p) {
                            ins.push((k, x));
                        }
                    }
                }
                match ins[..] {
                    [(k, ref x)]
                        if k != p && matches!(x.plan, Plan::Static(_) | Plan::Rekey(_)) =>
                    {
                        Some(bounds::Before {
                            insts: &self.f.blocks[&k].block.insts,
                            exit: x.index,
                        })
                    }
                    _ => None,
                }
            })
            .flatten();
        let mut why = String::new();
        let kept = 0x1fff & !(written | by_calls);
        // sp too, where no block of the round sets it (a call gives it
        // back): a bound in a stack slot ([`FnPrinter::loaded_bound`]).
        let kept_sp = kept | u16::from(written & 1 << 13 == 0) << 13;
        for r in 0..13 {
            let bit = live::reg(r);
            let set = |i: &Inst| matches!(i.op, Op::SetReg(q, _) if q.index() == r);
            let get = |i: &Inst| matches!(i.op, Op::GetReg(q) if q.index() == r);
            let sets: usize = round
                .iter()
                .map(|k| {
                    self.f.blocks[k]
                        .block
                        .insts
                        .iter()
                        .filter(|i| set(i))
                        .count()
                })
                .sum();
            if sets == 1 && by_calls & 1 << r != 0 {
                why += &format!("r{r} written by a call; ");
            }
            if sets != 1 || by_calls & 1 << r != 0 {
                continue;
            }
            let Some(step) = (0..back.index).find(|&i| set(&latch[i])) else {
                continue;
            };
            if latch[step + 1..].iter().any(get) {
                why += &format!("r{r} read after its step; ");
                continue;
            }
            let dead_at = |t: u32| self.live_in.get(&t).is_some_and(|v| v & bit == 0);
            // The latch's exits after the step: plain jumps where it isn't
            // live.
            let after_ok = lxs.iter().filter(|x| x.index > step).all(
                |x| matches!(x.plan, Plan::Static(t) | Plan::Rekey(t) if t == h || dead_at(t)),
            );
            // Out of what's printed inside: where it isn't live.
            let out_ok = edges
                .iter()
                .filter(|e| !inside.contains(&e.2))
                .all(|e| dead_at(e.2));
            if !after_ok || !out_ok {
                why += &format!("r{r} read after the loop; ");
                continue;
            }
            let via = self.step_via(r, kept & !(1 << r), by_calls, l, h, &round, &edges);
            let mut proven = Err("");
            let mut by = None;
            for &t in &tests {
                proven = bounds::why(&bounds::Loop {
                    reg: r,
                    latch,
                    back: back.index,
                    way_in: &self.f.blocks[&p].block.insts,
                    enter: px.index,
                    kept: kept_sp & !(1 << r),
                    test: t,
                    via: &via,
                    before,
                });
                if proven.is_ok() {
                    by = Some(t);
                    break;
                }
            }
            let proven = match proven {
                Ok(p) => p,
                Err(w) => {
                    why += &format!("r{r}: {w}; ");
                    continue;
                }
            };
            let range = match &proven.load {
                None => proven.range,
                Some((li, a)) => match self.loaded_bound(l, *li, a, &round) {
                    Ok(t) => proven.range.replace(bounds::BOUND, &t),
                    Err(w) => {
                        why += &format!("r{r}: {w}; ");
                        continue;
                    }
                },
            };
            let top = match by {
                Some(bounds::Test::Top(..)) => out_to,
                _ => None,
            };
            let mut f = counted::For {
                reg: r,
                mutable: after & 1 << r != 0,
                first: proven.start.unwrap_or(0),
                last: 0,
                step: proven.by,
                text: Some(range),
                start: proven.start,
                ptrs: Vec::new(),
            };
            f.ptrs = self.stepped_in(&f, l, back.index, &round, &inside, h);
            return Ok((f, l, proven.step, top));
        }
        Err(if why.is_empty() {
            format!("{top_why}no counter")
        } else {
            format!("{top_why}{why}")
        })
    }

    /// A `for`'s bound loaded each round by the latch's inst `li` from
    /// `a` (over the registers at the loop's start; [`bounds::Proven`]),
    /// printed for the range's end where nothing that may run in a round
    /// (`round`'s blocks, the functions they call, the IRQ handlers;
    /// [`writes`]) stores to its bytes: a global's in RAM, kept off them;
    /// one through a pointer, with nothing in RAM stored to, but for the
    /// callees' own frames, the BIOS's words at IWRAM's top and, if none
    /// of its slots escape, this function's frame. One in a stack local
    /// the frame prints as a Rust local (none lent, so only this
    /// function's stores reach it), where no block of the round stores to
    /// it: the local.
    fn loaded_bound(
        &self,
        lk: u32,
        li: usize,
        a: &bounds::Sym,
        round: &[u32],
    ) -> Result<String, &'static str> {
        let latch = &self.f.blocks[&lk].block.insts;
        let Op::Load { width, .. } = latch[li].op else {
            return Err("bound not a load");
        };
        let n = bytes(width);
        let local = self.frame.and_then(|fr| fr.local_at(&self.locals, lk, li));
        if a.base == Some(13) || local.is_some() {
            let fr = self.frame.ok_or("bound in the frame's bytes")?;
            let (lo, d, ln) = local.ok_or("bound in the frame's bytes")?;
            if lo.lent || self.holes.shadow_locals {
                return Err("bound in a lent local");
            }
            for k in round {
                let insts = &self.f.blocks[k].block.insts;
                for (i, inst) in insts.iter().enumerate() {
                    if matches!(inst.op, Op::Store { .. })
                        && fr
                            .local_at(&self.locals, *k, i)
                            .is_some_and(|(o, _, _)| o.lo == lo.lo)
                    {
                        return Err("bound's local stored to in a round");
                    }
                }
            }
            return Ok(self.local_read(&lo, d, ln));
        }
        let mut w = self.ram_writes.irq.clone();
        for k in round {
            match self.ram_writes.by_block.get(&(self.f.entry, *k)) {
                Some(b) => w.join(b),
                None => w = writes::Writes::any(),
            }
            for x in exits(self.ctx, &self.f.blocks[k]) {
                match x.plan {
                    Plan::Call { target, .. } => w.join(&self.ram_writes.call(target)),
                    // A call through a pointer: its callees' where the set
                    // is complete (else its block's `any`; unit
                    // `native/lift-for-ram-bounds-games`).
                    Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => {
                        match self.ram_writes.via.get(&x.at) {
                            Some(cs) => cs.iter().for_each(|&c| w.join(&self.ram_writes.call(c))),
                            None => w = writes::Writes::any(),
                        }
                    }
                    Plan::Static(t) | Plan::Rekey(t) if !self.f.blocks.contains_key(&t) => {
                        w.join(&self.ram_writes.call(t))
                    }
                    _ => {}
                }
            }
        }
        let (f, m) = match width {
            Width::Byte => ("ld8", ""),
            Width::Half => ("ld16", " & !1"),
            Width::Word => ("ld32", " & !3"),
        };
        if let Some(addr) = a.as_const() {
            let lo = addr & !(n - 1);
            if !matches!(lo >> 24, 0x02 | 0x03) {
                return Err("bound loaded from outside RAM");
            }
            if w.hits(lo, lo + n) {
                return Err("bound's bytes may be stored to in a round");
            }
            return Ok(
                match globals::ram_at(lo).and_then(|o| self.globals.place(o, n)) {
                    Some(p) if p.bit.is_none() => globals::load(&p, n),
                    _ => format!("{f}(g, {lo:#x})"),
                },
            );
        }
        // The BIOS's words at IWRAM's top (the IRQ flags a handler
        // acknowledges, its vector) hold no object a pointer reaches.
        let bios = |&(lo, hi): &(u32, u32)| lo >= 0x0300_7ff0 && hi <= 0x0300_8000;
        if w.any || !w.ranges.iter().all(bios) {
            return Err("RAM may be stored to in a round, the bound through a pointer");
        }
        if w.stack && self.frame.is_none_or(|fr| fr.escaping() > 0) {
            return Err("the frame stored to in a round, the bound through a pointer");
        }
        // Not I/O, whose registers change by themselves.
        let at = latch[..li]
            .iter()
            .rev()
            .find_map(|i| match i.op {
                Op::Insn(a) => Some(a),
                _ => None,
            })
            .unwrap_or(0);
        if self.ctx.disc.rec.accesses.get(&at).is_some_and(|x| {
            x.hull.is_some_and(|(lo, hi)| {
                !(matches!(lo >> 24, 0x02 | 0x03) && matches!(hi >> 24, 0x02 | 0x03))
            })
        }) {
            return Err("bound may be loaded from outside RAM");
        }
        let q = a.base.ok_or("bound's address unknown")?;
        let base = match a.add {
            0 => format!("r{q}"),
            k => format!("r{q}.wrapping_add({k:#x})"),
        };
        Ok(format!("{f}(g, {base}{m})"))
    }

    /// Where loop start `h` (latch `l`, the round `round`, its plan's
    /// exits `outs`) may test the loop's range ([`bounds::Test::Top`]):
    /// the index of its first exit, guarded, and whether that one leaves;
    /// or why not. A jump out of the round, the rest of the block the
    /// round's; or into it, the block's one other exit a plain jump out.
    /// The way out planned as a break to `after` (where falling out of the
    /// loop goes) with the flags dead there; nothing before it but pure
    /// values, reads and flag writes.
    fn start_test(
        &self,
        h: u32,
        l: u32,
        round: &[u32],
        outs: Option<&[plan::Out]>,
        after: Option<usize>,
    ) -> Result<(usize, bool), &'static str> {
        if h == l {
            return Err("the latch");
        }
        let b = &self.f.blocks[&h];
        let insts = &b.block.insts;
        let xs = exits(self.ctx, b);
        let jump = |x: &ExitInfo| match x.plan {
            Plan::Static(t) | Plan::Rekey(t) => Some(t),
            _ => None,
        };
        let x = *xs.first().ok_or("no exit")?;
        if insts[x.index].guard.is_none() {
            return Err("first exit unguarded");
        }
        let tx = jump(&x).ok_or("first exit not a jump")?;
        // Its first exit leaves, the rest of the block a round's; or it
        // stays and the block's one other exit, a jump, leaves.
        let (out, t, leaves, test_end) = if !round.contains(&tx) {
            (0, tx, true, x.index)
        } else {
            let [_, y] = xs[..] else {
                return Err("first exit stays, not two exits");
            };
            let ty = jump(&y).filter(|_| insts[y.index].guard.is_none());
            match ty {
                Some(ty) if !round.contains(&ty) => (1, ty, false, y.index),
                _ => return Err("no exit out of the loop"),
            }
        };
        let quiet = |i: &Inst| {
            pure(&i.op)
                || matches!(
                    i.op,
                    Op::GetReg(_)
                        | Op::GetFlag(_)
                        | Op::SetFlag(..)
                        | Op::YieldFlag(..)
                        | Op::Insn(_)
                        | Op::Timing(_)
                )
        };
        let before = insts[..test_end].iter().enumerate();
        if !before
            .into_iter()
            .all(|(i, inst)| i == x.index || quiet(inst))
        {
            return Err("runs code before its test");
        }
        let outs = outs.ok_or("not printed inside")?;
        let edges = &outs.get(out).ok_or("no exit planned")?.edges;
        let after = after.ok_or("nothing after the loop")?;
        if !matches!(edges[..], [plan::Edge { how: plan::How::Break(y), .. }] if y == after) {
            return Err("exit not out to after the loop");
        }
        if self.live_in.get(&t).is_none_or(|v| v & live::FLAGS != 0) {
            return Err("flags live after the loop");
        }
        Ok((x.index, leaves))
    }

    /// The registers loop `h`'s latch `l` starts each round with a known
    /// value of, for [`bounds::Loop::via`]: each written once in the round
    /// (and by no call there), in a block other than the latch that every
    /// way from the start to the latch passes, as a [`bounds::Sym`] over
    /// the counter `r` and the registers `kept` nothing in the loop
    /// writes, all as they were at the loop's start (unit
    /// `native/lift-for-step-via`: agbcc's `r9 = r8 + 1` early in the
    /// body, `r8 = r9 as u8` in the latch).
    #[allow(clippy::too_many_arguments)]
    fn step_via(
        &self,
        r: usize,
        kept: u16,
        by_calls: u16,
        l: u32,
        h: u32,
        round: &[u32],
        edges: &[(u32, usize, u32)],
    ) -> Vec<(usize, bounds::Sym)> {
        // Whether every way from the start to the latch within the round
        // passes block `d`.
        let on_every_way = |d: u32| {
            if d == h {
                return true;
            }
            let mut seen: Vec<u32> = vec![h];
            let mut go: Vec<u32> = vec![h];
            while let Some(k) = go.pop() {
                for e in edges.iter().filter(|e| e.0 == k) {
                    let t = e.2;
                    if t == l {
                        return false;
                    }
                    if t != d && t != h && round.contains(&t) && !seen.contains(&t) {
                        seen.push(t);
                        go.push(t);
                    }
                }
            }
            true
        };
        let mut via = Vec::new();
        for q in 0..13 {
            if q == r || by_calls & 1 << q != 0 {
                continue;
            }
            let set = |i: &Inst| matches!(i.op, Op::SetReg(x, _) if x.index() == q);
            let mut at = round
                .iter()
                .filter(|k| self.f.blocks[*k].block.insts.iter().any(set));
            let (Some(&d), None) = (at.next(), at.next()) else {
                continue;
            };
            let insts = &self.f.blocks[&d].block.insts;
            if d == l || insts.iter().filter(|i| set(i)).count() != 1 || !on_every_way(d) {
                continue;
            }
            // The counter is written only by the latch: at `d` it is as
            // at the loop's start.
            let mut regs: [Option<bounds::Sym>; 16] = Default::default();
            for (x, s) in regs.iter_mut().enumerate() {
                if x == r || kept & 1 << x != 0 {
                    *s = Some(bounds::Sym::reg(x));
                }
            }
            bounds::eval(insts, &mut regs, insts.len());
            if let Some(s) = regs[q].take()
                && s.base.is_none_or(|b| b < 16)
            {
                via.push((q, s));
            }
        }
        via
    }
}

/// Whether `body`, a `for`'s printed body, still multiplies or shifts its
/// variable (`rN`, or a `let` of it): an index the lift printed as
/// arithmetic (native/lift-for-index's `for_counter_arith`).
pub(super) fn counter_arith(body: &str, reg: usize) -> bool {
    let mut names = vec![format!("r{reg}")];
    for l in body.lines() {
        let l = l.trim();
        if let Some(rest) = l.strip_prefix("let ")
            && let Some((name, val)) = rest.split_once(": u32 = ")
            && val.strip_suffix(';') == Some(names[0].as_str())
        {
            names.push(name.to_string());
        }
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    names.iter().any(|n| {
        body.match_indices(n.as_str()).any(|(at, _)| {
            let before = body[..at].chars().next_back();
            let after = &body[at + n.len()..];
            if before.is_some_and(word) || after.chars().next().is_some_and(word) {
                return false;
            }
            after.starts_with(" <<")
                || after.starts_with(".wrapping_mul(")
                || body[..at].ends_with(".wrapping_mul(")
                || body[..at].ends_with("u32 * ")
        })
    })
}
