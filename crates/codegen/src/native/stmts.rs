//! A block's IR as statements ([`FnPrinter::block`]).

use super::*;

impl FnPrinter<'_, '_> {
    /// The text the block's constants point at (unit `native/lift-text`),
    /// by the constant's inst: each address once, where the map has a
    /// text table ([`Holes::text`]). One line each: a line break in the
    /// text prints as `\n`.
    fn text_notes(&self, insts: &[Inst]) -> BTreeMap<usize, String> {
        let mut out = BTreeMap::new();
        let Some(map) = self.holes.text.as_deref() else {
            return out;
        };
        let mut said = BTreeSet::new();
        for (i, inst) in insts.iter().enumerate() {
            let (Op::Const(x) | Op::Pool(x)) = inst.op else {
                continue;
            };
            if !(0x0800_0000..0x0a00_0000).contains(&x) || !said.insert(x) {
                continue;
            }
            if let Some(n) = crate::lower::word_note(self.ctx, map, x, false) {
                out.insert(i, n.replace('\r', "\\r").replace('\n', "\\n"));
            }
        }
        out
    }

    /// A block's code. An exit in its middle may print its target inline,
    /// another block: this one's names by inst are put back after.
    pub(super) fn block(&mut self, insts: &[Inst], xs: &[ExitInfo], thumb: bool) -> String {
        let load_values = std::mem::take(&mut self.load_values);
        let arg_sums = std::mem::take(&mut self.arg_sums);
        let named_writes = std::mem::take(&mut self.named_writes);
        let s = self.block_code(insts, xs, thumb);
        self.load_values = load_values;
        self.arg_sums = arg_sums;
        self.named_writes = named_writes;
        s
    }

    fn block_code(&mut self, insts: &[Inst], xs: &[ExitInfo], thumb: bool) -> String {
        let mut s = String::new();
        let mut at = 0u32;
        let ind = "                ";
        let from = std::mem::take(&mut self.rest_from);
        let (typed, objs, refs) = self.accesses(insts);
        if self.holes.find_touches {
            self.touches(insts, from, &objs);
        }
        self.load_values = (0..insts.len())
            .filter(|&i| matches!(insts[i].op, Op::Load { .. }))
            .filter_map(|i| Some((i, self.access_values(insts, i, &typed, &refs)?)))
            .collect();
        self.arg_sums = self.arg_sums(insts, xs);
        self.named_writes = self.named_writes(insts, xs);
        let banks = self.store_banks(insts, &typed, &objs, &refs);
        let banked = match self.banked.get(&self.cur) {
            Some(r) if r.len() == insts.len() => r.clone(),
            _ => vec![false; insts.len()],
        };
        self.soft
            .ref_tys
            .extend(refs.iter().flatten().filter(|r| !r.named).map(|r| r.f.ty));
        let dead = dead_addresses(insts, &typed);
        // Conditions as comparisons and bit tests (native/lift-branch-conditions).
        let conds = cond::forms(insts);
        self.soft.raw_flag_branches += cond::raw(insts, &conds);
        // A compare of any value with a family of named values (a register
        // holding an enum parameter or a call's named result, a spilled
        // one's reload; [`FnPrinter::value_family`]) names its constant
        // too (readable/constants-by-name).
        self.compare_values(insts, &conds);
        // The writes of registers and flags nothing reads after them
        // (`dead_writes`), left out but with `--keep-dead-writes`.
        let unread: Vec<bool> = match self.dead.get(&self.cur) {
            Some(d) if d.len() == insts.len() => d.clone(),
            _ => vec![false; insts.len()],
        };
        let keep = self.holes.keep_dead_writes;
        // A `for`'s step, which its range takes the place of.
        let step = self.steps.get(&self.cur).copied();
        // A pointer stepped beside it, which its element takes the place
        // of ([`FnPrinter::stepped_ptrs`]).
        let ptr_steps = self.ptr_steps.get(&self.cur).cloned().unwrap_or_default();
        // A frame nothing is in memory of prints no sp arithmetic
        // (native/lift-frame-gone).
        let frameless = self.frameless;
        let mut skip: Vec<bool> = unread
            .iter()
            .enumerate()
            .map(|(i, &u)| {
                (u && !keep)
                    || step == Some(i)
                    || ptr_steps.contains(&i)
                    || (frameless && matches!(insts[i].op, Op::SetReg(r, _) if r.index() == 13))
            })
            .collect();
        // A bitfield's load a `set_bits` takes the place of.
        for f in refs.iter().flatten().filter_map(|r| r.fold) {
            skip[f.load] = true;
        }
        for f in typed.iter().flatten().filter_map(|p| p.bit.as_ref()?.fold) {
            skip[f.load] = true;
        }
        // A compare tree at the block's end prints as a `match`: its
        // tests' guards aren't printed, its register and flag writes are
        // its arms'.
        let cur = self.cur;
        let outs = self.outs.clone();
        // A run of two tests or more; else one test whose block goes on
        // comparing, two or more in all.
        let tree = self
            .switch_tree(cur, insts, xs, outs.as_deref(), 0, 2)
            .or_else(
                |n| match self.switch_tree(cur, insts, xs, outs.as_deref(), 0, 1) {
                    Ok(t) if t.tests() >= 2 => Ok(t),
                    _ => Err(n),
                },
            );
        let tree = match tree {
            // The rest of a block whose run another's arm printed.
            _ if from > 0 => None,
            // A `for`'s block: its range stands for the jump back's test.
            _ if step.is_some() => None,
            Ok(t) => match switch::arms(&t) {
                Some(a) => Some((t, a)),
                None => {
                    self.soft.compare_trees_left += 1;
                    None
                }
            },
            Err(n) => {
                self.soft.compare_trees_left += usize::from(n >= 2);
                None
            }
        };
        // The tests' guards print nothing; the value compared prints as a
        // `let` the `match` reads.
        self.unguard = (0..insts.len())
            .map(|i| {
                tree.as_ref()
                    .is_some_and(|(t, _)| t.run.tests.iter().any(|&(j, _)| j == i))
            })
            .collect();
        let scrutinee = tree.as_ref().map(|(t, _)| t.run.value);
        self.scrutinee = scrutinee;
        // The narrowing idioms and shifts by a constant, printed over the
        // value they narrow or shift ([`narrow`]).
        let none = BTreeMap::new();
        let known = narrow::values(insts, self.starts.get(&self.cur).unwrap_or(&none));
        // A load's rotate by an amount proven 0 prints as the load
        // ([`aligned`]): proven by the address's arithmetic, from the
        // registers as the block starts (its callers' and earlier blocks'
        // facts, [`FnPrinter::zero_starts`]), or by the prelude's check of
        // a heap object's or a typed field's pointer.
        let start = self
            .zstarts
            .get(&self.cur)
            .copied()
            .unwrap_or(aligned::NONE);
        let kz = aligned::zero_bits(insts, &known, &start);
        let kz_alone =
            (start != aligned::NONE).then(|| aligned::zero_bits(insts, &known, &aligned::NONE));
        let checked: Vec<bool> = (0..insts.len())
            .map(|i| {
                // A stack local's slot is at an offset its accesses'
                // widths divide, from the entry sp ([`frame`]).
                let local = self.in_local(i);
                let heap = typed[i].is_none()
                    && objs[i].is_none()
                    && refs[i].is_some()
                    && self.callers_off(i).is_none();
                matches!(insts[i].op, Op::Load { .. }) && (local || heap)
            })
            .collect();
        let zero = aligned::zero_shifts(insts, &kz, &checked);
        // Those its address proves aligned print with no `& !3`: in a
        // guest-pc build, `ld32` and `ld16` check it (native/lift-aligned-params).
        for (i, inst) in insts.iter().enumerate() {
            if let Op::Shift { v, amount, .. } = inst.op
                && kz[amount.index()] | !0xff == u32::MAX
                && let Some(l) = aligned::load_shift(insts, v, amount)
            {
                self.aligned_loads.insert((self.cur, l));
                if kz_alone
                    .as_ref()
                    .is_some_and(|z| z[amount.index()] | !0xff != u32::MAX)
                {
                    self.soft
                        .rotates_by_flow
                        .insert((self.f.entry, self.cur, i));
                }
            }
        }
        let forms: Vec<_> = (0..insts.len())
            .map(|i| match insts[i].op {
                Op::Shift { v, .. } if zero[i] => Some((v, narrow::Form::Same)),
                _ => narrow::form(insts, &known, i),
            })
            .collect();
        let pairs = narrow::guest_pairs(&self.f.blocks[&self.cur].insns);
        self.soft.shift_pairs.extend(&pairs);
        self.blind = self.blind_exits(insts, xs);
        let quiet = self.quiet_loads(insts, &typed, &objs, &refs);
        self.quiet = quiet.clone();
        // The regions printed as a helper's call ([`helpers`]): their
        // roots read the inputs, and what only they read is left out.
        let whole_block = from == 0 && tree.is_none() && step.is_none();
        self.helper_sites(
            insts,
            &typed,
            &refs,
            &conds,
            &forms,
            &mut skip,
            &dead,
            whole_block,
        );
        let uses = self.uses(insts, &typed, &refs, &skip, &dead, &conds, &forms);
        let used: Vec<bool> = uses.iter().map(|&n| n > 0).collect();
        // The values printed inside their use, not as `let`s (unit
        // `native/lift-inline-temps`); the block's own, a nested block's
        // (an inlined edge's) set aside while that prints.
        let mut inline = self.inline(insts, &typed, &refs, &skip, &dead, &uses, &conds, &forms);
        // A rotate proven 0 is its load's name wherever it is read, not a
        // `let` copying it; or, its one use, the expression inlined. But
        // not where a condition's form names it (its text prints `vN`).
        let named: BTreeSet<usize> = conds
            .iter()
            .flatten()
            .filter(|f| !f.takes_inlined())
            .flat_map(|f| f.uses.iter().map(|x| x.index()))
            .collect();
        for (i, f) in forms.iter().enumerate() {
            if let Some((x, narrow::Form::Same)) = f
                && !inline[x.index()]
                && !named.contains(&i)
            {
                inline[i] = true;
            }
        }
        if let Some(x) = scrutinee {
            inline[x.index()] = false;
        }
        for &(b, i) in self.helper_at.keys() {
            if b == self.cur {
                inline[i] = false;
            }
        }
        self.unguard = Vec::new();
        self.blind = Vec::new();
        self.quiet = Vec::new();
        self.scrutinee = None;
        let outer = std::mem::replace(&mut self.inl, vec![None; insts.len()]);
        let outer_links = std::mem::replace(&mut self.links, vec![None; insts.len()]);
        let outer_uses = std::mem::replace(&mut self.uses_now, uses.clone());
        // A register value only this block reads prints as a `let`
        // ([`live::block_local`]), but in a block printed in pieces (a
        // compare tree's, a `for`'s): its reads go by `bound`.
        let outer_bound = std::mem::take(&mut self.bound);
        // Only where something printed reads it: a call or return by
        // name, or a read whose value is used; else it is the write it
        // was (a value a call's result overwrites, say).
        let local: Vec<bool> = match self.local.get(&self.cur) {
            Some(l) if l.len() == insts.len() && from == 0 && tree.is_none() && step.is_none() => l
                .iter()
                .map(|l| {
                    l.as_ref()
                        .is_some_and(|l| l.by_exit || l.reads.iter().any(|&j| used[j]))
                })
                .collect(),
            _ => vec![false; insts.len()],
        };
        // Where falling off the block goes: the labelled block its last
        // exit falls to the end of. A guarded exit that breaks to it
        // prints as an `if` whose `else` is the rest of the block (unit
        // `native/lift-join-shape`); what closes each, innermost last.
        let fall = self.fall.filter(|_| self.outs.is_some());
        // Whether its ways of falling off are its labelled block's.
        let direct = self.block_direct.take().filter(|_| from == 0);
        let latch = if tree.is_none() && from == 0 {
            self.loops
                .last()
                .and_then(|scope| regions::latch(scope, self.labels[&cur], outs.as_deref()?, xs))
        } else {
            None
        };
        let decision = (|| {
            if tree.is_some() || from != 0 || step.is_some() || self.psr.is_some() {
                return None;
            }
            let d = regions::Decision::of(outs.as_deref()?, xs, fall?)?;
            if self.suffixes.contains_key(&fall?)
                || [d.first, d.second, d.last]
                    .iter()
                    .any(|i| self.frame.is_some_and(|f| f.flush.contains(&(cur, *i))))
            {
                return None;
            }
            if d.taken.is_none() {
                // The rest is still in this block. A let scoped to the
                // right operand must not supply a later use (including
                // an implicit register read by an exit).
                let rhs = d.first + 1..d.second;
                if local[rhs.clone()].iter().any(|v| *v)
                    || insts[d.second + 1..].iter().any(|i| {
                        i.op.operands()
                            .into_iter()
                            .chain(i.guard)
                            .any(|v| rhs.contains(&v.index()))
                    })
                {
                    return None;
                }
            } else if !insts[d.second + 1..d.last].iter().all(|i| {
                matches!(
                    i.op,
                    Op::Timing(_) | Op::YieldFlag(..) | Op::Insn(_) | Op::Const(_)
                )
            }) {
                return None;
            }
            Some(d)
        })();
        let mut left = None;
        let mut closers: Vec<String> = Vec::new();
        // An open `match`'s marks ([`FnPrinter::print_switch`]): its
        // label, how many arms before the rest fall off, and where the
        // rest starts.
        let mut open_mark: Option<(usize, usize, usize)> = None;
        let mut notes = self.text_notes(insts);
        let mut pending: Vec<String> = Vec::new();
        // The source line an instruction starts ([`Holes::lines`]), above
        // the next statement printed; of several before one statement,
        // the last (the one whose instruction the statement ends with).
        let holes = self.holes;
        let mut line: Option<&str> = None;
        let flush = |s: &mut String, p: &mut Vec<String>, line: &mut Option<&str>| {
            if let Some(l) = line.take() {
                writeln!(s, "{ind}// {l}").unwrap();
            }
            for n in p.drain(..) {
                writeln!(s, "{ind}{TEXT_NOTE}{n}").unwrap();
            }
        };
        for (i, inst) in insts.iter().enumerate() {
            let id = ValueId(i as u32);
            if i < from {
                if let Op::Insn(a) = inst.op {
                    at = a;
                }
                continue;
            }
            if let Op::Insn(a) = inst.op
                && let Some(l) = holes.lines.get(&a)
            {
                line = Some(l);
            }
            // The text a constant points at, above the next statement
            // printed: its `let`, or one it prints inside. A form may
            // print it whole, the constant's own value unused.
            if let Some(n) = notes.remove(&i)
                && !dead[i]
                && !skip[i]
            {
                pending.push(n);
            }
            if dead[i] || skip[i] || ((pure(&inst.op) || quiet[i]) && !used[i]) {
                continue;
            }
            // A read of a register this block let: the `let`'s name.
            if let Op::GetReg(r) = inst.op
                && let Some(Some(b)) = self.bound.get(r.index())
            {
                self.inl[i] = Some(b.clone());
                continue;
            }
            // A helper's call ([`FnPrinter::helper_sites`]).
            if let Some((n, ins, first, again)) = self.helper_at.get(&(self.cur, i)).cloned() {
                if again {
                    self.inl[i] = Some(v(ins[0]));
                } else if used[i] {
                    flush(&mut s, &mut pending, &mut line);
                    let p = &self.helpers[n];
                    let args: Vec<String> = ins.iter().map(|&x| self.whole(x)).collect();
                    let ty = if p.ret_bit { "bool" } else { "u32" };
                    writeln!(s, "{ind}let {}: {ty} = {};", v(id), p.call(&args)).unwrap();
                    self.soft
                        .helpers
                        .calls
                        .entry(p.spec.name.clone())
                        .or_default()
                        .insert((self.f.entry, first));
                }
                continue;
            }
            // A narrowing idiom counts printed inline or as a `let`; so
            // does a guest shift pair left a shift.
            if forms[i].is_some_and(|(_, f)| f.narrows()) {
                self.soft.narrowings.insert((self.f.entry, self.cur, i));
            } else if matches!(inst.op, Op::Shift { .. }) && pairs.contains(&at) {
                self.soft.pairs_left.insert(at);
            }
            // A load's rotate still printed ([`aligned`]).
            if let Op::Shift { v: x, amount, .. } = inst.op
                && forms[i].is_none_or(|(_, f)| f != narrow::Form::Same)
                && aligned::load_shift(insts, x, amount).is_some()
            {
                self.soft.rotates_left.insert((self.f.entry, self.cur, i));
            }
            if inline[i] {
                let e = self.value_or_mask(insts, i, at, &conds[i], forms[i]);
                self.inl[i] = Some(e);
                self.soft.inlined += 1;
                continue;
            }
            if let Some((t, arms)) = &tree {
                // The writes before the first test are every arm's.
                if t.run.deferred(insts, i) && i > t.run.tests[0].0 {
                    if let Op::SetFlag(..) = inst.op {
                        self.soft.flag_writes += 1;
                        self.soft.dead_flag_writes += u64::from(unread[i]);
                    }
                    continue;
                }
                if i == t.run.at() {
                    flush(&mut s, &mut pending, &mut line);
                    self.mark = direct.filter(|_| closers.is_empty());
                    let m = self.print_switch(t, arms, insts, xs, thumb, &skip);
                    self.mark = None;
                    s.push_str(&m);
                    open_mark = self.open_mark.take().map(|(l, n)| (l, n, s.len()));
                    // The rest of the block is the `match`'s last arm.
                    if let switch::End::Rest(_) = t.run.end {
                        closers.push(format!("{ind}    }}\n{ind}}}\n"));
                    }
                    continue;
                }
                if t.run.exit(i) {
                    continue;
                }
            }
            // A load of a stack local nothing uses (a callee-saved
            // register's restore before a return) reads a Rust local:
            // nothing to print.
            if matches!(inst.op, Op::Load { .. })
                && !used[i]
                && !self.holes.shadow_locals
                && self.in_local(i)
            {
                continue;
            }
            if let Op::SetFlag(..) = inst.op {
                self.soft.flag_writes += 1;
                self.soft.dead_flag_writes += u64::from(unread[i]);
            }
            if !matches!(inst.op, Op::Insn(_) | Op::Timing(_) | Op::YieldFlag(..)) {
                flush(&mut s, &mut pending, &mut line);
            }
            let guard = inst.guard.map(|g| self.whole(g));
            let stmt = |s: &mut String, body: String| match &guard {
                Some(g) => writeln!(s, "{ind}if {g} {{ {body} }}").unwrap(),
                None => writeln!(s, "{ind}{body}").unwrap(),
            };
            match inst.op {
                Op::Insn(a) => {
                    at = a;
                    // A context restore: the buffer it loads ([`longjmp`]).
                    if let Some(&rn) = self.jumps.restores.get(&a) {
                        writeln!(s, "{ind}ctx_buf = {};", self.reg(rn as usize)).unwrap();
                    }
                }
                Op::Timing(_) | Op::YieldFlag(..) => {}
                Op::SetReg(r, x) if local[i] => {
                    // Its own `let`, or (a name or a constant) none.
                    let (e, named) = self.write_named(i, self.arg_sum(i, self.whole(x)));
                    let b = if named || plain_value(&e) {
                        e
                    } else {
                        writeln!(s, "{ind}let {}: u32 = {e};", v(id)).unwrap();
                        v(id)
                    };
                    self.bound[r.index()] = Some(b);
                    self.soft.reg_lets += 1;
                }
                Op::SetReg(r, x) => {
                    if let Some(b) = self.bound.get_mut(r.index()) {
                        *b = None;
                        self.soft.reg_writes += 1;
                    }
                    let (e, _) = self.write_named(i, self.arg_sum(i, self.whole(x)));
                    stmt(&mut s, format!("r{} = {e};", r.index()))
                }
                Op::SetFlag(fl, x) => stmt(&mut s, format!("{} = {};", flag(fl), self.whole(x))),
                Op::GetReg(r) => {
                    self.soft.value_lets += 1;
                    let e = self
                        .stepped_read(i)
                        .unwrap_or_else(|| format!("r{}", r.index()));
                    writeln!(s, "{ind}let {}: u32 = {e};", v(id)).unwrap()
                }
                Op::GetFlag(fl) => {
                    self.soft.value_lets += 1;
                    writeln!(s, "{ind}let {}: bool = {};", v(id), flag(fl)).unwrap()
                }
                Op::GetUserReg(_) | Op::SetUserReg(..) => self.hole(
                    at,
                    HoleKind::Cpu,
                    "CPU state: a user-bank register transfer",
                ),
                Op::GetCpsr | Op::GetSpsr if self.psr.is_none() => {
                    self.hole(at, HoleKind::Cpu, "CPU state: mrs (reads a PSR)")
                }
                Op::SetCpsr { .. } | Op::SetSpsr { .. } if self.psr.is_none() => {
                    self.hole(at, HoleKind::Cpu, "CPU state: msr (writes a PSR)")
                }
                // The reset's and the IRQ wrapper's ([`PsrFns`]).
                Op::GetCpsr => {
                    writeln!(s, "{ind}let {}: u32 = mrs_cpsr(g, nf, zf, cf, vf);", v(id)).unwrap()
                }
                Op::GetSpsr => writeln!(s, "{ind}let {}: u32 = g.spsr;", v(id)).unwrap(),
                Op::SetCpsr { v: x, mask } => {
                    let x = self.val(x);
                    let mut body = String::new();
                    if mask.contains(PsrMask::FLAGS) {
                        for (fl, bit) in Flag::ALL.into_iter().zip([31, 30, 29, 28]) {
                            write!(body, "{} = {x} & 1 << {bit} != 0; ", flag(fl)).unwrap();
                        }
                    }
                    if mask.contains(PsrMask::CONTROL) {
                        write!(body, "r13 = msr_cpsr(g, r13, {x});").unwrap();
                    }
                    if !body.is_empty() {
                        stmt(&mut s, body.trim_end().to_string());
                    }
                }
                Op::SetSpsr { v: x, mask } => {
                    let m = mask.bits();
                    stmt(
                        &mut s,
                        format!("g.spsr = g.spsr & !{m:#x} | {} & {m:#x};", self.val(x)),
                    );
                }
                Op::Load { width, addr } => {
                    let off = match (&typed[i], &objs[i]) {
                        (Some(_), _) => const_access(insts, &inst.op).map(|a| a.0),
                        (None, Some(Obj::Pin(_, o))) => Some(*o),
                        _ => None,
                    };
                    self.count_bitfield(i, inst, refs[i], &typed[i], off);
                    let mut rom = false;
                    let (f, m) = match width {
                        Width::Byte => ("ld8", ""),
                        _ if self.aligned_loads.contains(&(self.cur, i)) => {
                            (if width == Width::Half { "ld16" } else { "ld32" }, "")
                        }
                        Width::Half => ("ld16", " & !1"),
                        Width::Word => ("ld32", " & !3"),
                    };
                    let mem = match (&typed[i], &objs[i], refs[i]) {
                        _ if let Some(o) = self.callers_off(i) => {
                            format!("{f}(g, {}{m})", callers_addr(o))
                        }
                        (Some(p), _, _) => match &p.bit {
                            // Only its field's bits are read: its value
                            // where the access has it.
                            Some(b) if b.read => {
                                self.soft.bitfield_global_reads += 1;
                                match b.lo {
                                    0 => format!("{}.{}()", b.owner, b.ident),
                                    k => format!("({}.{}() << {k})", b.owner, b.ident),
                                }
                            }
                            _ => globals::load(p, bytes(width)),
                        },
                        (None, Some(o), _) => {
                            o.load(&format!("{}{m}", self.val(addr)), bytes(width))
                        }
                        (None, None, Some(r)) if r.named => {
                            // A signed C word's load: marked for
                            // [`signed`], which prints it `g.val(…)` where
                            // its let is `i32`, else `g.get(…)` again.
                            let get = match width == Width::Word
                                && !self.holes.open_bus.contains_key(&at)
                                && self.field_signed(i, r)
                            {
                                true => signed::MARK,
                                false => "g.get(",
                            };
                            format!("{get}{})", self.field_ptr(i, r, addr))
                        }
                        (None, None, Some(r)) => match r.base {
                            Some((b, c)) => self.heap.load(r.f, &self.val(b), r.f.off - c),
                            None => self.heap.load(r.f, &self.val(addr), r.f.off),
                        },
                        (None, None, None) => match self.rom_static(insts, &inst.op, at) {
                            Some(o) => {
                                rom = true;
                                let ptrs = o.ptrs;
                                let e = if let Some((table, x)) = self.rom_table(insts, i) {
                                    let e = table.element(&fields::index_text(x, &self.leaf(x.i)));
                                    self.soft.rom_tables.insert(table.base, table);
                                    format!("rom_tables::{e}")
                                } else {
                                    o.load(&format!("{}{m}", self.val(addr)))
                                };
                                if ptrs {
                                    self.soft.rom_refs.insert(at);
                                }
                                e
                            }
                            None => format!("{f}(g, {})", self.io_addr(insts, addr, width, m)),
                        },
                    };
                    let mem = match self.holes.open_bus.contains_key(&at) {
                        true => {
                            self.soft.open_bus_printed.insert(at);
                            // A typed field's access prints from its base
                            // pointer, so the address value may have no
                            // `let`: the field's address by name instead.
                            let named = mem
                                .strip_prefix("g.get(")
                                .and_then(|e| e.strip_suffix(')'))
                                .filter(|_| matches!(refs[i], Some(r) if r.named));
                            match named {
                                Some(p) => format!(
                                    "{{ let a: u32 = {p}.addr(); if {OPEN_BUS} {{ 0 }} else {{ g.get({p}) }} }}"
                                ),
                                None => format!(
                                    "{{ let a: u32 = {}{m}; if {OPEN_BUS} {{ 0 }} else {{ {f}(g, a) }} }}",
                                    self.val(addr)
                                ),
                            }
                        }
                        false => mem,
                    };
                    let e = match (self.local(i), self.lent_at(i)) {
                        _ if let Some(x) = self.stack_param_load(i) => x,
                        (_, Some((r, k, n))) => {
                            self.soft.lent_accesses += 1;
                            let x = match self
                                .lent_index(i)
                                .map_or_else(|| self.lent_field(r, k, n), |_| None)
                            {
                                Some(f) => format!("p{r}.get({f}, {:#010x})", self.f.entry),
                                None => format!(
                                    "{}.ld{}({}, {:#010x})",
                                    self.lent_base(r, i),
                                    n * 8,
                                    off_text(k),
                                    self.f.entry
                                ),
                            };
                            if self.holes.shadow_locals {
                                format!(
                                    "{{ let x: u32 = {x}; let m: u32 = {mem}; if x != m {{ eprintln!(\"shadow local: {at:#010x} loads {{x:#x}} through p{r}, the frame's bytes hold {{m:#x}}\"); }} x }}"
                                )
                            } else {
                                x
                            }
                        }
                        (Some((l, d, n)), None) => {
                            let x = self.local_read(&l, d, n);
                            if self.holes.shadow_locals {
                                format!(
                                    "{{ let x: u32 = {x}; let m: u32 = {mem}; if x != m {{ eprintln!(\"shadow local: {at:#010x} loads {{x:#x}} from {}, the frame's bytes hold {{m:#x}}\"); }} x }}",
                                    l.name()
                                )
                            } else {
                                x
                            }
                        }
                        (None, None) => {
                            let w = self.count(
                                insts,
                                addr,
                                at,
                                i,
                                false,
                                typed_as(&typed[i], &objs[i], refs[i].is_some_and(|r| !r.named))
                                    .or(rom.then_some(Where::RomStatic)),
                            );
                            self.soft.named_unknown +=
                                u64::from(w == Where::Unknown && refs[i].is_some_and(|r| r.named));
                            mem
                        }
                    };
                    // One nothing reads is still a bus access.
                    if !used[i] {
                        stmt(&mut s, format!("{e};"));
                        continue;
                    }
                    self.soft.value_lets += 1;
                    match &guard {
                        Some(gv) => writeln!(
                            s,
                            "{ind}let {}: u32 = if {gv} {{ {e} }} else {{ 0 }};",
                            v(id)
                        )
                        .unwrap(),
                        None => writeln!(s, "{ind}let {}: u32 = {e};", v(id)).unwrap(),
                    }
                }
                Op::Store { width, addr, value } => {
                    let off = match (&typed[i], &objs[i]) {
                        (Some(_), _) => const_access(insts, &inst.op).map(|a| a.0),
                        (None, Some(Obj::Pin(_, o))) => Some(*o),
                        _ => None,
                    };
                    self.count_bitfield(i, inst, refs[i], &typed[i], off);
                    let (f, m) = match width {
                        Width::Byte => ("st8", ""),
                        Width::Half => ("st16", " & !1"),
                        Width::Word => ("st32", " & !3"),
                    };
                    let local = self.local(i);
                    let lent = self.lent_at(i);
                    let plant = if self.holes.plant == Some(at)
                        || (local.is_some() && self.holes.plant_slot == Some(at))
                        || (lent.is_some() && self.holes.plant_lent == Some(at))
                    {
                        self.soft.planted_slot |= local.is_some();
                        self.soft.planted_lent |= lent.is_some();
                        ".wrapping_add(1)"
                    } else {
                        ""
                    };
                    // One term: a field's store casts it (`{val} as u16`).
                    // A constant one of the field's named values is that
                    // name (native/lift-value-names).
                    // So is one stored to a frame slot whose other values
                    // take a family (readable/constants-assigned-by-name).
                    let named = konst(insts, value).and_then(|c| {
                        let vs = self
                            .access_values(insts, i, &typed, &refs)
                            .or_else(|| self.stored_family(i))?;
                        self.value_name(&vs, c)
                    });
                    // A constant filling a global's field whole is a
                    // literal of its type (native/lift-equipment-words).
                    let lit = konst(insts, value).filter(|_| named.is_none() && plant.is_empty());
                    let val = format!("{}{plant}", named.unwrap_or_else(|| self.val(value)));
                    // An `&` with a mask the store's width holds needs
                    // no other where a global's part takes it
                    // (native/lift-mask-fold).
                    let fits = plant.is_empty()
                        && matches!(self.links.get(value.index()), Some(Some((BinOp::And, _, k))) if k & !globals::mask(bytes(width)) == 0);
                    let mem = match (&typed[i], &objs[i], refs[i]) {
                        _ if let Some(o) = self.callers_off(i) => {
                            format!("{f}(g, {}{m}, {val});", callers_addr(o))
                        }
                        (Some(p), _, _) => match &p.bit {
                            Some(b) if b.fold.is_some() || b.set.is_some() => {
                                self.soft.bitfield_sets += 1;
                                let v = match (b.fold, b.set) {
                                    (Some(f), _) => self.fold_value(f.v, plant),
                                    (None, Some(lo)) => {
                                        self.fold_value(bitfields::FoldValue::Of(value, lo), plant)
                                    }
                                    (None, None) => unreachable!(),
                                };
                                format!("{}.set_{}({v});", b.owner, b.ident)
                            }
                            _ => lit
                                .and_then(|c| globals::store_const(p, bytes(width), c))
                                .unwrap_or_else(|| {
                                    globals::store_fitting(p, bytes(width), &val, fits)
                                }),
                        },
                        (None, Some(o), _) => {
                            let a = format!("{}{m}", self.val(addr));
                            lit.and_then(|c| o.store_const(&a, bytes(width), c))
                                .unwrap_or_else(|| o.store_fitting(&a, bytes(width), &val, fits))
                        }
                        (None, None, Some(r)) if r.named => match r.fold {
                            Some(f) => {
                                let v = self.fold_value(f.v, plant);
                                self.soft.bitfield_sets += 1;
                                format!("g.set_bits({}, {v});", self.field_ptr(i, r, addr))
                            }
                            None => format!("g.set({}, {val});", self.field_ptr(i, r, addr)),
                        },
                        (None, None, Some(r)) => match r.base {
                            Some((b, c)) => self.heap.store(r.f, &self.val(b), r.f.off - c, &val),
                            None => self.heap.store(r.f, &self.val(addr), r.f.off, &val),
                        },
                        (None, None, None) => {
                            format!("{f}(g, {}, {val});", self.io_addr(insts, addr, width, m))
                        }
                    };
                    let body = match (local, lent) {
                        (_, Some((r, k, n))) => {
                            self.soft.lent_accesses += 1;
                            let w = match self
                                .lent_index(i)
                                .map_or_else(|| self.lent_field(r, k, n), |_| None)
                            {
                                Some(f) => {
                                    format!("p{r}.set({f}, {val}, {:#010x});", self.f.entry)
                                }
                                None => format!(
                                    "{}.st{}({}, {val}, {:#010x});",
                                    self.lent_base(r, i),
                                    n * 8,
                                    off_text(k),
                                    self.f.entry
                                ),
                            };
                            if self.holes.shadow_locals {
                                format!("{w} {mem}")
                            } else {
                                w
                            }
                        }
                        (Some((l, d, n)), None) => {
                            let w = self.local_write(&l, d, n, &val);
                            if self.holes.shadow_locals {
                                format!("{w} {mem}")
                            } else {
                                w
                            }
                        }
                        (None, None) => {
                            let w = self.count(
                                insts,
                                addr,
                                at,
                                i,
                                true,
                                typed_as(&typed[i], &objs[i], refs[i].is_some_and(|r| !r.named)),
                            );
                            self.soft.named_unknown +=
                                u64::from(w == Where::Unknown && refs[i].is_some_and(|r| r.named));
                            let io = typed[i].is_none()
                                && objs[i].is_none()
                                && refs[i].is_none_or(|r| r.named)
                                && store_may_reach_io(w);
                            assert_eq!(
                                banks[i],
                                io && self.needs_bank(),
                                "{at:#010x}: the bank plan's store isn't the printed one"
                            );
                            self.soft.banks_frameless += u64::from(io && !self.needs_bank());
                            if banks[i] && !banked[i] {
                                // sp goes to the current mode's bank: the
                                // reset, an IRQ wrapper or what they call
                                // may be in another mode than system.
                                self.soft.bank_sp_calls += 1;
                                format!("bank_sp(g, r13); {mem}")
                            } else {
                                self.soft.banks_left_out += u64::from(banks[i]);
                                mem
                            }
                        }
                    };
                    stmt(&mut s, body);
                }
                Op::Exit(e) => {
                    let x = xs
                        .iter()
                        .find(|x| x.index == i)
                        .copied()
                        .expect("every exit planned");
                    if let Some(d) = &decision {
                        if i == d.first || i == d.second {
                            let g = inst.guard.expect("non-final exit");
                            let term = if (i == d.first || d.taken.is_none()) == d.either {
                                self.whole(g)
                            } else {
                                self.negated(g, &conds)
                            };
                            if i == d.first {
                                left = Some((s.len(), term));
                            } else {
                                let (at, first) = left.take().expect("first test");
                                let prep = s.split_off(at);
                                let mut statements = String::new();
                                for line in prep.lines() {
                                    if joins::is_comment(line.trim()) {
                                        writeln!(s, "{line}").unwrap();
                                    } else {
                                        statements.push_str(line.trim());
                                        statements.push(' ');
                                    }
                                }
                                let condition = d.condition(&first, &statements, &term);
                                writeln!(s, "{ind}if {condition} {{").unwrap();
                                if let Some(edge) = &d.taken {
                                    let taken = self.edge(edge);
                                    writeln!(s, "{taken}\n{ind}}}").unwrap();
                                } else {
                                    closers.push(format!("{ind}}}\n"));
                                }
                            }
                            continue;
                        }
                        if i == d.last && d.taken.is_some() {
                            self.tail_for = false;
                            continue;
                        }
                    }
                    // Structured, the exit's jumps take its planned edges.
                    if let Some(outs) = &self.outs {
                        let j = xs
                            .iter()
                            .position(|y| y.index == i)
                            .expect("an exit of the block's");
                        let mut edges = outs[j].edges.clone();
                        if latch == Some(i) {
                            edges[0].how = plan::How::Next;
                        }
                        self.edges = Some(edges);
                    }
                    // The last exit ends the block's code; so does a
                    // guarded one where the rest of the block can be its
                    // `else` (below).
                    self.tail_edge = guard.is_none() || fall.is_some();
                    self.mark = direct.filter(|_| guard.is_none() && closers.is_empty());
                    let body = format!("{}{}", self.flush(i), self.exit(e, &x, thumb));
                    self.mark = None;
                    self.tail_edge = false;
                    self.edges = None;
                    // One that may fall off (to where falling off the
                    // block goes) has the rest of the block as its `else`.
                    let then = if latch == Some(i) {
                        Some(String::new())
                    } else {
                        fall.filter(|_| guard.is_some())
                            .map(|l| fall_off(&body, l))
                            .filter(|t| !diverges(t))
                    };
                    match (&guard, then) {
                        (Some(_), Some(t)) if t.trim().is_empty() => {
                            let g = inst.guard.expect("a guarded exit");
                            let not = self.negated(g, &conds);
                            writeln!(s, "{ind}if {not} {{").unwrap();
                            let back = if latch == Some(i) { body.as_str() } else { "" };
                            closers.push(format!("{ind}}}\n{back}"));
                        }
                        (Some(gv), Some(t)) => {
                            writeln!(s, "{ind}if {gv} {{\n{t}{ind}}} else {{").unwrap();
                            closers.push(format!("{ind}}}\n"));
                        }
                        (Some(gv), None) => writeln!(s, "{ind}if {gv} {{\n{body}{ind}}}").unwrap(),
                        (None, _) => s.push_str(&body),
                    }
                }
                ref op => {
                    let ty = if is_bit(op) { "bool" } else { "u32" };
                    let e = self.value_or_mask(insts, i, at, &conds[i], forms[i]);
                    self.soft.value_lets += 1;
                    writeln!(s, "{ind}let {}: {ty} = {e};", v(id)).unwrap();
                }
            }
        }
        // The rest is the open `match`'s last arm: its one way of falling
        // off, or none and the arm before it.
        if let Some((l, falls, at)) = open_mark {
            let rest_falls = closers.len() > 1 || !diverges(&s[at..]);
            match (falls, rest_falls) {
                (1, false) => s.push_str(&arm_end(l)),
                (0, true) if closers.len() == 1 => {
                    s.push_str(&fall_mark(l));
                    s.push_str(&arm_end(l));
                }
                _ => s = s.replace(&fall_mark(l), "").replace(&arm_end(l), ""),
            }
        }
        for c in closers.iter().rev() {
            s.push_str(c);
        }
        self.inl = outer;
        self.links = outer_links;
        self.uses_now = outer_uses;
        self.bound = outer_bound;
        s
    }

    /// What a `set_bits` or a bitfield's setter puts in its field, with
    /// `plant` (a planted store's `.wrapping_add(1)`, or nothing).
    fn fold_value(&self, v: bitfields::FoldValue, plant: &str) -> String {
        match v {
            bitfields::FoldValue::Const(c) => format!("{c:#x}u32{plant}"),
            bitfields::FoldValue::Of(x, 0) if plant.is_empty() => self.whole(x),
            bitfields::FoldValue::Of(x, 0) => format!("{}{plant}", self.val(x)),
            bitfields::FoldValue::Of(x, k) => format!("({} >> {k}){plant}", self.val(x)),
        }
    }
}
