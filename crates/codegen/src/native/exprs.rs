//! IR to Rust expressions: which values print inside their use, operands
//! and masks, and the free helpers (`expr`, `konst`, `pure`, `v`, `flag`,
//! `shift`).

use super::*;

/// The value of a constant as the printer writes it (`0x2u32`).
pub(super) fn const_text(e: &str) -> Option<u32> {
    let h = e.strip_prefix("0x")?.strip_suffix("u32")?;
    u32::from_str_radix(&h.replace('_', ""), 16).ok()
}

pub(super) fn v(i: ValueId) -> String {
    format!("v{}", i.0)
}

pub(super) fn flag(f: Flag) -> &'static str {
    match f {
        Flag::N => "nf",
        Flag::Z => "zf",
        Flag::C => "cf",
        Flag::V => "vf",
    }
}

pub(super) fn shift(k: ShiftType) -> &'static str {
    match k {
        ShiftType::Lsl => "Lsl",
        ShiftType::Lsr => "Lsr",
        ShiftType::Asr => "Asr",
        ShiftType::Ror => "Ror",
    }
}

pub(super) fn is_bit(op: &Op) -> bool {
    crate::print::is_bit(op)
}

impl FnPrinter<'_, '_> {
    /// [`FnPrinter::arg_sums`] of a block: for its exit's direct call,
    /// each argument register's last write before it, unguarded, where
    /// the callee's parameter takes named values and the decomp's calls
    /// pass it a sum of one ([`crate::types::Types::sum_values_of_arg`]):
    /// `side + BIT_FLANK` gives `GetBattlerAtPosition`'s none.
    pub(super) fn arg_sums(
        &self,
        insts: &[Inst],
        xs: &[ExitInfo],
    ) -> BTreeMap<usize, BTreeMap<u32, String>> {
        let mut out = BTreeMap::new();
        let Some(t) = self.holes.values.as_deref() else {
            return out;
        };
        for x in xs {
            let Plan::Call { target, .. } = x.plan else {
                continue;
            };
            for r in 0..4 {
                let Some(vs) = t.sum_values_of_arg(target, r) else {
                    continue;
                };
                let last = insts[..x.index.min(insts.len())]
                    .iter()
                    .rposition(|inst| matches!(inst.op, Op::SetReg(w, _) if w.index() == r));
                if let Some(i) = last
                    && insts[i].guard.is_none()
                {
                    out.insert(i, vs.clone());
                }
            }
        }
        out
    }

    /// `e`, the value inst `i` writes to an argument register
    /// ([`FnPrinter::arg_sums`]), with a sum's constant that is one of the
    /// parameter's named values by that name: `j.wrapping_add(0xd)` is
    /// `j.wrapping_add(MON_DATA_MOVE1)` (a sum of 0 isn't one). A
    /// constant alone is the call's to name ([`FnPrinter::arg_reg`]).
    pub(super) fn arg_sum(&self, i: usize, e: String) -> String {
        let Some(vs) = self.arg_sums.get(&i) else {
            return e;
        };
        let Some(head) = e.strip_suffix(')') else {
            return e;
        };
        let Some(at) = head.rfind(".wrapping_add(") else {
            return e;
        };
        let k = &head[at + ".wrapping_add(".len()..];
        let k = k.strip_suffix("u32").unwrap_or(k);
        let Some(c) = k
            .strip_prefix("0x")
            .and_then(|h| u32::from_str_radix(&h.replace('_', ""), 16).ok())
            .filter(|&c| c != 0)
        else {
            return e;
        };
        match self.value_name(vs, c) {
            Some(n) => format!("{}.wrapping_add({n})", &head[..at]),
            None => e,
        }
    }

    /// The block's regions that print as a helper's call
    /// (native/lift-helper-match): each region with a pattern's text
    /// ([`helpers::region`]) whose loads read guest memory, in a block
    /// printed whole (`whole_block`; not a compare tree's, a `for`'s or
    /// the rest of one printed in pieces), into
    /// [`FnPrinter::helper_at`]; and in `skip`, the values only those
    /// calls read. A region alike but for its constants is a near miss.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn helper_sites(
        &mut self,
        insts: &[Inst],
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
        skip: &mut [bool],
        dead: &[bool],
        whole_block: bool,
    ) {
        let cur = self.cur;
        self.helper_at.retain(|&(b, _), _| b != cur);
        if self.helpers.is_empty() {
            return;
        }
        let (epochs, ats) = clones::positions(insts);
        let entry = self.f.entry;
        let mut found: Vec<(usize, helpers::Region)> = Vec::new();
        for i in 0..insts.len() {
            if skip[i] || dead[i] {
                continue;
            }
            // A select's core (a folded diamond's, [`helpers::core_cut`])
            // where the whole region isn't a helper's.
            let all = helpers::regions_at(insts, &epochs, &ats, i);
            let Some(mut r) = all.first().cloned() else {
                continue;
            };
            // A declared helper's (whole or core) before one made from the
            // clone count (whole only).
            let named = |c: &&helpers::Region, declared: bool| {
                self.helper_texts
                    .exact
                    .get(&c.text())
                    .is_some_and(|&n| self.helpers[n].generated.is_none() == declared)
            };
            if let Some(c) = all
                .iter()
                .find(|c| named(c, true))
                .or_else(|| all.first().filter(|c| named(c, false)))
            {
                r = c.clone();
            }
            let text = r.text();
            let Some(&n) = self.helper_texts.exact.get(&text) else {
                if let Some(ns) = self.helper_texts.masked.get(&helpers::masked(&text)) {
                    for &n in ns {
                        self.soft
                            .helpers
                            .near
                            .entry(self.helpers[n].spec.name.clone())
                            .or_default()
                            .insert((entry, r.first, text.replace('\n', " ")));
                    }
                }
                continue;
            };
            let why = if !whole_block {
                Some("its block prints in pieces (a compare tree's, a for's)")
            } else if r.interior.iter().any(|&j| {
                matches!(insts[j].op, Op::Load { .. })
                    && (self.in_local(j)
                        || self.lent_at(j).is_some()
                        || self.callers_off(j).is_some()
                        || self.stack_param_load(j).is_some()
                        || self.holes.open_bus.contains_key(&ats[j]))
            }) {
                Some("a load of it reads a frame slot the lift keeps in a Rust local")
            } else if r.interior.iter().any(|&j| skip[j]) {
                Some("a value of it prints another way (a for's step, a bitfield's fold)")
            } else if r.inputs.iter().any(|&j| skip[j] || dead[j]) {
                Some("an input of it isn't printed")
            } else {
                None
            };
            match why {
                Some(w) => {
                    self.soft
                        .helpers
                        .left
                        .entry(self.helpers[n].spec.name.clone())
                        .or_default()
                        .insert((entry, r.first, w.to_string()));
                }
                None => found.push((n, r)),
            }
        }
        if found.is_empty() {
            return;
        }
        let roots: BTreeSet<usize> = found.iter().map(|(_, r)| r.root).collect();
        // A second call of one helper on the same inputs with no store
        // between is the first's value: its one input is that call.
        let mut firsts: BTreeMap<(usize, Vec<usize>, u32), usize> = BTreeMap::new();
        for (n, r) in &found {
            let first = *firsts
                .entry((*n, r.inputs.clone(), epochs[r.root]))
                .or_insert(r.root);
            let ins = match first == r.root {
                true => r.inputs.iter().map(|&j| ValueId(j as u32)).collect(),
                false => vec![ValueId(first as u32)],
            };
            self.helper_at
                .insert((cur, r.root), (*n, ins, r.first, first != r.root));
        }
        // What the calls take the place of: their values but those
        // something else printed reads, as [`FnPrinter::uses`] counts
        // with the rest left out (and what those read, to a fixed point).
        let mut gone: BTreeSet<usize> = found
            .iter()
            .flat_map(|(_, r)| r.interior.iter().copied())
            .filter(|j| !roots.contains(j))
            .collect();
        loop {
            let mut left = skip.to_vec();
            for &j in &gone {
                left[j] = true;
            }
            let uses = self.uses(insts, typed, refs, &left, dead, conds, forms);
            let kept: Vec<usize> = gone.iter().copied().filter(|&j| uses[j] > 0).collect();
            if kept.is_empty() {
                break;
            }
            for j in kept {
                gone.remove(&j);
            }
        }
        for j in gone {
            skip[j] = true;
        }
    }

    /// How many times something printed uses each of a block's values.
    /// An access printed as a stack local's (unless `--shadow-locals`
    /// reads the frame's bytes too) or a typed global's (`typed`) doesn't
    /// use its address, so the arithmetic only the address needed isn't
    /// printed ([`pure`]), and neither does a write `skip` leaves out (a
    /// dead one's, [`FnPrinter::dead_writes`]) or an address `dead`
    /// leaves out ([`dead_addresses`]); a value printed over another
    /// ([`narrow::form`]) uses only that one, and a condition with a
    /// closed form ([`cond::Form`]) what the form reads.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn uses(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        skip: &[bool],
        dead: &[bool],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
    ) -> Vec<u32> {
        let mut uses = vec![0u32; insts.len()];
        if let Some(x) = self.scrutinee {
            uses[x.index()] = 1;
        }
        for (i, inst) in insts.iter().enumerate().rev() {
            if skip[i] || dead[i] || (self.gone_if_unused(i, &inst.op) && uses[i] == 0) {
                continue;
            }
            for x in self.operands(insts, i, inst, typed, refs, conds, forms) {
                uses[x.index()] += 1;
            }
        }
        uses
    }

    /// The values inst `i`'s printed code uses, its guard last ([`uses`]):
    /// a timing mark or a yielded flag uses none, printed as nothing (nor
    /// its guard); a value printed over another ([`narrow::form`]) uses
    /// only that one; and a compare tree's test none for its guard, which
    /// the `match` replaces ([`FnPrinter::unguard`]).
    ///
    /// [`uses`]: FnPrinter::uses
    #[allow(clippy::too_many_arguments)]
    fn operands(
        &self,
        insts: &[Inst],
        i: usize,
        inst: &Inst,
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
    ) -> Vec<ValueId> {
        // A helper's call reads its inputs ([`FnPrinter::helper_sites`]).
        if let Some((_, ins, _, _)) = self.helper_at.get(&(self.cur, i)) {
            return ins.clone();
        }
        let local = !self.holes.shadow_locals && self.in_local(i);
        let field = typed[i].is_some();
        let callers = self.callers_off(i).is_some();
        let base = refs[i].and_then(|r| r.base).map(|(b, _)| b);
        // (A register's value coming in is no value of the block's.)
        let idx = refs[i].and_then(|r| r.idx).and_then(fields::Leaf::val);
        let idx2 = refs[i].and_then(|r| r.idx2).and_then(fields::Leaf::val);
        let fold = refs[i].and_then(|r| r.fold);
        // A holes file's `[[open_bus]]` load prints over its address
        // alone, whatever else would name it.
        if let Op::Load { addr, .. } = inst.op
            && !self.holes.open_bus.is_empty()
            && let Some(at) = insts[..i].iter().rev().find_map(|x| match x.op {
                Op::Insn(a) => Some(a),
                _ => None,
            })
            && self.holes.open_bus.contains_key(&at)
        {
            return vec![addr];
        }
        let ops = match inst.op {
            // Printed as nothing.
            Op::Timing(_) | Op::YieldFlag(..) => return Vec::new(),
            // `set_bits`: its pointer and the field's value.
            Op::Store { addr, .. } if let Some(f) = fold => {
                let v = match f.v {
                    bitfields::FoldValue::Of(x, _) => Some(x),
                    bitfields::FoldValue::Const(_) => None,
                };
                base.or(Some(addr)).into_iter().chain(v).collect()
            }
            // A borrowed parameter's access at an index reads the index.
            Op::Load { .. } if local || field || callers => {
                self.lent_index(i).into_iter().collect()
            }
            Op::Store { value, .. } if local || field || callers => {
                self.lent_index(i).into_iter().chain([value]).collect()
            }
            Op::Load { .. } if let Some((_, x)) = self.rom_table(insts, i) => {
                x.i.val().into_iter().collect()
            }
            // An element through a stepped pointer: named by the loop's
            // variable, not the pointer's read ([`FnPrinter::field_ptr`]).
            Op::Load { .. } if idx.is_some() && self.stepped_access(i) => Vec::new(),
            Op::Store { value, .. } if idx.is_some() && self.stepped_access(i) => vec![value],
            Op::Load { .. } if base.is_some() => base.into_iter().chain(idx).chain(idx2).collect(),
            Op::Store { value, .. } if base.is_some() => base
                .into_iter()
                .chain(idx)
                .chain(idx2)
                .chain([value])
                .collect(),
            _ if let Some(f) = &conds[i] => f.uses.clone(),
            // An element's address by name: its pointer and index, over
            // a narrowing form's sum.
            _ if let Some(x) = self.elem_addr.get(&(self.cur, i)) => [Some(x.base), x.i.val()]
                .into_iter()
                .flatten()
                .chain(x.j.and_then(|(j, _)| j.val()))
                .collect(),
            _ if let Some((x, f)) = forms[i] => [x].into_iter().chain(f.others()).collect(),
            Op::Exit(_) if let Some(Some(r)) = self.blind.get(i) => r.clone(),
            ref op => op.operands(),
        };
        let guard = inst
            .guard
            .filter(|_| !self.unguard.get(i).copied().unwrap_or(false));
        ops.into_iter().chain(guard).collect()
    }

    /// Which of a block's values print inside their one use rather than
    /// as a `let` (unit `native/lift-inline-temps`): a pure value used
    /// once, and a constant at every use, where nothing between the value
    /// and its use writes a register or flag it reads (through the values
    /// inlined into it too). Loads stay `let`s, and so do the operands of
    /// an exit and of a PSR write, which print theirs more than once
    /// (constants but). Inlined into a value that is itself inlined, a
    /// value is read where that one's use is. A condition's closed form
    /// ([`cond::Form`]) that is a comparison takes its operands inlined;
    /// any other (a join of two, an overflow test) names their `let`s, so
    /// those stay `let`s, whoever else uses them (a constant too).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn inline(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        skip: &[bool],
        dead: &[bool],
        uses: &[u32],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
    ) -> Vec<bool> {
        let n = insts.len();
        let mut inline = vec![false; n];
        if self.holes.keep_temps {
            return inline;
        }
        let konst = |op: &Op| matches!(op, Op::Const(_) | Op::Pool(_) | Op::Bit(_));
        // What each pending value reads: r0-r15 as bits 0-15, the flags
        // 16-19; `None` once it is printed as a `let` or used.
        let mut reads: Vec<Option<u32>> = vec![None; n];
        // The values a printed form names.
        let mut named = vec![false; n];
        for (i, f) in conds.iter().enumerate() {
            if let Some(f) = f
                && !f.takes_inlined()
                && !(dead[i] || skip[i] || uses[i] == 0)
            {
                for x in &f.uses {
                    named[x.index()] = true;
                }
            }
        }
        let flag_bit = |f: Flag| 1u32 << (16 + f as u32);
        for (i, inst) in insts.iter().enumerate() {
            let op = &inst.op;
            if dead[i] || skip[i] || (self.gone_if_unused(i, op) && uses[i] == 0) {
                continue;
            }
            let mut r = match *op {
                Op::GetReg(g) => 1 << g.index(),
                Op::GetFlag(f) => flag_bit(f),
                _ => 0,
            };
            // A jump table matched on its cases prints its index once.
            let cases = matches!(self.blind.get(i), Some(Some(r)) if !r.is_empty());
            let whole =
                cases || !matches!(op, Op::Exit(_) | Op::SetCpsr { .. } | Op::SetSpsr { .. });
            let ops = match &conds[i] {
                Some(f) if !f.takes_inlined() => Vec::new(),
                _ => self.operands(insts, i, inst, typed, refs, conds, forms),
            };
            for x in ops {
                let x = x.index();
                if named[x] {
                    reads[x] = None;
                } else if konst(&insts[x].op) {
                    inline[x] = true;
                } else if whole && let Some(rx) = reads[x].take() {
                    inline[x] = true;
                    r |= rx;
                }
            }
            // A write ends every pending value that reads what it writes.
            let w = match *op {
                Op::SetReg(g, _) => 1 << g.index(),
                Op::SetFlag(f, _) => flag_bit(f),
                Op::SetCpsr { .. } | Op::SetUserReg(..) => u32::MAX,
                _ => 0,
            };
            if w != 0 {
                for p in reads.iter_mut() {
                    if p.is_some_and(|p| p & w != 0) {
                        *p = None;
                    }
                }
            }
            if pure(op) && uses[i] == 1 && !konst(op) {
                reads[i] = Some(r);
            }
        }
        inline
    }

    /// The expression of a value `op`: a condition's closed form if it
    /// has one (`cond`, [`cond::Form`]); over the value it narrows or
    /// shifts if it has a `form` ([`narrow::form`]); else of its operands.
    fn value(
        &self,
        op: &Op,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> String {
        if let Some(c) = cond {
            return c.text_named(&|x| self.val(x), &|x, k, bit| self.load_value(x, k, bit));
        }
        match form {
            // A copy is the whole value, not an operand (no parentheses).
            Some((x, narrow::Form::Copy)) => self.whole(x),
            Some((x, form)) => form.print_with(&self.val(x), &|y| self.whole(y)),
            None => expr(op, &|x| self.val(x), &|x| self.whole(x)),
        }
    }

    /// What a jump or call by value to `t` takes as its function's key:
    /// `form` (the Thumb bit's rule), or at `--fn-ids dense` `t` itself
    /// where it is a dense function's ID (the prelude's `is_dense_id`).
    pub(super) fn keyed(&self, t: &str, form: String) -> String {
        match self.ids.is_empty() {
            true => form,
            false => format!("(if is_dense_id({t}) {{ {t} }} else {{ {form} }})"),
        }
    }

    /// The ID function `k` has (its key but at `--fn-ids dense`).
    pub(super) fn id(&self, k: u32) -> u32 {
        self.ids.get(&k).copied().unwrap_or(k)
    }

    /// Inst `i`'s value ([`FnPrinter::value`]), or the ID it holds where
    /// it is a dense function's constant ([`Dense::at`]).
    fn value_at(
        &mut self,
        i: usize,
        op: &Op,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> String {
        match self.dense.get(&(self.cur, i as u32)) {
            Some(id) => format!("{id:#x}u32"),
            None if let Some(e) = self.stepped_read(i) => e,
            None if cond.is_none()
                && let Some(e) = self.elem_address(i) =>
            {
                self.soft.elem_addrs.insert((self.f.entry, self.cur, i));
                e
            }
            None => self.value(op, cond, form),
        }
    }

    /// Inst `i`'s value ([`FnPrinter::value_at`]), or where it is a
    /// plain mask its chain folded ([`FnPrinter::mask_link`]); `at` is the
    /// guest instruction it is in.
    pub(super) fn value_or_mask(
        &mut self,
        insts: &[Inst],
        i: usize,
        at: u32,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> String {
        match self.mask_link(insts, i, at, cond, form) {
            Some(e) => e,
            None => self.value_at(i, &insts[i].op, cond, form),
        }
    }

    /// A chain of `&` with constants, or of `|`, as one mask
    /// (native/lift-mask-fold): clearing flags bit by bit compiles to one
    /// `and` each, and
    /// `((x & 0xfffffffd) & 0xffffef8f)` prints as `x & !0x1072u32`.
    /// Inst `i`, `x op c` with `c` a constant within the block and `x`
    /// not, is a link (recorded in [`FnPrinter::links`]); where `x` is a
    /// link of the same op printed inside it (an inlined value: used once,
    /// nothing between writing what it reads), it prints over that link's
    /// value with the masks joined. An `&` then an `|` doesn't fold. An
    /// `&` mask with more bits set than clear prints as `!` its clear
    /// bits. A value printed some other way (a condition's form, a
    /// narrowing's, a dense ID, an element's address) is no link.
    fn mask_link(
        &mut self,
        insts: &[Inst],
        i: usize,
        at: u32,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> Option<String> {
        let Op::Bin(o @ (BinOp::And | BinOp::Or), a, b) = insts[i].op else {
            return None;
        };
        if cond.is_some()
            || form.is_some()
            || self.dense.contains_key(&(self.cur, i as u32))
            || self.ptr_reads.contains_key(&(self.cur, i))
            || self.elem_addr.contains_key(&(self.cur, i))
        {
            return None;
        }
        let (x, c) = match (konst(insts, a), konst(insts, b)) {
            (None, Some(c)) => (a, c),
            (Some(c), None) => (b, c),
            _ => return None,
        };
        let join = |m: u32| if o == BinOp::And { m & c } else { m | c };
        let (base, mask) = match self.links.get(x.index()).copied().flatten() {
            Some((o2, y, m)) if o2 == o && matches!(self.inl.get(x.index()), Some(Some(_))) => {
                self.soft.masks_folded += 1;
                (y, join(m))
            }
            Some((o2, _, _)) if o2 == o && self.uses_now.get(x.index()) == Some(&1) => {
                // GBAA_MASK_WHY=1 prints each chain left with its links.
                if std::env::var_os("GBAA_MASK_WHY").is_some() {
                    eprintln!(
                        "mask chain left at {at:#010x} in {:#x}: {:?} over {:?}",
                        self.f.entry,
                        insts[i].op,
                        insts[x.index()].op
                    );
                }
                self.soft.mask_chains.insert(at);
                (x, c)
            }
            _ => (x, c),
        };
        self.links[i] = Some((o, base, mask));
        Some(match o {
            BinOp::And if mask.count_ones() > 16 => {
                format!("{} & !{:#x}u32", self.val(base), !mask)
            }
            BinOp::And => format!("{} & {mask:#x}u32", self.val(base)),
            _ => format!("{} | {mask:#x}u32", self.val(base)),
        })
    }

    /// Whether the access at inst `i` is an element through a pointer
    /// stepped beside a `for`'s variable ([`FnPrinter::stepped_ptrs`]).
    fn stepped_access(&self, i: usize) -> bool {
        self.field_idx.get(&(self.cur, i)).is_some_and(|x| {
            x.i == fields::Leaf::Val(x.base)
                && self.ptr_reads.contains_key(&(self.cur, x.base.index()))
        })
    }

    /// Inst `i`'s value where it reads a pointer stepped beside a `for`'s
    /// variable ([`FnPrinter::stepped_ptrs`]): the element's address
    /// (native/lift-for-index).
    pub(super) fn stepped_read(&self, i: usize) -> Option<String> {
        let (x, p, ix) = self.ptr_reads.get(&(self.cur, i))?;
        let maps = self.holes.fields.as_deref()?;
        Some(
            fields::address_indexed(&maps.types, x, false, p, ix, "")
                .expect("checked when the pointer was found"),
        )
    }

    /// Inst `i`'s value as an element's address by name, if it is one
    /// ([`FnPrinter::elem_addr`]; native/lift-element-address).
    fn elem_address(&self, i: usize) -> Option<String> {
        let x = self.elem_addr.get(&(self.cur, i))?;
        let maps = self.holes.fields.as_deref()?;
        let global = konst(&self.f.blocks[&self.cur].block.insts, x.base).is_some();
        let j = x.j.map_or(String::new(), |(j, _)| self.leaf(j));
        fields::address_indexed(
            &maps.types,
            x,
            global,
            &self.val(x.base),
            &fields::index_text(x, &self.leaf(x.i)),
            &j,
        )
    }

    /// An index ([`fields::Leaf`]) where an operand goes: a value
    /// ([`FnPrinter::val`]), or the local of a register whose value
    /// coming into the block it is (readable/index-fold-unread-register).
    pub(super) fn leaf(&self, l: fields::Leaf) -> String {
        match l {
            fields::Leaf::Val(x) => self.val(x),
            fields::Leaf::Reg(r) => format!("r{r}"),
        }
    }

    /// Value `x` where an operand goes: its name, or its inlined
    /// expression ([`FnPrinter::inline`]), in parentheses unless it is
    /// one term.
    pub(super) fn val(&self, x: ValueId) -> String {
        match self.inl.get(x.index()) {
            Some(Some(e)) if !one_term(e) => format!("({e})"),
            Some(Some(e)) => e.clone(),
            _ => v(x),
        }
    }

    /// Negate the comparison itself when the condition was inlined.
    pub(super) fn negated(&self, g: ValueId, conds: &[Option<cond::Form>]) -> String {
        match (&self.inl[g.index()], &conds[g.index()]) {
            (Some(_), Some(c)) if c.takes_inlined() => c
                .not()
                .text_named(&|x| self.val(x), &|x, k, bit| self.load_value(x, k, bit)),
            _ => format!("!{}", self.val(g)),
        }
    }

    /// Value `x` where a whole expression goes (an assignment's right
    /// side, a condition): its name or its inlined expression as it is.
    pub(super) fn whole(&self, x: ValueId) -> String {
        match self.inl.get(x.index()) {
            Some(Some(e)) => e.clone(),
            _ => v(x),
        }
    }

    /// The writes of block `k`'s insts nothing reads ([`FnPrinter::dead_writes`]),
    /// and those left out.
    pub(super) fn unread(&self, k: u32, n: usize) -> (Vec<bool>, Vec<bool>) {
        let unread: Vec<bool> = match self.dead.get(&k) {
            Some(d) if d.len() == n => d.clone(),
            _ => vec![false; n],
        };
        let keep = self.holes.keep_dead_writes;
        let skip = unread.iter().map(|&u| u && !keep).collect();
        (unread, skip)
    }
}

/// Whether `e` is a plain name (a local, a register): read twice, it
/// reads the same.
pub(super) fn is_name(e: &str) -> bool {
    e.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether expression `e` is one term, needing no parentheses as an
/// operand: no space outside brackets, and no prefix operator.
pub(super) fn one_term(e: &str) -> bool {
    if e.starts_with(['!', '-', '&', '*']) {
        return false;
    }
    let mut depth = 0i32;
    for c in e.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ' ' if depth == 0 => return false,
            _ => {}
        }
    }
    true
}

/// Whether `op` is printed as a `let` of a value and does nothing else, so
/// it needn't be printed where nothing uses it.
pub(super) fn pure(op: &Op) -> bool {
    !matches!(
        op,
        Op::Insn(_)
            | Op::Timing(_)
            | Op::YieldFlag(..)
            | Op::SetReg(..)
            | Op::SetFlag(..)
            | Op::GetUserReg(_)
            | Op::SetUserReg(..)
            | Op::GetCpsr
            | Op::GetSpsr
            | Op::SetCpsr { .. }
            | Op::SetSpsr { .. }
            | Op::Load { .. }
            | Op::Store { .. }
            | Op::Exit(_)
    )
}

/// The value of `x` if it is a constant within its block: a literal, a
/// pool word, or arithmetic on them.
pub(super) fn konst(insts: &[Inst], x: ValueId) -> Option<u32> {
    match insts[x.index()].op {
        Op::Const(c) | Op::Pool(c) => Some(c),
        Op::Bin(o, a, b) => {
            let (a, b) = (konst(insts, a)?, konst(insts, b)?);
            Some(match o {
                BinOp::Add => a.wrapping_add(b),
                BinOp::Sub => a.wrapping_sub(b),
                BinOp::Mul => a.wrapping_mul(b),
                BinOp::And => a & b,
                BinOp::Or => a | b,
                BinOp::Xor => a ^ b,
            })
        }
        Op::Not(a) => konst(insts, a).map(|a| !a),
        _ => None,
    }
}

/// Whether `e` is a value's name (`v7`) or a constant (`0x10u32`): what
/// a register's `let` may stand for in its reads unprinted.
pub(super) fn plain_value(e: &str) -> bool {
    let name = e
        .strip_prefix('v')
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
    let constant = e.strip_suffix("u32").is_some_and(|d| {
        d.strip_prefix("0x").map_or_else(
            || !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()),
            |h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()),
        )
    });
    name || constant
}

/// A pure op as a Rust expression over earlier values, each printed by
/// `v` as an operand and `w` as a call's argument or a branch (a `vN`, or
/// its expression where it is inlined: [`FnPrinter::val`],
/// [`FnPrinter::whole`]).
pub(super) fn expr(
    op: &Op,
    v: &dyn Fn(ValueId) -> String,
    w: &dyn Fn(ValueId) -> String,
) -> String {
    use Op::*;
    match *op {
        Const(c) | Pool(c) => format!("{c:#x}u32"),
        Bit(b) => format!("{b}"),
        GetReg(r) => format!("r{}", r.index()),
        GetFlag(f) => flag(f).to_string(),
        Bin(o, a, b) => {
            let (a, b) = (v(a), v(b));
            match o {
                BinOp::Add => format!("{a}.wrapping_add({b})"),
                BinOp::Sub => format!("{a}.wrapping_sub({b})"),
                BinOp::Mul => format!("{a}.wrapping_mul({b})"),
                BinOp::And => format!("{a} & {b}"),
                BinOp::Or => format!("{a} | {b}"),
                BinOp::Xor => format!("{a} ^ {b}"),
            }
        }
        Not(a) | BNot(a) => format!("!{}", v(a)),
        MulLongLo { signed, a, b } => format!("prim::mul_long({signed}, {}, {}).0", w(a), w(b)),
        MulLongHi { signed, a, b } => format!("prim::mul_long({signed}, {}, {}).1", w(a), w(b)),
        // Where no form names it ([`narrow::form`]), a sum as it is.
        Adc { a, b, c } => format!(
            "{}.wrapping_add({}).wrapping_add(u32::from({}))",
            v(a),
            w(b),
            w(c)
        ),
        AdcCarry { a, b, c } => format!("prim::add_with_carry({}, {}, {}).1", w(a), w(b), w(c)),
        AdcOverflow { a, b, c } => {
            format!("prim::add_with_carry({}, {}, {}).2", w(a), w(b), w(c))
        }
        MulCarry {
            kind,
            a,
            b,
            acc_lo,
            acc_hi,
        } => format!(
            "prim::mul_carry(MulKind::{kind:?}, {}, {}, ({} as u64) << 32 | {} as u64)",
            w(a),
            w(b),
            v(acc_hi),
            v(acc_lo)
        ),
        Shift { kind, v: x, amount } => format!(
            "prim::shift(ShiftType::{}, {}, {}, false).0",
            shift(kind),
            w(x),
            w(amount)
        ),
        ShiftCarry {
            kind,
            v: x,
            amount,
            carry_in,
        } => format!(
            "prim::shift(ShiftType::{}, {}, {}, {}).1",
            shift(kind),
            w(x),
            w(amount),
            w(carry_in)
        ),
        Rrx { v: x, carry_in } => format!("prim::rrx({}, {}).0", w(x), w(carry_in)),
        Sext { v: x, bits } => format!("prim::sext({}, {bits})", w(x)),
        Select { c, a, b } | BSelect { c, a, b } => {
            format!("if {} {{ {} }} else {{ {} }}", w(c), w(a), w(b))
        }
        BitToWord(b) => format!("{} as u32", v(b)),
        TestBit { v: x, n } => format!("({} >> {n}) & 1 != 0", v(x)),
        IsZero(x) => format!("{} == 0", v(x)),
        BBin(o, a, b) => {
            let (a, b) = (v(a), v(b));
            match o {
                BitOp::And => format!("{a} & {b}"),
                BitOp::Or => format!("{a} | {b}"),
                BitOp::Xor => format!("{a} ^ {b}"),
            }
        }
        _ => unreachable!("not a pure op: {op:?}"),
    }
}
