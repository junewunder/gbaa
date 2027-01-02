// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! Control flow from the structuring plan ([`crate::plan`]): blocks,
//! labels, edges, arms and `switch` trees as Rust's.

use super::*;

impl FnPrinter<'_, '_> {
    /// The function's structuring plan ([`plan::plan`], as the play build's
    /// structured codegen has it: `docs/structured-codegen-design.md`)
    /// over the jumps this printer prints between its blocks (`order`,
    /// by label), if every block ends in its one unconditional exit, they
    /// all reach from the entry and it nests at most [`MAX_INDENT`] deep. Else it is printed as v1's
    /// `loop { match b }`.
    pub(super) fn plan(&mut self, order: &[u32]) -> Option<plan::Planned> {
        let last_exit = |gb: &crate::func::GBlock| {
            let insts = &gb.block.insts;
            matches!(insts.last(), Some(i) if matches!(i.op, Op::Exit(_)) && i.guard.is_none())
        };
        if !self.f.blocks.values().all(last_exit) {
            return None;
        }
        let exits: Vec<Vec<plan::Exit>> = order
            .iter()
            .map(|k| {
                let gb = &self.f.blocks[k];
                exits(self.ctx, gb)
                    .iter()
                    .map(|x| {
                        let mut targets = Vec::new();
                        for t in self.jumps(&gb.block.insts[x.index].op, x) {
                            if let Some(&l) = self.labels.get(&t)
                                && !targets.contains(&l)
                            {
                                targets.push(l);
                            }
                        }
                        plan::Exit {
                            targets,
                            leaves: true,
                        }
                    })
                    .collect()
            })
            .collect();
        let succ = exits
            .iter()
            .map(|xs| {
                let set: BTreeSet<usize> =
                    xs.iter().flat_map(|x| x.targets.iter().copied()).collect();
                set.into_iter().collect()
            })
            .collect();
        let g = crate::cfg::Cfg::new(order.to_vec(), succ);
        if !g.unreachable.is_empty() {
            return None;
        }
        let p = plan::plan(&g, &exits).ok()?;
        if p.depth().indent > MAX_INDENT {
            return None;
        }
        let mut in_region = vec![false; order.len()];
        mark_regions(&p.tree, &mut in_region);
        self.in_region = in_region;
        Some(p)
    }

    /// The keys an exit's printed code may jump to ([`FnPrinter::exit`]):
    /// those in this function are its edges.
    pub(super) fn jumps(&self, op: &Op, x: &ExitInfo) -> Vec<u32> {
        exit_targets(self.ctx, self.holes, op, x)
    }

    /// A sequence of nodes: falling off one but the last goes to the
    /// next (the code after a labelled block, which its node says);
    /// falling off the last where falling off the sequence goes.
    ///
    /// A labelled block nothing breaks out of, whose body falls off at
    /// one `match` or jump table arm alone (its last block's, which
    /// marks it: [`fall_mark`]), takes the code after it into that arm
    /// (unit `native/lift-join-shape`).
    pub(super) fn seq(&mut self, seq: &[plan::Node]) -> String {
        let (outer, direct) = (self.fall, self.direct);
        let mut s = String::new();
        let mut i = 0;
        while i < seq.len() {
            let last = i + 1 == seq.len();
            self.fall = if last { outer } else { None };
            self.direct = if last { direct } else { None };
            let plan::Node::Labeled { label, body } = &seq[i] else {
                let n = self.node(&seq[i]);
                i += 1;
                s.push_str(&n);
                continue;
            };
            i += 1;
            let (n, mut rest) = self.labeled(*label, body, &seq[i..], (outer, direct));
            let (mark, end) = (fall_mark(*label), arm_end(*label));
            if n.matches(&mark).count() == 1
                && !n.contains(&format!("break 'b{label};"))
                && i < seq.len()
            {
                self.fall = outer;
                self.direct = direct;
                let rest = match rest.take() {
                    Some(r) => r,
                    None => self.seq(&seq[i..]),
                };
                let n = n.replacen(&mark, &format!("\n{rest}"), 1);
                // Its `match` now ends the sequence: an arm's `break` to
                // where falling off it goes is its end.
                let mut parts: Vec<String> = n.split(&end).map(str::to_string).collect();
                let n = match outer {
                    Some(o) => {
                        let k = parts.len();
                        let mut fell = false;
                        for p in &mut parts[..k - 1] {
                            let q = fall_off(p, o);
                            fell |= q != *p;
                            *p = q;
                        }
                        let n = parts.concat();
                        // Those arms now fall off it too: the code after
                        // it can't go into the one arm the code just
                        // moved in marked.
                        if fell {
                            n.replace(&fall_mark(o), "").replace(&arm_end(o), "")
                        } else {
                            n
                        }
                    }
                    None => parts.concat(),
                };
                s.push_str(&n);
                break;
            }
            s.push_str(&n.replace(&mark, "").replace(&end, ""));
            // The code after it, printed already to see if it only returns.
            if let Some(r) = rest {
                s.push_str(&r);
                break;
            }
        }
        (self.fall, self.direct) = (outer, direct);
        s
    }

    /// An update on the way to a return, or one that only some arms
    /// execute before rejoining. The latter can fall through to the
    /// outer join. Calls, waits and a common final store stay shared.
    fn suffix_end(&self, label: usize, bypass: bool) -> Option<regions::End> {
        use regions::End;
        let mut key = self.key_of(label);
        for depth in 0..=2 {
            let block = &self.f.blocks[&key];
            let xs = exits(self.ctx, block);
            match &xs[..] {
                [x] if x.idle == Idle::No && matches!(x.plan, Plan::Dynamic { ret: None, .. }) => {
                    return (self.lr_ret
                        && !block
                            .block
                            .insts
                            .iter()
                            .any(|i| matches!(i.op, Op::Store { .. }))
                        && self
                            .sums
                            .get(self.f.entry)
                            .is_some_and(|s| s.lr_returns.contains(&x.at)))
                    .then_some(End::Return);
                }
                [
                    ExitInfo {
                        plan: Plan::Static(to),
                        idle: Idle::No,
                        ..
                    },
                ] if self.labels.contains_key(to) => key = *to,
                _ => return (depth > 0 && bypass).then_some(End::Join),
            }
        }
        bypass.then_some(End::Join)
    }

    /// Labelled block `label`'s code (`body`), and the code after it
    /// (`after`, if printed here). Its `break`s go where the code
    /// after it only returns, or where each ends an `if`'s arm at the top
    /// of what falls to its end ([`joins`], native/lift-arm-values), or,
    /// failing that, where the code after it only restores the stack and
    /// returns (an early return at the decision); it is
    /// printed bare when none is left. `outer` is the sequence's fall and
    /// direct, which its last node takes.
    fn labeled(
        &mut self,
        label: usize,
        body: &[plan::Node],
        after: &[plan::Node],
        outer: (Option<usize>, Option<usize>),
    ) -> (String, Option<String>) {
        let off = std::env::var_os("GBAA_JOINS").is_some_and(|v| v == "off");
        let mut rest = None;
        if !off
            && let Some(part) = regions::Suffix::of(label, body, after, outer.0)
            && let Some(end) = self.suffix_end(label, part.bypass)
            && self.loops.is_empty()
        {
            (self.fall, self.direct) = outer;
            let mut code = self.seq(after);
            if part.fits(&code) && (!part.terminal || joins::return_only(&code, "").is_none()) {
                if let Some(next) = part.next
                    && !self.suffixes.contains_key(&next)
                {
                    writeln!(code, "    break 'b{next};").unwrap();
                }
                self.suffixes.insert(label, code);
                // Keep an implicit successor explicit until its own join.
                // Other arms can still fall through to a different join.
                self.fall = outer
                    .0
                    .filter(|l| end == regions::End::Join || Some(*l) != part.next);
                self.direct = None;
                let before = self.seq(body);
                (self.fall, self.direct) = outer;
                self.suffixes.remove(&label);
                return (before, Some(String::new()));
            }
            rest = Some(code);
        }
        let last = after.is_empty();
        self.fall = if last { outer.0 } else { None };
        self.direct = if last { outer.1 } else { None };
        let saved = (self.fall.replace(label), self.direct.replace(label));
        self.join_depth += 1;
        let mut b = self.seq(body);
        self.join_depth -= 1;
        (self.fall, self.direct) = saved;
        self.tail_for = false;
        let brk = format!("break 'b{label};");

        if !b.contains(&brk) || off {
            if off && b.contains(&brk) {
                self.soft.labelled_blocks += 1;
                b = format!("    'b{label}: {{\n{b}    }}\n");
            }
            return (b, rest);
        }
        // A tail restoring the stack before it returns is copied only
        // where the breaks can't join as an `if`'s arms instead: copies
        // of it at each arm's end read worse than the one join.
        let mut late = None;
        if !after.is_empty() {
            (self.fall, self.direct) = outer;
            let r = rest.take().unwrap_or_else(|| self.seq(after));
            if let Some(ret) = joins::return_only(&r, &b) {
                if joins::sets(ret) {
                    late = Some(ret.to_string());
                } else {
                    self.soft.joins_to_return += 1;
                    b = b.replace(&brk, &format!("\n{ret}\n"));
                }
            }
            rest = Some(r);
        }
        // A `match` arm's marks for the code after it stay where they are.
        let left = if b.contains(&brk) && !b.contains(['\u{1}', '\u{2}']) {
            match joins::else_join(&b, &brk) {
                Ok(t) => {
                    self.soft.joins_to_else += 1;
                    b = t;
                    None
                }
                Err(why) => Some(why),
            }
        } else if b.contains(&brk) {
            Some(joins::Left::Marked)
        } else {
            None
        };
        if let Some(why) = left {
            match late {
                Some(ret) => {
                    self.soft.joins_to_return += 1;
                    b = b.replace(&brk, &format!("\n{ret}\n"));
                }
                None => *self.soft.joins_left.entry(why).or_default() += 1,
            }
        }
        if !b.contains(&brk) && diverges(&b) {
            // Every exit is now explicit, including the final one.
            rest = Some(String::new());
        }
        if b.contains(&brk) {
            self.soft.labelled_blocks += 1;
            b = format!("    'b{label}: {{\n{b}    }}\n");
        }
        (b, rest)
    }

    fn node(&mut self, n: &plan::Node) -> String {
        match n {
            plan::Node::Block { node, exits } => {
                let k = self.key_of(*node);
                let outer = self.edges.take();
                self.block_direct = self.direct.take();
                let outs = exits.clone();
                let body = self.block_with(k, outs);
                self.edges = outer;
                format!("    pc({k:#010x});\n{body}")
            }
            plan::Node::Loop { label, body } => {
                let is_for = self.fors.contains_key(label);
                let head = match self.fors.get(label) {
                    Some(f) => {
                        self.soft.loops_for += 1;
                        let m = if f.mutable { "mut " } else { "" };
                        format!("for {m}r{} in {}", f.reg, f.range())
                    }
                    None => {
                        self.soft.loops_plain += 1;
                        "loop".to_string()
                    }
                };
                // Falling out of the loop goes where falling off it does;
                // falling off its body goes round again.
                let after = self.fall.take();
                // A `for` tested at its start runs out where its start's
                // exit goes ([`FnPrinter::find_fors`] took it from there).
                if let Some(&y) = self.top_fors.get(label) {
                    assert_eq!(after, Some(y), "loop {label}'s start's exit");
                }
                let direct = self.direct.take();
                let mut round = body.clone();
                let mut ends = Vec::new();
                regions::round_end(&mut round, *label, &mut ends);
                self.loops.push(regions::Loop {
                    ends,
                    label: *label,
                    after,
                    depth: self.join_depth,
                    named: false,
                });
                let b = self.seq(&round);
                let scope = self.loops.pop().unwrap();
                (self.fall, self.direct) = (after, direct);
                if let Some(f) = self.fors.get(label)
                    && counter_arith(&b, f.reg)
                {
                    self.soft.for_counter_arith += 1;
                }
                let first = match self.fors.get(label) {
                    Some(f) if self.first_lets.contains(label) => {
                        format!("    let r{0}_first: u32 = r{0};\n", f.reg)
                    }
                    _ => String::new(),
                };
                let name = if scope.named {
                    format!("'l{label}: ")
                } else {
                    String::new()
                };
                let s = format!("{first}    {name}{head} {{\n{b}    }}\n");
                self.tail_for = is_for;
                s
            }
            // Printed bare where nothing breaks out of it ([`Self::labeled`]).
            plan::Node::Labeled { .. } => unreachable!("FnPrinter::seq prints a labelled block"),
            // v1's `loop { match b }` over the region's blocks, entered at
            // the label the edge into it set; leaving it, `match b` picks
            // the edge on.
            plan::Node::Region {
                label,
                blocks,
                exits,
                ..
            } => {
                let mut s = format!("    'r{label}: loop {{\n        match b {{\n");
                let outer = (self.region.replace(*label), self.edges.take());
                let fall = self.fall.take();
                let direct = self.direct.take();
                for b in blocks {
                    let plan::Node::Block { node, exits } = b else {
                        unreachable!("a region holds blocks")
                    };
                    let k = self.key_of(*node);
                    let body = self.block_with(k, exits.clone());
                    writeln!(
                        s,
                        "            {node} => {{ pc({k:#010x});\n{body}            }}"
                    )
                    .unwrap();
                }
                (self.region, self.edges) = outer;
                (self.fall, self.direct) = (fall, direct);
                s.push_str("            _ => unreachable!(),\n        }\n    }\n");
                let mut tail_for = false;
                if !exits.is_empty() {
                    s.push_str("    match b {\n");
                    for e in exits {
                        self.tail_for = false;
                        let t = self.edge(e);
                        tail_for |= self.tail_for;
                        writeln!(s, "        {} => {{ {t} }}", e.to).unwrap();
                    }
                    s.push_str("        _ => unreachable!(),\n    }\n");
                }
                self.tail_for = tail_for;
                s
            }
        }
    }

    /// Block `k`'s code, its exits' jumps taking `outs`, by exit.
    fn block_with(&mut self, k: u32, outs: Vec<plan::Out>) -> String {
        let saved = self.outs.replace(outs);
        let cur = self.cur;
        let s = self.block_at(k);
        self.outs = saved;
        self.cur = cur;
        s
    }

    /// A planned edge's code: what follows the jump to its target. A jump
    /// into a region, or out of one, sets `b` to its target's label, which
    /// the region's `match b` reads.
    pub(super) fn edge(&mut self, e: &plan::Edge) -> String {
        if let Some(code) = self.suffixes.get(&e.to) {
            debug_assert!(matches!(e.how, plan::How::Next | plan::How::Break(_)));
            return format!("\n{code}");
        }
        let set = if self.in_region[e.to] || matches!(e.how, plan::How::Leave) {
            format!("b = {}; ", e.to)
        } else {
            String::new()
        };
        let then = match &e.how {
            // Where falling out of a loop goes, out of the loop.
            plan::How::Break(l) => match self
                .loops
                .iter()
                .rev()
                .find(|a| a.after == Some(*l))
                .map(|a| a.label)
            {
                Some(x) => regions::jump(&mut self.loops, self.join_depth, x, false),
                None => format!("break 'b{l};"),
            },
            plan::How::Continue(l) => regions::jump(&mut self.loops, self.join_depth, *l, true),
            plan::How::Next => String::new(),
            plan::How::Inline(seq) => {
                let seq = seq.clone();
                let region = self.region.take();
                let tail = std::mem::take(&mut self.tail_edge);
                let fall = if tail { self.fall } else { None };
                let outer = std::mem::replace(&mut self.fall, fall);
                let direct = self.direct.take();
                let s = format!("\n{}", self.seq(&seq));
                (self.fall, self.direct) = (outer, direct);
                self.tail_edge = tail;
                self.region = region;
                s
            }
            plan::How::Goto => format!(
                "continue 'r{};",
                self.region.expect("a goto inside a region")
            ),
            plan::How::Leave => {
                format!("break 'r{};", self.region.expect("a leave inside a region"))
            }
        };
        format!("{set}{then}")
    }

    /// The compare tree at the end of block `cur` ([`switch::run`], its
    /// first run of at least `min` tests), with
    /// the trees of the blocks its plain jumps go on to: a block of the
    /// plan's reached by that edge alone ([`plan::How::Inline`]), that
    /// does nothing before its run, and compares the register holding
    /// the same value. Else how many of its exits compare one value.
    pub(super) fn switch_tree(
        &self,
        cur: u32,
        insts: &[Inst],
        xs: &[ExitInfo],
        outs: Option<&[plan::Out]>,
        depth: usize,
        min: usize,
    ) -> Result<switch::Tree, usize> {
        let run = switch::run(insts, min)?;
        let mut next: Vec<_> = run
            .exits()
            .map(|i| self.switch_next(cur, insts, xs, outs, &run, i, depth))
            .collect();
        next.resize(run.tests.len() + 1, None);
        Ok(switch::Tree { run, next })
    }

    #[allow(clippy::too_many_arguments)]
    fn switch_next(
        &self,
        cur: u32,
        insts: &[Inst],
        xs: &[ExitInfo],
        outs: Option<&[plan::Out]>,
        run: &switch::Run,
        i: usize,
        depth: usize,
    ) -> Option<switch::Tree> {
        let (outs, j) = (outs?, xs.iter().position(|y| y.index == i)?);
        let x = &xs[j];
        if depth >= 8
            || !switch::plain(&insts[i].op)
            || !matches!(x.plan, Plan::Static(_))
            || x.idle != Idle::No
            || self.frame.is_some_and(|f| f.flush.contains(&(cur, i)))
        {
            return None;
        }
        let (node, exits) = inline_block(outs.get(j)?)?;
        if self.in_region[node] {
            return None;
        }
        let reg = switch::holder(insts, run.value, i)?;
        let k = self.key_of(node);
        let gb = &self.f.blocks[&k];
        let nxs = exits_of_block(self.ctx, gb);
        let n = &gb.block.insts;
        let t = self
            .switch_tree(k, n, &nxs, Some(exits), depth + 1, 1)
            .ok()?;
        // Its block prints nothing in the arms but its leaves (unit
        // `native/lift-join-shape`): no write the run defers that is
        // read, and no value its exits take. Else it prints once, as a
        // `match` of its own inside this one's arm.
        let (_, nskip) = self.unread(k, n.len());
        let silent = (0..n.len()).all(|d| !t.run.deferred(n, d) || nskip[d])
            && tree_lets(n, &t.run, &nskip, &self.blind_exits(n, &nxs), false).is_empty();
        (silent
            && switch::quiet_before(n, t.run.start)
            && n[t.run.value.index()].op == Op::GetReg(reg))
        .then_some(t)
    }

    /// A compare tree as a `match` on its value, each leaf an arm
    /// ([`switch::arms`]), the last `_`: when the run ends at its last
    /// test, that arm is left open for the rest of the block, which
    /// [`FnPrinter::block`] closes.
    pub(super) fn print_switch(
        &mut self,
        t: &switch::Tree,
        arms: &[Vec<(u32, u32)>],
        insts: &[Inst],
        xs: &[ExitInfo],
        thumb: bool,
        skip: &[bool],
    ) -> String {
        let ind = "                ";
        let (cur, outs) = (self.cur, self.outs.clone());
        // Its cases by the names of the values the value takes
        // (readable/switch-case-names).
        let fam = self.value_family(cur, insts, t.run.value);
        // (The arms' own blocks print with marks of their own.)
        let mark = self.mark.take();
        let bodies = self.switch_bodies(t, insts, xs, thumb, skip, cur, outs.as_deref(), true);
        self.cur = cur;
        self.soft.compare_trees += 1;
        let open = matches!(t.run.end, switch::End::Rest(_));
        // Where falling off the `match` goes, the end of its block's
        // code: the labelled block falling off that goes to. An arm's
        // `break` to it is the same as its end (unit
        // `native/lift-join-shape`).
        let fall = self.fall.filter(|_| outs.is_some());
        let bodies: Vec<String> = bodies
            .into_iter()
            .map(|b| match fall {
                Some(l) => fall_off(&b, l),
                None => b,
            })
            .collect();
        let mut bodies = merge_arms(bodies, arms, open);
        // Its one arm that falls off takes the code after its labelled
        // block, if its block's ways of falling off are that block's.
        // An open one's last arm is the rest of the block, which
        // [`FnPrinter::block`] marks, or takes these marks back from.
        if let Some(l) = mark {
            let k = bodies.len() - usize::from(open);
            let falls: Vec<usize> = (0..k).filter(|&n| !diverges(&bodies[n].0)).collect();
            if falls.len() == 1 || (open && falls.is_empty()) {
                if let [n] = falls[..] {
                    bodies[n].0.push_str(&fall_mark(l));
                }
                for b in &mut bodies[..k] {
                    b.0.push_str(&arm_end(l));
                }
                if open {
                    self.open_mark = Some((l, falls.len()));
                }
            }
        }
        let mut s = format!("{ind}match {} {{\n", v(t.run.value));
        for (n, (b, a)) in bodies.iter().enumerate() {
            let pat = match &fam {
                _ if n + 1 == bodies.len() => "_".to_string(),
                Some(vs) => self.named_pattern(a, vs),
                None => switch::pattern(a),
            };
            let closed = n + 1 < bodies.len() || !open;
            // A one-line arm on one line, an empty one as `{}`.
            if closed && b.trim().is_empty() {
                writeln!(s, "{ind}    {pat} => {{}}").unwrap();
                continue;
            }
            if closed && b.lines().count() == 1 {
                writeln!(s, "{ind}    {pat} => {{ {} }}", b.trim()).unwrap();
                continue;
            }
            write!(s, "{ind}    {pat} => {{\n{b}").unwrap();
            if closed {
                writeln!(s, "{ind}    }}").unwrap();
            }
        }
        if !open {
            writeln!(s, "{ind}}}").unwrap();
        }
        s
    }

    /// Each leaf's code: the run's writes before its exit, then the
    /// exit, or the next block's run's leaves; a run ending at its last
    /// test, the writes before the rest. At the `top` the writes before
    /// the first test are printed before the `match`.
    #[allow(clippy::too_many_arguments)]
    fn switch_bodies(
        &mut self,
        t: &switch::Tree,
        insts: &[Inst],
        xs: &[ExitInfo],
        thumb: bool,
        skip: &[bool],
        cur: u32,
        outs: Option<&[plan::Out]>,
        top: bool,
    ) -> Vec<String> {
        let ind = "                ";
        let from = if top { t.run.tests[0].0 } else { t.run.start };
        let rest = match t.run.end {
            switch::End::Rest(r) => Some(r),
            switch::End::Exit(_) => None,
        };
        let mut out = Vec::new();
        for (n, i) in t.run.exits().chain(rest).enumerate() {
            let mut pre = String::new();
            let unread = self.arm_unread(insts, &t.run, from, i, xs);
            for d in from..i {
                if !t.run.deferred(insts, d) || skip[d] || unread[d - from] {
                    continue;
                }
                let body = match insts[d].op {
                    Op::SetReg(r, x) => {
                        self.soft.reg_writes += u64::from(r.index() < 13);
                        format!("r{} = {};", r.index(), self.whole(x))
                    }
                    Op::SetFlag(fl, x) => format!("{} = {};", flag(fl), self.whole(x)),
                    _ => unreachable!("a run defers register and flag writes"),
                };
                match insts[d].guard {
                    Some(g) => writeln!(pre, "{ind}if {} {{ {body} }}", self.whole(g)).unwrap(),
                    None => writeln!(pre, "{ind}{body}").unwrap(),
                }
            }
            // The rest of the block: at the top the open arm's, which the
            // block goes on printing; else printed here from its inst.
            if Some(i) == rest {
                if !top {
                    // Its block's only code, with what it reads.
                    self.printing(cur);
                    let lets = tree_lets(insts, &t.run, skip, &self.blind_exits(insts, xs), true);
                    self.rest_from = i;
                    self.cur = cur;
                    let saved = self.outs.replace(outs.expect("a structured tree").to_vec());
                    let body = self.block(insts, xs, thumb);
                    self.outs = saved;
                    let lets = unread::read_lets(&lets, &body);
                    self.soft.value_lets += lets.lines().count() as u64;
                    writeln!(pre, "{ind}pc({cur:#010x});").unwrap();
                    pre.push_str(&lets);
                    pre.push_str(&body);
                }
                out.push(pre);
                continue;
            }
            let j = xs
                .iter()
                .position(|y| y.index == i)
                .expect("an exit of the block's");
            match &t.next[n] {
                None => {
                    self.cur = cur;
                    self.edges = outs.map(|o| o[j].edges.clone());
                    let Op::Exit(e) = insts[i].op else {
                        unreachable!("a run's exits are exits")
                    };
                    // Every arm ends the block's code.
                    self.tail_edge = true;
                    let body = format!("{}{}", self.flush(i), self.exit(e, &xs[j], thumb));
                    self.tail_edge = false;
                    self.edges = None;
                    out.push(format!("{pre}{body}"));
                }
                Some(nt) => {
                    let (node, exits) = inline_block(&outs.expect("a structured tree")[j])
                        .expect("a tree's next block is inline");
                    let k = self.key_of(node);
                    let gb = &self.f.blocks[&k];
                    let (n, nthumb) = (&gb.block.insts, gb.block.thumb);
                    let nxs = exits_of_block(self.ctx, gb);
                    let (unread, nskip) = self.unread(k, n.len());
                    // The rest of the block, if any, counts its own.
                    let stop = match nt.run.end {
                        switch::End::Rest(r) => r,
                        switch::End::Exit(_) => n.len(),
                    };
                    for (d, inst) in n[..stop].iter().enumerate() {
                        if let Op::SetFlag(..) = inst.op
                            && !nskip[d]
                        {
                            self.soft.flag_writes += 1;
                            self.soft.dead_flag_writes += u64::from(unread[d]);
                        }
                    }
                    self.soft.compare_tree_blocks += 1;
                    // It prints nothing of its own in the arms
                    // ([`FnPrinter::switch_next`]) but the rest of its
                    // block, if any, in its arm; its values print as their
                    // `let`s there.
                    let outer = std::mem::replace(&mut self.inl, vec![None; n.len()]);
                    let outer_links = std::mem::replace(&mut self.links, vec![None; n.len()]);
                    let outer_uses = std::mem::take(&mut self.uses_now);
                    for b in self.switch_bodies(nt, n, &nxs, nthumb, &nskip, k, Some(exits), false)
                    {
                        out.push(format!("{pre}{b}"));
                    }
                    self.inl = outer;
                    self.links = outer_links;
                    self.uses_now = outer_uses;
                }
            }
        }
        out
    }

    /// Which of a run's writes from inst `from` to its exit at `i` (or
    /// the rest of its block, there) an arm leaves out, by inst from
    /// `from`: those the arm's code doesn't read (unit
    /// `native/lift-plain-arith`). The run's tests, which read its flags,
    /// print as the `match`; so a write is read only if it is the last of
    /// its register or flag before the exit (no unguarded one after it)
    /// and live where the exit goes on (a block of this function's,
    /// [`FnPrinter::dead_writes`]; anywhere else, and the rest of a block,
    /// everything). A write also stays where a read of the same register
    /// or flag follows it within the run. sp, lr and pc always stay.
    fn arm_unread(
        &self,
        insts: &[Inst],
        run: &switch::Run,
        from: usize,
        i: usize,
        xs: &[ExitInfo],
    ) -> Vec<bool> {
        let mut out = vec![false; i.saturating_sub(from)];
        if self.holes.keep_dead_writes {
            return out;
        }
        let x = xs.iter().find(|x| x.index == i);
        let mut need = match x.map(|x| x.plan) {
            Some(Plan::Static(k) | Plan::Rekey(k)) => {
                self.live_in.get(&k).copied().unwrap_or(live::ALL)
            }
            _ => live::ALL,
        };
        need |= live::reg(13) | live::reg(14) | live::reg(15);
        for d in (from..i).rev() {
            let bit = match insts[d].op {
                Op::SetReg(r, _) if run.deferred(insts, d) => live::reg(r.index()),
                Op::SetFlag(f, _) if run.deferred(insts, d) => live::flag(f),
                Op::GetReg(r) => {
                    need |= live::reg(r.index());
                    continue;
                }
                Op::GetFlag(f) => {
                    need |= live::flag(f);
                    continue;
                }
                _ => continue,
            };
            out[d - from] = need & bit == 0;
            if insts[d].guard.is_none() {
                need &= !bit;
            }
        }
        out
    }
}

/// The deepest a structured function's printed Rust may nest
/// ([`plan::Depth::indent`]); a deeper one stays a `loop { match b }`.
/// Deeper than the play build's ([`crate::lower::MAX_INDENT`], whose tokens
/// go through `syn`): rustc parses this text itself (agb's `core::fmt`
/// code nests 93 deep).
pub(super) const MAX_INDENT: usize = 256;

/// Mark the nodes of `seq`'s regions in `in_region`, by label.
fn mark_regions(seq: &[plan::Node], in_region: &mut [bool]) {
    let edges = |es: &[plan::Edge], in_region: &mut [bool]| {
        for e in es {
            if let plan::How::Inline(s) = &e.how {
                mark_regions(s, in_region);
            }
        }
    };
    for n in seq {
        match n {
            plan::Node::Block { exits, .. } => {
                for o in exits {
                    edges(&o.edges, in_region);
                }
            }
            plan::Node::Loop { body, .. } | plan::Node::Labeled { body, .. } => {
                mark_regions(body, in_region)
            }
            plan::Node::Region { blocks, exits, .. } => {
                for b in blocks {
                    if let plan::Node::Block { node, .. } = b {
                        in_region[*node] = true;
                    }
                }
                edges(exits, in_region);
            }
        }
    }
}

/// The single block an exit's one planned edge brings inline: its node
/// and its exits' plan.
fn inline_block(o: &plan::Out) -> Option<(usize, &[plan::Out])> {
    let [e] = o.edges.as_slice() else { return None };
    let plan::How::Inline(seq) = &e.how else {
        return None;
    };
    match seq.as_slice() {
        [plan::Node::Block { node, exits }] if *node == e.to => Some((*node, exits.as_slice())),
        _ => None,
    }
}

/// The mark in a `match` arm's code where the code after labelled block
/// `l` goes ([`FnPrinter::seq`]), at its end: gone from every function
/// printed.
pub(super) fn fall_mark(l: usize) -> String {
    format!("\u{1}fall {l}\u{1}")
}

/// The mark at the end of each arm of the `match` that took a
/// [`fall_mark`], so that a `break` ending one can go once the code after
/// its labelled block is in its arm ([`FnPrinter::seq`]).
pub(super) fn arm_end(l: usize) -> String {
    format!("\u{2}end {l}\u{2}")
}

/// A call with no return site. It is a statement even when a join
/// follows it (a guest-pc build inserts the next block's marker).
pub(super) const NEVER_RETURNS: &str = r#"unreachable!("a call that never returns returned");"#;

/// Whether an arm's code `b` ends in a jump away (`break`, `continue`,
/// `return`), as printed; one that may fall off the end of the arm
/// doesn't (one ending in a block is taken to).
pub(super) fn diverges(b: &str) -> bool {
    if b.trim_end().ends_with(NEVER_RETURNS) {
        return true;
    }
    let Some(t) = b.trim_end().strip_suffix(';') else {
        return false;
    };
    let start = t.rfind(['\n', ';', '{', '}']).map_or(0, |i| i + 1);
    let last = t[start..].trim();
    ["break", "continue", "return"]
        .iter()
        .any(|w| last == *w || last.starts_with(&format!("{w} ")))
}

/// An arm's code `b` with the `break` to labelled block `l` that ends it
/// left out: the arm falls to the end of the `match` there.
pub(super) fn fall_off(b: &str, l: usize) -> String {
    let brk = format!("break 'b{l};");
    let t = b.trim_end();
    match t.strip_suffix(&brk) {
        Some(rest) => {
            let rest = rest.trim_end();
            if rest.is_empty() {
                String::new()
            } else {
                format!("{rest}\n")
            }
        }
        None => b.to_string(),
    }
}

/// A `match`'s arms with those of the same code as one, its patterns
/// theirs in order (unit `native/lift-join-shape`); the last stays last,
/// with those of its code, as the `_` arm. An `open` match's last arm
/// goes on in its block, so it takes in none.
pub(super) fn merge_arms(
    bodies: Vec<String>,
    arms: &[Vec<(u32, u32)>],
    open: bool,
) -> Vec<(String, Vec<(u32, u32)>)> {
    let n = bodies.len();
    let mut out: Vec<(String, Vec<(u32, u32)>)> = Vec::new();
    let last = bodies.last().cloned();
    for (i, (b, a)) in bodies.into_iter().zip(arms).enumerate() {
        let to_last = i + 1 < n && !open && last.as_ref().is_some_and(|l| l.trim() == b.trim());
        if to_last {
            continue;
        }
        match out
            .iter_mut()
            .take(if i + 1 == n { 0 } else { usize::MAX })
            .find(|(o, _)| o.trim() == b.trim())
        {
            Some((_, p)) => p.extend(a),
            None => out.push((b, a.clone())),
        }
    }
    // The ranges of each arm sorted and joined.
    for (_, p) in &mut out {
        p.sort_unstable();
        let mut joined: Vec<(u32, u32)> = Vec::new();
        for &(lo, hi) in p.iter() {
            match joined.last_mut() {
                Some((_, h)) if h.wrapping_add(1) == lo && *h != u32::MAX => *h = hi,
                _ => joined.push((lo, hi)),
            }
        }
        *p = joined;
    }
    out
}

/// The reads and pure values a compare run printed inside another's arm
/// needs ([`FnPrinter::switch_bodies`]), in order: with `rest`, those the
/// rest of its block takes (the block's printer prints the rest itself);
/// else those its printed writes and guards and its exits (those `blind`
/// doesn't mark, [`FnPrinter::blind_exits`]) take.
fn tree_lets(
    insts: &[Inst],
    run: &switch::Run,
    skip: &[bool],
    blind: &[Option<Vec<ValueId>>],
    rest: bool,
) -> String {
    let ind = "                ";
    let mut need = vec![false; insts.len()];
    let stop = match run.end {
        switch::End::Rest(r) => r,
        switch::End::Exit(_) => insts.len(),
    };
    if rest {
        for inst in &insts[stop..] {
            for x in inst.op.operands().into_iter().chain(inst.guard) {
                if x.index() < stop {
                    need[x.index()] = true;
                }
            }
        }
    }
    for (i, inst) in insts.iter().enumerate().take(stop).rev() {
        let root = !rest
            && ((run.deferred(insts, i) && !skip[i])
                || (i >= run.start && matches!(inst.op, Op::Exit(_))));
        if !(root || need[i]) {
            continue;
        }
        if root {
            let guard = inst.guard.filter(|_| !run.exit(i));
            // An exit whose printed code doesn't read its target (a jump
            // table's reads its index).
            let ops = match inst.op {
                Op::Exit(_) if let Some(Some(r)) = blind.get(i) => r.clone(),
                op => op.operands(),
            };
            for x in ops.into_iter().chain(guard) {
                need[x.index()] = true;
            }
        } else {
            for x in inst.op.operands() {
                need[x.index()] = true;
            }
        }
    }
    let mut s = String::new();
    for (i, inst) in insts.iter().enumerate().take(stop) {
        if !need[i] || matches!(inst.op, Op::Exit(_)) {
            continue;
        }
        let id = v(ValueId(i as u32));
        match inst.op {
            Op::GetReg(r) => writeln!(s, "{ind}let {id}: u32 = r{};", r.index()).unwrap(),
            Op::GetFlag(fl) => writeln!(s, "{ind}let {id}: bool = {};", flag(fl)).unwrap(),
            ref op => {
                let ty = if is_bit(op) { "bool" } else { "u32" };
                writeln!(s, "{ind}let {id}: {ty} = {};", expr(op, &v, &v)).unwrap();
            }
        }
    }
    s
}
