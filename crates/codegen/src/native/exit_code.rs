//! A block's exit ([`FnPrinter::exit`]): branches, jumps through a table
//! as a `match`, calls by value, `swi`, idle and spin loops; and the
//! targets a jump by value has.

use super::*;

impl FnPrinter<'_, '_> {
    /// The loads of a block's `insts` whose read has no effect, so that
    /// one nothing uses prints as nothing (unit `native/lift-plain-arith`):
    /// a stack slot's, a typed global's or heap object's, or one the
    /// value-set analysis bounds to RAM, ROM or the display memories. One
    /// that may reach I/O, SRAM or anywhere still prints, as a statement.
    pub(super) fn quiet_loads(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        objs: &[Option<Obj>],
        refs: &[Option<HeapRef>],
    ) -> Vec<bool> {
        let quiet_region = |r: usize| matches!(metrics::REGIONS[r], "ram" | "rom" | "display");
        let mut at = 0;
        let mut q = vec![false; insts.len()];
        for (i, inst) in insts.iter().enumerate() {
            match inst.op {
                Op::Insn(a) => at = a,
                Op::Load { addr, .. } => {
                    let w = typed_as(&typed[i], &objs[i], refs[i].is_some())
                        .unwrap_or_else(|| self.vsa_where(insts, addr, at));
                    q[i] = match w {
                        Where::Global
                        | Where::Object
                        | Where::Ref
                        | Where::RomStatic
                        | Where::Sp => true,
                        Where::Const(r) | Where::Computed(r) => quiet_region(r),
                        Where::Unknown => false,
                    };
                }
                _ => {}
            }
        }
        q
    }

    /// Whether inst `i`, op `op`, of the block whose uses are counted
    /// prints as nothing where nothing uses it: a pure op or a quiet load
    /// ([`FnPrinter::quiet_loads`]).
    pub(super) fn gone_if_unused(&self, i: usize, op: &Op) -> bool {
        pure(op) || self.quiet.get(i).copied().unwrap_or(false)
    }

    /// The exits of a block's `insts` whose printed code doesn't read
    /// their target ([`FnPrinter::reads_target`]), by inst, with what
    /// each reads instead: a jump table matched on its cases reads its
    /// index ([`FnPrinter::table_cases`]), any other nothing.
    pub(super) fn blind_exits(&self, insts: &[Inst], xs: &[ExitInfo]) -> Vec<Option<Vec<ValueId>>> {
        let mut b = vec![None; insts.len()];
        for x in xs {
            if x.index < insts.len() && matches!(insts[x.index].op, Op::Exit(_)) {
                b[x.index] = match self.table_cases(insts, x) {
                    Some(c) => Some(vec![c.x]),
                    None => (!self.reads_target(x)).then(Vec::new),
                };
            }
        }
        b
    }

    /// The jump through a closed table ([`closed_jump`]) that exit `x` of
    /// `insts` is, by its cases (readable/jump-table-cases): its target
    /// the word of the cartridge ROM's table at `base + (x << 2)`, every
    /// entry Recovery bounds it to a target it resolved. The `match`
    /// then goes on `x` with each target's indices, as a C `switch`
    /// reads, not on the code address the entry holds; on the value `x`
    /// is less a constant (its first case), with the indices plus it,
    /// where it is one (readable/switch-case-names); on the index plus
    /// that constant where the block before (the compare's) took it off
    /// ([`FnPrinter::index_less_before`],
    /// readable/table-offset-other-block). `None` for any other jump,
    /// which matches on its target's key.
    fn table_cases(&self, insts: &[Inst], x: &ExitInfo) -> Option<TableCases> {
        let Plan::Dynamic { ret: None, .. } = x.plan else {
            return None;
        };
        let (exchange, t) = match insts.get(x.index)?.op {
            Op::Exit(Exit::Jump(t)) => (false, t),
            Op::Exit(Exit::JumpExchange(t)) => (true, t),
            _ => return None,
        };
        if self.ctx.base != ROM_BASE || !closed_jump(self.ctx, x.at, x.thumb) {
            return None;
        }
        let src = [x.at, x.at.wrapping_sub(2)]
            .into_iter()
            .find_map(|a| self.ctx.disc.rec.jumps.get(&a))
            .and_then(|j| match j {
                JumpRes::Resolved(j) => j.table,
                _ => None,
            })?;
        if src.size != 4 {
            return None;
        }
        let op = |v: ValueId| insts.get(v.index()).map(|i| i.op);
        let cst = |v: ValueId| match op(v)? {
            Op::Const(c) | Op::Pool(c) => Some(c),
            _ => None,
        };
        // An `ldr`'s rotate by its address's low bits: none, the table's
        // words aligned.
        let t = match op(t)? {
            Op::Shift {
                kind: ShiftType::Ror,
                v,
                ..
            } => v,
            _ => t,
        };
        let Op::Load {
            width: Width::Word,
            addr,
        } = op(t)?
        else {
            return None;
        };
        // Thumb's `adds` is an `AddWithCarry` with no carry in.
        let (a, b) = match op(addr)? {
            Op::Bin(BinOp::Add, a, b) => (a, b),
            Op::Adc { a, b, c } if matches!(op(c)?, Op::Bit(false) | Op::Const(0)) => (a, b),
            _ => return None,
        };
        let (base, scaled) = match (cst(a), cst(b)) {
            (Some(c), None) => (c, b),
            (None, Some(c)) => (c, a),
            _ => return None,
        };
        let Op::Shift {
            kind: ShiftType::Lsl,
            v: ix,
            amount,
        } = op(scaled)?
        else {
            return None;
        };
        if cst(amount)? != 2
            || base % 4 != 0
            || src.first < base
            || (src.first - base) % 4 != 0
            || u64::from(src.last) + 4 > ROM_BASE as u64 + self.ctx.rom.len() as u64
        {
            return None;
        }
        let targets: BTreeSet<u32> = self.ctx.table_targets(x.at, x.thumb)?.into_iter().collect();
        let first = (src.first - base) / 4;
        let mut keys = Vec::new();
        for n in 0..src.entries() {
            let w = self.ctx.read(src.first + 4 * n, 4);
            let k = match () {
                _ if exchange && w & 1 != 0 => w,
                _ if exchange || !x.thumb => w & !3,
                _ => w | 1,
            };
            if !targets.contains(&k) {
                return None;
            }
            keys.push((first + n, k));
        }
        // An index less its first case (`sub r0, #1`: agbcc's `adds` of
        // its negation, with carry in) switches on the value before it:
        // each case its index plus that.
        // The index less its first case in the block before, the
        // compare's (agbcc: `subs r0, #3; cmp r0, #50; bhi`, the table in
        // a block of its own; readable/table-offset-other-block): the
        // match goes on the register plus it, its cases the value's.
        let (y, add, from) = match index_less(insts, ix) {
            Some((y, add)) => (y, add, None),
            None => match self.index_less_before(insts, ix) {
                Some((p, y, add)) => (ix, add, Some((p, y))),
                None => (ix, 0, None),
            },
        };
        let (lo, n) = (keys.first()?.0.wrapping_sub(add), keys.len() as u32);
        if add == 0 || lo.checked_add(n - 1).is_none() {
            return Some(TableCases {
                x: ix,
                keys,
                plus: 0,
                from: None,
            });
        }
        let keys = keys
            .into_iter()
            .map(|(n, k)| (n.wrapping_sub(add), k))
            .collect();
        Some(TableCases {
            x: y,
            keys,
            plus: if from.is_some() {
                add.wrapping_neg()
            } else {
                0
            },
            from,
        })
    }

    /// The index `ix` of the table jump ending `insts` as the block
    /// before computed it, less a constant ([`FnPrinter::table_cases`]):
    /// `ix` reads a register nothing in its own block writes, the block
    /// has one way in, and that block's last write of the register before
    /// its exit is [`index_less`]'s shape. That block, the value before the
    /// subtraction in it, and what was added (the negated first case).
    fn index_less_before(&self, insts: &[Inst], ix: ValueId) -> Option<(u32, ValueId, u32)> {
        let Op::GetReg(r) = insts.get(ix.index())?.op else {
            return None;
        };
        if insts[..ix.index()]
            .iter()
            .any(|i| matches!(i.op, Op::SetReg(w, _) if w == r))
        {
            return None;
        }
        let f = self.f;
        let (&b, _) = f
            .blocks
            .iter()
            .find(|(_, gb)| std::ptr::eq(gb.block.insts.as_slice(), insts))?;
        if b == f.entry {
            return None;
        }
        let mut ins = f.blocks.iter().flat_map(|(&k, gb)| {
            exits(self.ctx, gb)
                .into_iter()
                .filter(move |x| successors(self.ctx, x).contains(&b))
                .map(move |x| (k, x))
        });
        let (p, x) = ins.next()?;
        if ins.next().is_some() {
            return None;
        }
        // The way in neither a call's return nor a SWI's.
        if x.ret == Some(b)
            || matches!(x.plan, Plan::Call { ret, .. } | Plan::CallVia { ret, .. } if ret == b)
            || matches!(x.plan, Plan::Swi { next } if next == b)
        {
            return None;
        }
        let pi = &f.blocks[&p].block.insts;
        let w = pi[..x.index.min(pi.len())]
            .iter()
            .rposition(|i| matches!(i.op, Op::SetReg(w, _) if w == r))?;
        let Inst {
            op: Op::SetReg(_, v),
            guard: None,
            ..
        } = pi[w]
        else {
            return None;
        };
        let (y, add) = index_less(pi, v)?;
        Some((p, y, add))
    }

    /// The insts of the block whose exit `x` is: the block being
    /// printed's, else the one holding its instruction.
    fn exit_insts(&self, x: &ExitInfo) -> Option<&[Inst]> {
        let f = self.f;
        let is_exit = |gb: &crate::func::GBlock| {
            gb.insns.iter().any(|&(a, _)| a == x.at)
                && matches!(
                    gb.block.insts.get(x.index),
                    Some(Inst {
                        op: Op::Exit(_),
                        ..
                    })
                )
        };
        f.blocks
            .get(&self.cur)
            .filter(|gb| is_exit(gb))
            .or_else(|| f.blocks.values().find(|gb| is_exit(gb)))
            .map(|gb| gb.block.insts.as_slice())
    }

    /// Exit `x`'s code ([`FnPrinter::exit_code`]), with the call it makes
    /// knowing its exit ([`FnPrinter::exit_i`]).
    pub(super) fn exit(&mut self, e: Exit, x: &ExitInfo, thumb: bool) -> String {
        self.exit_i = Some(x.index);
        let s = self.exit_code(e, x, thumb);
        self.exit_i = None;
        s
    }

    fn exit_code(&mut self, e: Exit, x: &ExitInfo, thumb: bool) -> String {
        self.tail_for = false;
        let ind = "                    ";
        let at = x.at;
        let regs = "[r0, r1, r2, r3]";
        let mut s = String::new();
        // sp goes to the current mode's bank, as at a store.
        let wait = match x.idle {
            Idle::Edge => "bank_sp(g, r13); hw::idle(g)?; ",
            Idle::Spin => &format!("bank_sp(g, r13); hw::spin_at(g, {at:#x})?; "),
            Idle::Exit => "bank_sp(g, r13); hw::idle_exit(g)?; ",
            _ => "",
        };
        // Even when a wait ends the run, its incoming bank can be reused.
        let held = self.banked.get(&self.cur).and_then(|b| b.get(x.index)) == Some(&true)
            && self.f.blocks[&self.cur].insns.iter().any(|&(a, _)| a == at);
        let wait = if wait.is_empty() || (self.needs_bank() && !held) {
            self.soft.bank_sp_calls += u64::from(!wait.is_empty());
            wait
        } else {
            self.soft.banks_left_out += u64::from(self.needs_bank());
            self.soft.banks_frameless += u64::from(!self.needs_bank());
            wait.strip_prefix("bank_sp(g, r13); ").unwrap_or(wait)
        };
        match x.plan {
            Plan::Static(k) | Plan::Rekey(k) => {
                let j = self.goto(k, at);
                writeln!(s, "{ind}{wait}{j}").unwrap();
            }
            Plan::Call { target, ret } => {
                self.passes_at(at, target);
                // A call of a context save in a catch point ([`longjmp`]):
                // the buffer it is given, where a restore of it goes on,
                // and what the save stores natively (the registers a
                // restore sets back, [`catch_form`]).
                if self.jumps.save_fns.contains(&target)
                    && let Some(&l) = self.labels.get(&ret)
                    && self.jumps.catch(self.f.entry).is_some()
                {
                    writeln!(
                        s,
                        "{ind}ctx_buf = {}; ctx_at = {l}; ctx_regs = {CTX_REGS};",
                        self.reg(0)
                    )
                    .unwrap();
                }
                let c = self.call_or_division(target, at);
                let c = self.call_then(c, ret, at);
                writeln!(s, "{ind}{wait}{c}").unwrap();
            }
            Plan::CallVia { reg, ret, .. } => {
                let r = reg.index();
                let t = format!("r{r}");
                let c = self.call_fn(
                    at,
                    &self.keyed(&t, format!("if {t} & 1 != 0 {{ {t} }} else {{ {t} & !3 }}")),
                );
                let c = self.call_then(c, ret, at);
                writeln!(s, "{ind}{wait}{c}").unwrap();
            }
            Plan::Dynamic { ret, target, .. } => {
                let t = match e {
                    Exit::Jump(t) | Exit::JumpExchange(t) => self.val(t),
                    Exit::ExceptionReturn(_) => {
                        self.hole(
                            at,
                            HoleKind::Cpu,
                            "CPU state: an exception return (CPSR = SPSR)",
                        );
                        return s;
                    }
                    _ => unreachable!("a dynamic exit jumps"),
                };
                // The key of the target value, as the jump takes it.
                let k = match e {
                    Exit::JumpExchange(_) => {
                        format!("(if {t} & 1 != 0 {{ {t} }} else {{ {t} & !3 }})")
                    }
                    _ if thumb => format!("({t} | 1)"),
                    _ => format!("({t} & !3)"),
                };
                let k = self.keyed(&t, k);
                if let Some(ret) = ret {
                    // An indirect call.
                    // (One that takes r4-r11 from its callers goes by
                    // `call_fn` all the same: the summaries took this for
                    // an indirect call, so what it would pass went unread.)
                    let c = match target {
                        Some(tk) if self.all.contains(&tk) && !self.takers.contains(&tk) => {
                            self.call_or_division(tk, at)
                        }
                        Some(tk) if self.all.contains(&tk) => {
                            if !self
                                .sums
                                .get(self.f.entry)
                                .is_some_and(|s| s.passes.contains(&(at, tk)))
                            {
                                self.hole(at, HoleKind::Takes, format!("a call through a register to {tk:#010x}, which takes r4-r11 from its callers: not passed (the holes file's takes can name the call)"));
                            }
                            self.call_fn(at, &k)
                        }
                        _ => self.call_fn(at, &k),
                    };
                    let c = self.call_then(c, ret, at);
                    writeln!(s, "{ind}{c}").unwrap();
                    return s;
                }
                // A return, a jump through a table or a known target, or a
                // tail call through a register.
                let targets = match dyn_targets(self.ctx, self.holes, at, thumb, target) {
                    Ok(ts) => ts,
                    Err(a) => {
                        self.hole(
                            a, HoleKind::Jump,
                            "an indirect jump Recovery didn't resolve (give its targets in the holes file)",
                        );
                        target.into_iter().collect()
                    }
                };
                // A jump to the entry lr, which is `RET`: a plain return,
                // the popped word left in its register
                // (`native/lift-pop-return`).
                let to_lr = self
                    .sums
                    .get(self.f.entry)
                    .is_some_and(|s| s.lr_returns.contains(&at));
                if to_lr && self.lr_ret {
                    self.soft.lr_returns += 1;
                    writeln!(s, "{ind}{}", self.ret()).unwrap();
                    return s;
                }
                if to_lr {
                    self.soft.lr_returns_call_fn += 1;
                }
                // A closed table ([`closed_jump`]): its targets are all
                // there is, so no return and no `call_fn` arm.
                let closed = !targets.is_empty() && closed_jump(self.ctx, at, thumb);
                let t = if closed {
                    self.soft.closed_tables += 1;
                    format!("unreachable!(\"{at:#010x}: a jump outside its table\")")
                } else {
                    writeln!(s, "{ind}let t: u32 = {t};").unwrap();
                    writeln!(s, "{ind}if t & !3 == RET {{ {} }}", self.ret()).unwrap();
                    // Anything else is a function's entry, taken as a tail
                    // call (`call_fn` panics on any other value): the
                    // match's last arm, as a target's jump may fall through
                    // (structured).
                    self.tail(
                        None,
                        None,
                        "[r0, r1, r2, r3] = ",
                        &format!("call_fn(g, {k}, r13, {regs})"),
                    )
                };
                // A table matched on its cases: on its index, each arm's
                // pattern the indices whose entries hold its targets.
                let cases = closed
                    .then(|| self.exit_insts(x).and_then(|is| self.table_cases(is, x)))
                    .flatten();
                // Its cases by the names of the values the value takes
                // (readable/switch-case-names), its exit the current block's.
                let f = self.f;
                let here = f.blocks.get(&self.cur).map(|gb| gb.block.insts.as_slice());
                // (Or the block before's value, where it took the first
                // case off.)
                let fam = match (&cases, here) {
                    (
                        Some(TableCases {
                            from: Some((p, y)), ..
                        }),
                        _,
                    ) => match f.blocks.get(p).map(|gb| gb.block.insts.as_slice()) {
                        Some(pi) => self.value_family(*p, pi, *y),
                        None => None,
                    },
                    (Some(c), Some(is))
                        if self.exit_insts(x).is_some_and(|e| std::ptr::eq(e, is)) =>
                    {
                        self.value_family(self.cur, is, c.x)
                    }
                    _ => None,
                };
                if targets.is_empty() {
                    writeln!(s, "{ind}{t}").unwrap();
                } else {
                    self.soft.dyn_jumps += 1;
                    match &cases {
                        Some(c) => {
                            self.soft.tables_by_case += 1;
                            let on = match c.plus {
                                0 => self.whole(c.x),
                                k => format!("{}.wrapping_add({k:#x})", self.val(c.x)),
                            };
                            writeln!(s, "{ind}match {on} {{").unwrap();
                        }
                        None => writeln!(s, "{ind}match {k} {{").unwrap(),
                    }
                    let mut tail_for = false;
                    // Ending the block's code, an arm's `break` to where
                    // falling off it goes is its end; arms of the same
                    // code are one (unit `native/lift-join-shape`).
                    let fall = self.fall.filter(|_| self.tail_edge);
                    let mark = self.mark.take();
                    let mut arms: Vec<(Vec<u32>, String)> = Vec::new();
                    for tk in targets {
                        let j = self.goto(tk, at);
                        let j = fall.map_or(j.clone(), |l| fall_off(&j, l));
                        tail_for |= std::mem::take(&mut self.tail_for);
                        match arms.iter_mut().find(|(_, b)| b.trim() == j.trim()) {
                            Some((ks, _)) => ks.push(tk),
                            None => arms.push((vec![tk], j)),
                        }
                    }
                    // Its one arm that falls off takes the code after its
                    // labelled block ([`FnPrinter::seq`]).
                    if let Some(l) = mark {
                        let falls: Vec<usize> =
                            (0..arms.len()).filter(|&n| !diverges(&arms[n].1)).collect();
                        if let [n] = falls[..] {
                            arms[n].1.push_str(&fall_mark(l));
                            for a in &mut arms {
                                a.1.push_str(&arm_end(l));
                            }
                        }
                    }
                    // By case, each arm's pattern the indices whose
                    // entries hold its targets, in the order of its first.
                    let mut pats: Vec<(u32, String, String)> = Vec::new();
                    for (ks, j) in arms {
                        let pat = match &cases {
                            Some(c) => {
                                let mut ranges: Vec<(u32, u32)> = Vec::new();
                                for &(n, _) in c.keys.iter().filter(|(_, k)| ks.contains(k)) {
                                    match ranges.last_mut() {
                                        Some((_, hi)) if *hi + 1 == n => *hi = n,
                                        _ => ranges.push((n, n)),
                                    }
                                }
                                let Some(&(first, _)) = ranges.first() else {
                                    // A target no entry in its bounds holds.
                                    continue;
                                };
                                match &fam {
                                    Some(vs) => (first, self.named_pattern(&ranges, vs)),
                                    None => (first, switch::pattern(&ranges)),
                                }
                            }
                            None => (
                                0,
                                ks.iter()
                                    .map(|k| format!("{:#010x}", self.id(*k)))
                                    .collect::<Vec<_>>()
                                    .join(" | "),
                            ),
                        };
                        pats.push((pat.0, pat.1, j));
                    }
                    // (Stable: by address, as they were, where not by case.)
                    pats.sort_by_key(|p| p.0);
                    for (_, pat, j) in pats {
                        writeln!(s, "{ind}    {pat} => {{ {j} }}").unwrap();
                    }
                    self.tail_for = tail_for;
                    writeln!(s, "{ind}    _ => {{ {t} }}").unwrap();
                    writeln!(s, "{ind}}}").unwrap();
                }
            }
            // A context restore's jump into the frame that saved its block
            // ([`longjmp`]): an unwinding with the target's key, the sp it
            // loaded, and r0-r3 and the r4-r12 its function writes.
            Plan::Unwind => {
                let (Exit::Jump(t) | Exit::JumpExchange(t)) = e else {
                    unreachable!("an unwind jumps")
                };
                let t = self.val(t);
                let k = if thumb {
                    format!("{t} | 1")
                } else {
                    format!("{t} & !3")
                };
                let sets = self.jumps.unwinds.get(&at).copied().unwrap_or(0);
                let regs: Vec<String> = (0..13)
                    .map(|r| {
                        if r < 4 || sets & 1 << r != 0 {
                            self.reg(r)
                        } else {
                            "0".into()
                        }
                    })
                    .collect();
                writeln!(
                    s,
                    "{ind}resume({k}, {}, [{}], {sets:#x});",
                    self.reg(13),
                    regs.join(", ")
                )
                .unwrap();
            }
            Plan::Swi { next } => {
                let Exit::Swi { comment, .. } = e else {
                    unreachable!("a swi plan is a swi exit")
                };
                let n = runtime::bios::number(comment, thumb);
                let call = match n {
                    // The restart is `main`'s (the prelude's `soft_reset`).
                    0x00 => "soft_reset(g)?;".to_string(),
                    0x01 => "register_ram_reset(g, r0);".to_string(),
                    // `Stop` is a halt, as in the play build.
                    0x02 | 0x03 => {
                        if self.needs_bank() && !held {
                            self.soft.bank_sp_calls += 1;
                            "bank_sp(g, r13); hw::halt(g)?;".to_string()
                        } else {
                            self.soft.banks_left_out += u64::from(self.needs_bank());
                            self.soft.banks_frameless += u64::from(!self.needs_bank());
                            "hw::halt(g)?;".to_string()
                        }
                    }
                    0x04 => "r0 = intr_wait(g, r13, r0 != 0, r1)?;".to_string(),
                    0x05 => "r0 = intr_wait(g, r13, true, 1)?; r1 = 1;".to_string(),
                    0x06 => {
                        "let mut r = [r0, r1, r2, r3]; div(&mut r); [r0, r1, r2, r3] = r;".to_string()
                    }
                    0x08 => "r0 = hw::bios::sqrt(r0);".to_string(),
                    0x0A => "let (a, t) = hw::bios::arc_tan2_of(r0 as i32, r1 as i32); \
                        r0 = a as u32; r1 = t.map_or(r1, |t| t as u32); r3 = 0x170;"
                        .to_string(),
                    0x0B => "let mut r = [r0, r1, r2, r3]; cpu_set(g, r13, &mut r)?; [r0, r1, r2, r3] = r;".to_string(),
                    0x0C => "let mut r = [r0, r1, r2, r3]; cpu_fast_set(g, r13, &mut r)?; [r0, r1, r2, r3] = r;".to_string(),
                    0x0E | 0x0F => format!(
                        "let mut r = [r0, r1, r2, r3]; affine_set(g, &mut r, {}); [r0, r1, r2, r3] = r;",
                        n == 0x0E
                    ),
                    0x11 | 0x12 => format!(
                        "let mut r = [r0, r1, r2, r3]; lz77(g, r13, &mut r, {}, {at:#010x}, {thumb})?; [r0, r1, r2, r3] = r;",
                        n == 0x12
                    ),
                    0x13 => "let mut r = [r0, r1, r2, r3]; huff(g, &mut r); [r0, r1, r2, r3] = r;"
                        .to_string(),
                    0x14 | 0x15 => format!(
                        "let mut r = [r0, r1, r2, r3]; rl(g, &mut r, {}); [r0, r1, r2, r3] = r;",
                        n == 0x15
                    ),
                    0x19 => "sound_bias(g, r0);".to_string(),
                    0x1F => "r0 = hw::bios::midi_key2freq(ld32(g, r0.wrapping_add(4) & !3), r1, r2);"
                        .to_string(),
                    // No link cable: no client answers (the play build's).
                    0x25 => "r0 = 1;".to_string(),
                    // `SoundDriverVSyncOff`: the play build's BIOS has no
                    // sound driver, so does nothing.
                    0x28 => String::new(),
                    _ => {
                        debug_assert!(!BIOS.contains(&n));
                        self.hole(at, HoleKind::Bios, format!("BIOS call {n:#04x}, which the library doesn't have"));
                        return s;
                    }
                };
                // The BIOS region then reads the opcode after the call's
                // return, as the play build's (`swi_done`). After a halt too:
                // the IRQ that wakes it returns into the BIOS's Halt, which
                // then returns from the call (the play build finishes its
                // pending call there; mGBA agrees, agb/native-bios-region's
                // slot 10).
                let c = self.call_then(format!("{call} swi_done(g);"), next, at);
                writeln!(s, "{ind}{c}").unwrap();
            }
            // A compiler's trap: the game stops there, as `call_fn` does
            // on a call to no function.
            // An instruction the code patches holding bytes no run saw
            // ([`crate::patches`]): the game stops there.
            Plan::Undefined { trap: true } if self.ctx.patched.contains_key(&at) => writeln!(
                s,
                "{ind}panic!(\"{at:#010x}: the code patched this instruction to bytes the lift has no version of\");"
            )
            .unwrap(),
            Plan::Undefined { trap: true } => {
                self.soft.traps.push(at);
                writeln!(
                    s,
                    "{ind}panic!(\"{at:#010x}: a compiler's trap (undefined instruction), which stops the game\");"
                )
                .unwrap()
            }
            Plan::Undefined { trap: false } => {
                self.hole(at, HoleKind::Undefined, "an undefined instruction")
            }
        }
        s
    }
}

/// The known targets of a jump by value at `at` (not a call): its own
/// (`target`), a resolved table's cases, the constant RAM address of a
/// jump into a copy's code ([`JumpRes::Ram`]: a function of an overlay,
/// or a hole where the jump goes), the holes file's for one Recovery
/// didn't resolve or took for a tail call through a pointer. `Err` with
/// the jump's address where it's unresolved and the holes file gives none.
pub(super) fn dyn_targets(
    ctx: &Ctx,
    holes: &Holes,
    at: u32,
    thumb: bool,
    target: Option<u32>,
) -> Result<Vec<u32>, u32> {
    let jumps = &ctx.disc.rec.jumps;
    let mut targets: Vec<u32> = target.into_iter().collect();
    let jump_at = [at, at.wrapping_sub(2)]
        .into_iter()
        .find(|a| jumps.contains_key(a));
    match jump_at.map(|a| (a, &jumps[&a])) {
        Some((_, JumpRes::Resolved(_))) => {
            targets.extend(ctx.table_targets(at, thumb).unwrap_or_default());
        }
        Some((a, JumpRes::Ram(t))) => match holes.jumps.get(&a) {
            Some((ts, _)) => targets.extend(ts),
            None => targets.push(*t),
        },
        Some((a, JumpRes::Unresolved | JumpRes::Rejected(_))) => match holes.jumps.get(&a) {
            Some((ts, _)) => targets.extend(ts),
            None => return Err(a),
        },
        // Not recorded (a tail call through a pointer, `bx` with sp and
        // lr as they came): the holes file's targets, if it gives any.
        None => {
            if let Some((ts, _)) = [at, at.wrapping_sub(2)]
                .iter()
                .find_map(|a| holes.jumps.get(a))
            {
                targets.extend(ts);
            }
        }
    }
    targets.sort_unstable();
    targets.dedup();
    Ok(targets)
}

/// The callees of a call by value whose target is a word loaded from the
/// cartridge ROM at addresses Recovery bounds (`rom`, the ROM's bytes from
/// 0x08000000): each word there, if every one is a function's key in
/// `all`. The IRQ dispatcher's `ldr r0, [r1]` from its handler table, r1
/// the table plus 4 times the flag's index (native/lift-frame-exact-irq-reach).
pub(super) fn rom_table_callees(
    ctx: &Ctx,
    insts: &[Inst],
    x: &ExitInfo,
    rom: &[u8],
    all: &BTreeSet<u32>,
) -> Option<Vec<u32>> {
    let Op::Exit(Exit::Jump(t) | Exit::JumpExchange(t)) = insts.get(x.index)?.op else {
        return None;
    };
    // An `ldr`'s rotate by its address's low bits: none, the addresses
    // below all word-aligned.
    let t = match insts[t.index()].op {
        Op::Shift {
            kind: ShiftType::Ror,
            v,
            ..
        } => v,
        _ => t,
    };
    let Op::Load {
        width: Width::Word, ..
    } = insts[t.index()].op
    else {
        return None;
    };
    let at = insts[..t.index()].iter().rev().find_map(|i| match i.op {
        Op::Insn(a) => Some(a),
        _ => None,
    })?;
    let acc = ctx.disc.rec.accesses.get(&at)?;
    if acc.sp || acc.top {
        return None;
    }
    let (lo, hi) = acc.hull?;
    let step = if lo == hi { 4 } else { acc.stride };
    if step == 0 || step % 4 != 0 || lo % 4 != 0 || lo < 0x0800_0000 || hi - lo > 0x400 {
        return None;
    }
    let mut out = Vec::new();
    let mut a = lo;
    while a <= hi {
        let o = (a - 0x0800_0000) as usize;
        let w = u32::from_le_bytes(rom.get(o..o + 4)?.try_into().ok()?);
        if !all.contains(&w) {
            return None;
        }
        out.push(w);
        a += step;
    }
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// Value `v` of `is` as a value less a constant (`sub r0, #1`: agbcc's
/// `adds` of its negation, with carry in): that value, and what was added.
fn index_less(is: &[Inst], v: ValueId) -> Option<(ValueId, u32)> {
    let op = |v: ValueId| is.get(v.index()).map(|i| i.op);
    let cst = |v: ValueId| match op(v)? {
        Op::Const(c) | Op::Pool(c) => Some(c),
        _ => None,
    };
    let bit = |v: ValueId| match op(v)? {
        Op::Bit(b) => Some(u32::from(b)),
        Op::Const(c @ (0 | 1)) => Some(c),
        _ => None,
    };
    match op(v)? {
        Op::Bin(BinOp::Sub, y, k) if let Some(k) = cst(k) => Some((y, k.wrapping_neg())),
        Op::Bin(BinOp::Add, y, k) if let Some(k) = cst(k) => Some((y, k)),
        Op::Adc { a: y, b: k, c } if let (Some(k), Some(c)) = (cst(k), bit(c)) => {
            Some((y, k.wrapping_add(c)))
        }
        _ => None,
    }
}

/// A jump table's cases ([`FnPrinter::table_cases`]): the value `x` it
/// switches on, and each case's value Recovery bounds it to with its
/// entry's target key. Its entry is loaded at `x`, or at `x` plus a
/// constant (`x - first case`), which the cases take back out.
struct TableCases {
    x: ValueId,
    keys: Vec<(u32, u32)>,
    /// Added to `x` where the match prints it: the first case, where the
    /// block before took it off ([`FnPrinter::index_less_before`]).
    plus: u32,
    /// That block, and the value before it took the first case off, whose
    /// family names the cases.
    from: Option<(u32, ValueId)>,
}

/// Whether the indirect jump at `at` goes only to the targets
/// [`dyn_targets`] gives: a table Recovery resolved (its index bounded by
/// the compare before it), so neither a return nor another function's
/// entry is among them. Its printed `match` has no `call_fn` arm, and no
/// register is live past it but its targets' (unit
/// `native/lift-register-locals`). A holes file's targets aren't proven:
/// those keep the fallback.
pub(super) fn closed_jump(ctx: &Ctx, at: u32, thumb: bool) -> bool {
    let jumps = &ctx.disc.rec.jumps;
    [at, at.wrapping_sub(2)]
        .into_iter()
        .find_map(|a| jumps.get(&a))
        .is_some_and(|j| matches!(j, JumpRes::Resolved(j) if !j.targets.is_empty()))
        && ctx
            .table_targets(at, thumb)
            .is_some_and(|ts| !ts.is_empty())
}

/// A block's exits ([`exits`]), named apart from the planned `exits`.
pub(super) fn exits_of_block(ctx: &Ctx, gb: &crate::func::GBlock) -> Vec<ExitInfo> {
    exits(ctx, gb)
}
