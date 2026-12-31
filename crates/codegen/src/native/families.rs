//! Constants by name: the family of named values a register, slot or
//! field takes ([`Fam`]), for a write, a compare or a `match`'s cases.

use super::*;

impl FnPrinter<'_, '_> {
    /// `k` by its name in `vs` (a field's named values), recorded for
    /// `main.rs`'s declarations.
    pub(super) fn value_name(&self, vs: &BTreeMap<u32, String>, k: u32) -> Option<String> {
        let n = vs.get(&k)?;
        self.soft.value_names.borrow_mut().insert(n.clone(), k);
        self.soft.values_named.set(self.soft.values_named.get() + 1);
        Some(n.clone())
    }

    /// [`FnPrinter::named_writes`] of a block: each write of a constant
    /// to r0-r12 whose family [`FnPrinter::write_family`] knows
    /// (readable/constants-assigned-by-name).
    pub(super) fn named_writes(
        &mut self,
        insts: &[Inst],
        xs: &[ExitInfo],
    ) -> BTreeMap<usize, BTreeMap<u32, String>> {
        let mut out = BTreeMap::new();
        if self.holes.values.is_none() {
            return out;
        }
        for (i, inst) in insts.iter().enumerate() {
            let Op::SetReg(r, v) = inst.op else {
                continue;
            };
            let Some(c) = konst(insts, v) else {
                continue;
            };
            if r.index() > 12 {
                continue;
            }
            if let Some(vs) = self.write_family(insts, xs, i, r.0)
                && vs.contains_key(&c)
            {
                out.insert(i, vs);
            }
        }
        out
    }

    /// The family of the value inst `i` of the current block writes to
    /// register `r`, by where it goes. Nothing may read it in this block
    /// (a read prints what the write binds). It is followed by the exits
    /// after it, through the blocks there until each way writes `r`
    /// again; the families met must be one:
    /// - at a block that reads it, what `r` holds there on every way in
    ///   ([`FnPrinter::family_in`]): the other values the variable takes;
    /// - at a return, in r0, the function's result's
    ///   ([`crate::types::Types::values_of_ret`]):
    ///   `GetGenderFromSpeciesAndPersonality`'s `0xfe` is `MON_FEMALE`;
    /// - at a later block's call, in r0-r3, the parameter's.
    fn write_family(
        &mut self,
        insts: &[Inst],
        xs: &[ExitInfo],
        i: usize,
        r: u8,
    ) -> Option<BTreeMap<u32, String>> {
        let reads = |x: &Inst| matches!(x.op, Op::GetReg(w) if w.0 == r);
        let writes = |x: &Inst| matches!(x.op, Op::SetReg(w, _) if w.0 == r) && x.guard.is_none();
        let end = insts[i + 1..]
            .iter()
            .position(writes)
            .map_or(insts.len(), |n| i + 1 + n);
        if insts[i + 1..end].iter().any(reads) {
            return None;
        }
        let after: Vec<ExitInfo> = xs
            .iter()
            .filter(|x| i < x.index && x.index < end)
            .copied()
            .collect();
        let f = self.f;
        let mut fam = Fam::Open;
        let mut seen = BTreeSet::new();
        let mut todo = Vec::new();
        self.goes_to(&after, r, true, &mut fam, &mut todo)?;
        while let Some(b) = todo.pop() {
            if !seen.insert(b) {
                continue;
            }
            let gb = f.blocks.get(&b)?;
            let insts = &gb.block.insts;
            let end = insts.iter().position(writes).unwrap_or(insts.len());
            let read = insts[..end].iter().any(reads);
            if read {
                let got = match self.reg_fams.get(&(b, r)) {
                    Some(got) => got.clone(),
                    None => {
                        let got = self.family_in(b, r, &mut BTreeSet::new());
                        self.reg_fams.insert((b, r), got.clone());
                        got
                    }
                };
                fam = fam.meet(got);
            }
            let mut xs = exits(self.ctx, gb);
            xs.retain(|x| x.index < end);
            self.goes_to(&xs, r, false, &mut fam, &mut todo)?;
            if fam == Fam::None {
                return None;
            }
        }
        match fam {
            Fam::One(vs) => Some(vs),
            Fam::Open | Fam::Consts(_) | Fam::None => None,
        }
    }

    /// Where `r`'s value goes by the exits `xs`, for
    /// [`FnPrinter::write_family`]: the blocks to follow it into, and the
    /// family a return or a call takes it by, met into `fam`. A call in
    /// the writing block (`here`) names its own arguments
    /// ([`FnPrinter::arg_reg`]). `None`: somewhere unknown.
    fn goes_to(
        &self,
        xs: &[ExitInfo],
        r: u8,
        here: bool,
        fam: &mut Fam,
        todo: &mut Vec<u32>,
    ) -> Option<()> {
        let values = self.holes.values.as_deref()?;
        let entry = self.f.entry;
        for x in xs {
            let ret = matches!(
                x.plan,
                Plan::Dynamic {
                    ret: None,
                    local: false,
                    ..
                }
            ) && self.lr_ret
                && self
                    .sums
                    .get(entry)
                    .is_some_and(|s| s.lr_returns.contains(&x.at));
            if ret {
                if r == 0
                    && self.me.is_some_and(|m| m.results & 1 != 0)
                    && let Some(vs) = values.values_of_ret(entry)
                {
                    *fam = std::mem::replace(fam, Fam::None).meet(Fam::One(vs.clone()));
                }
                continue;
            }
            match x.plan {
                Plan::Static(_) => {}
                Plan::Call { target, .. } if r < 4 => {
                    if !here && let Some(vs) = values.values_of_arg(target, r as usize) {
                        *fam = std::mem::replace(fam, Fam::None).meet(Fam::One(vs.clone()));
                    }
                    continue;
                }
                // A callee keeps r4-r11.
                Plan::Call { .. } | Plan::CallVia { .. } | Plan::Swi { .. }
                    if (4..12).contains(&r) => {}
                _ => return None,
            }
            todo.extend(successors(self.ctx, x));
        }
        Some(())
    }

    /// The family of the frame slot the store at inst `i` of the current
    /// block writes ([`FnPrinter::slot_family`]).
    pub(super) fn stored_family(&mut self, i: usize) -> Option<BTreeMap<u32, String>> {
        self.holes.values.as_ref()?;
        match self.slot_family(self.cur, i, &mut BTreeSet::new())? {
            Fam::One(vs) => Some(vs),
            Fam::Open | Fam::Consts(_) | Fam::None => None,
        }
    }

    /// `e`, the value inst `i` writes to a register, by its name where it
    /// is a constant of a known family ([`FnPrinter::named_writes`]), and
    /// whether it is one.
    pub(super) fn write_named(&self, i: usize, e: String) -> (String, bool) {
        let named = self
            .named_writes
            .get(&i)
            .and_then(|vs| self.value_name(vs, const_text(&e)?));
        match named {
            Some(n) => (n, true),
            None => (e, false),
        }
    }

    /// [`FnPrinter::load_values`] for each value a compare of the block's
    /// sets beside a constant or tests by a mask
    /// ([`cond::Form::named_values`]), where it isn't a load already
    /// there: its family by [`FnPrinter::value_family`].
    pub(super) fn compare_values(&mut self, insts: &[Inst], conds: &[Option<cond::Form>]) {
        if self.holes.values.is_none() {
            return;
        }
        let mut xs = BTreeSet::new();
        for c in conds.iter().flatten() {
            for x in c.named_values() {
                if !self.load_values.contains_key(&x.index()) {
                    xs.insert(x);
                }
            }
        }
        for x in xs {
            if let Some(vs) = self.value_family(self.cur, insts, x) {
                self.load_values.insert(x.index(), vs);
            }
        }
    }

    /// The family of named values (`[values]`) value `x` of block `b`'s
    /// `insts` takes, which a `match` on it names its cases by
    /// (readable/switch-case-names): a load of a field or global that
    /// takes one ([`FnPrinter::access_values`]), or a register that holds
    /// one where the block starts, on every way in ([`Fam`]), or a reload
    /// of a frame slot every store into which holds one
    /// ([`FnPrinter::slot_family`]: an enum parameter spilled); its copy
    /// (`adds rD, rS, #0`), its narrowing to a byte or halfword, or an
    /// `ldr`'s rotate of it by the address's low bits is the same value.
    /// A way that brings a constant the family holds agrees with it
    /// (readable/constants-assigned-by-name).
    pub(super) fn value_family(
        &mut self,
        b: u32,
        insts: &[Inst],
        x: ValueId,
    ) -> Option<BTreeMap<u32, String>> {
        self.holes.values.as_ref()?;
        let mut seen = BTreeSet::new();
        match self.family_of(b, insts, x, &mut seen) {
            Fam::One(vs) => Some(vs),
            Fam::Open | Fam::Consts(_) | Fam::None => None,
        }
    }

    /// [`FnPrinter::value_family`] of `x`, the ways in `seen` so far.
    fn family_of(
        &mut self,
        b: u32,
        insts: &[Inst],
        x: ValueId,
        seen: &mut BTreeSet<(u32, u8)>,
    ) -> Fam {
        let Some(inst) = insts.get(x.index()) else {
            return Fam::None;
        };
        let cst = |v: ValueId| match insts.get(v.index()).map(|i| i.op) {
            Some(Op::Const(c)) => Some(c),
            _ => None,
        };
        let zero = |v: ValueId| {
            matches!(
                insts.get(v.index()).map(|i| i.op),
                Some(Op::Const(0) | Op::Bit(false))
            )
        };
        match inst.op {
            Op::Const(c) | Op::Pool(c) => Fam::Consts(BTreeSet::from([c])),
            Op::Bin(BinOp::And, y, m) if matches!(cst(m), Some(0xff | 0xffff)) => {
                self.family_of(b, insts, y, seen)
            }
            // A copy: agbcc's `adds rD, rS, #0`.
            Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Or, y, k) if zero(k) => {
                self.family_of(b, insts, y, seen)
            }
            Op::Adc { a: y, b: k, c } if zero(k) && zero(c) => self.family_of(b, insts, y, seen),
            // An `ldr`'s rotate by its address's low bits: none, a word's
            // aligned (as [`FnPrinter::table_cases`] reads it).
            Op::Shift {
                kind: ShiftType::Ror,
                v,
                ..
            } if matches!(
                insts.get(v.index()).map(|i| i.op),
                Some(Op::Load {
                    width: Width::Word,
                    ..
                })
            ) =>
            {
                self.family_of(b, insts, v, seen)
            }
            Op::Shift {
                kind: ShiftType::Lsr | ShiftType::Asr,
                v,
                amount,
            } if matches!(cst(amount), Some(16 | 24)) => match insts.get(v.index()).map(|i| i.op) {
                Some(Op::Shift {
                    kind: ShiftType::Lsl,
                    v: y,
                    amount: a,
                }) if cst(a) == cst(amount) => self.family_of(b, insts, y, seen),
                _ => Fam::None,
            },
            Op::Load { .. } => {
                if let Some(fam) = self.slot_family(b, x.index(), seen) {
                    return fam;
                }
                let cur = std::mem::replace(&mut self.cur, b);
                let (typed, _, refs) = self.accesses(insts);
                let vs = self.access_values(insts, x.index(), &typed, &refs);
                self.cur = cur;
                vs.map_or(Fam::None, Fam::One)
            }
            Op::GetReg(r) => {
                // Its last write in the block before, else the block's way in.
                match insts[..x.index()]
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, i)| matches!(i.op, Op::SetReg(w, _) if w == r))
                {
                    Some((_, Inst { guard: Some(_), .. })) => Fam::None,
                    Some((
                        _,
                        &Inst {
                            op: Op::SetReg(_, v),
                            ..
                        },
                    )) => self.family_of(b, insts, v, seen),
                    Some(_) => Fam::None,
                    None => self.family_in(b, r.0, seen),
                }
            }
            _ => Fam::None,
        }
    }

    /// The family a reload of a frame slot takes (an enum parameter
    /// spilled to the stack and read back at the switch): the load at inst
    /// `i` of block `b` reaches its own frame's slot exactly, and those
    /// bytes are a parameter's home by the DWARF
    /// ([`FnPrinter::param_home_family`]); or the slot is one no
    /// callee reaches ([`FnPrinter::slot_kept`]), and every store into the
    /// function's frame
    /// that touches those bytes writes them from the same offset, as wide
    /// or wider; their values' families met. `None`: not such a load
    /// (ask its access instead).
    fn slot_family(&mut self, b: u32, i: usize, seen: &mut BTreeSet<(u32, u8)>) -> Option<Fam> {
        let fr = self.frame?;
        let frame::Place::Exact(o, n) = *fr.places.get(&(b, i))? else {
            return None;
        };
        if let Some(fam) = self.param_home_family(b, o, n) {
            return Some(fam);
        }
        if o + i32::from(n) > 0 || !self.slot_kept(fr, o, n)? {
            return None;
        }
        // A slot's way in, kept apart from the registers' (r is 0-15).
        if !seen.insert((o as u32, SLOT_WAY)) {
            return Some(Fam::Open);
        }
        let f = self.f;
        let mut stores = Vec::new();
        for (&(sb, si), p) in &fr.places {
            let Some(inst) = f.blocks.get(&sb).and_then(|gb| gb.block.insts.get(si)) else {
                continue;
            };
            let Op::Store { value, .. } = inst.op else {
                continue;
            };
            match *p {
                frame::Place::Exact(so, sn)
                    if so + i32::from(sn) <= o || o + i32::from(n) <= so => {}
                frame::Place::Exact(so, sn) if so == o && sn >= n && inst.guard.is_none() => {
                    stores.push((sb, value));
                }
                frame::Place::Elsewhere => {}
                _ => return Some(Fam::None),
            }
        }
        let mut fam = if stores.is_empty() {
            Fam::None
        } else {
            Fam::Open
        };
        for (sb, v) in stores {
            if matches!(fam, Fam::None) {
                break;
            }
            let insts = &f.blocks[&sb].block.insts;
            fam = fam.meet(self.family_of(sb, insts, v, seen));
        }
        Some(fam)
    }

    /// The family of the parameter whose stack home, the DWARF says,
    /// starts frame bytes `o..o + n` and fits in them where block `b`
    /// reads them (agbcc spills a `u8` parameter it reads after calls as
    /// a word, `str r1, [sp, #4]`): its argument register's
    /// ([`crate::types::Types::values_of_arg`]), whatever else is stored
    /// there (`fontId = str[i]` in a font change) or however its slot
    /// escapes. The bytes are that C variable, so its cases are its
    /// type's names. `None`: no such parameter, or another variable
    /// shares the bytes.
    fn param_home_family(&self, b: u32, o: i32, n: u8) -> Option<Fam> {
        let map = self.holes.dwarf.as_deref()?;
        let vars = map.locals.get(&self.f.entry)?;
        let entry = self.f.blocks.get(&self.f.entry)?;
        let base = crate::dwarf::prologue_sp(&entry.block.insts)?;
        let types = self.holes.types.as_deref().or(self.holes.values.as_deref());
        let size = |c: Option<&str>| {
            c.and_then(|c| Some(types?.size(&types?.of_c(c)?) as i32))
                .filter(|&z| z > 0)
                .unwrap_or(4)
        };
        let (lo, hi) = (o, o + i32::from(n));
        let mut home = None;
        for l in vars {
            let crate::names::Home::Slot(k) = l.home else {
                continue;
            };
            let (a, z) = (base + k, base + k + size(l.ty.as_deref()));
            if z <= lo || hi <= a || !(l.from <= b && b < l.to) {
                continue;
            }
            if home.is_some() || !l.param || a != lo || z > hi {
                return None;
            }
            home = Some(l);
        }
        let ident = map.local_ident(&home?.name)?;
        let values = self.holes.values.as_deref()?;
        let r = values
            .proto_of(self.f.entry)?
            .args
            .iter()
            .position(|a| a.as_ref().is_some_and(|(id, _)| *id == ident))?;
        values.values_of_arg(self.f.entry, r).cloned().map(Fam::One)
    }

    /// Whether no callee reaches bytes `o..o + n` of `fr`, a frame slot
    /// (`None`: no slot holds them): it doesn't escape, or it escapes only
    /// by [`Kind::Call`] from addresses at or below it each of which lies
    /// in a lent object (`self.locals`) that ends below it, whose borrowers
    /// reach only its bytes ([`frame::lend`]).
    fn slot_kept(&self, fr: &Frame, o: i32, n: u8) -> Option<bool> {
        let s = fr.slots.iter().find(|s| s.lo <= o && o < s.hi)?;
        if o + i32::from(n) > s.hi {
            return Some(false);
        }
        if !s.escapes() {
            return Some(true);
        }
        if s.escapes != Kind::Call as u8 || fr.passed_else.iter().any(|&k| k < s.hi) {
            return Some(false);
        }
        let lent_below = |k: i32| {
            self.locals
                .iter()
                .any(|l| l.lent && l.holds(k) && l.lo + l.len as i32 <= s.lo)
        };
        Some(
            fr.lends
                .values()
                .flatten()
                .all(|&(_, k)| k >= s.hi || lent_below(k)),
        )
    }

    /// The family register `r` holds where block `b` starts: the one each
    /// way in leaves in it (a call's or a SWI's return none in r0-r3, r12
    /// or lr), the entry's a parameter's whose C type is an enum family's
    /// ([`crate::types::Types::values_of_arg`]).
    fn family_in(&mut self, b: u32, r: u8, seen: &mut BTreeSet<(u32, u8)>) -> Fam {
        if !seen.insert((b, r)) {
            return Fam::Open;
        }
        let mut fam = Fam::Open;
        if b == self.f.entry {
            let vs = (r < 4)
                .then(|| self.holes.values.as_deref()?.values_of_arg(b, r as usize))
                .flatten();
            fam = fam.meet(vs.cloned().map_or(Fam::None, Fam::One));
        }
        let f = self.f;
        if self.ways_in.is_none() {
            let mut m: BTreeMap<u32, Vec<(u32, ExitInfo)>> = BTreeMap::new();
            for (&k, gb) in &f.blocks {
                for x in exits(self.ctx, gb) {
                    for t in successors(self.ctx, &x) {
                        m.entry(t).or_default().push((k, x));
                    }
                }
            }
            self.ways_in = Some(m);
        }
        let ins = self
            .ways_in
            .as_ref()
            .and_then(|m| m.get(&b))
            .cloned()
            .unwrap_or_default();
        for (p, x) in ins {
            if matches!(fam, Fam::None) {
                break;
            }
            let returns = x.ret == Some(b)
                || matches!(x.plan, Plan::Call { ret, .. } | Plan::CallVia { ret, .. } if ret == b)
                || matches!(x.plan, Plan::Swi { next } if next == b);
            // A direct call's result in r0 takes its callee's family, or
            // the one a constant it is passed keys ([`keyed_family`];
            // readable/constants-by-name); what else a call returns in,
            // none.
            if returns && r == 0 {
                let target = match x.plan {
                    Plan::Call { target, ret, .. } if ret == b => Some(target),
                    _ => None,
                };
                let pi = &f.blocks[&p].block.insts;
                let vs = target.and_then(|k| {
                    let t = self.holes.values.as_deref()?;
                    t.values_of_ret(k)
                        .or_else(|| keyed_family(t, k, pi, x.index))
                });
                match vs {
                    Some(vs) => {
                        fam = fam.meet(Fam::One(vs.clone()));
                        continue;
                    }
                    None => return Fam::None,
                }
            }
            if returns && matches!(r, 0..=3 | 12 | 14) {
                return Fam::None;
            }
            let pi = &f.blocks[&p].block.insts;
            let last = pi[..x.index.min(pi.len())]
                .iter()
                .rposition(|i| matches!(i.op, Op::SetReg(w, _) if w.0 == r));
            let got = match last.map(|n| &pi[n]) {
                Some(Inst { guard: Some(_), .. }) => Fam::None,
                Some(&Inst {
                    op: Op::SetReg(_, v),
                    ..
                }) => self.family_of(p, pi, v, seen),
                Some(_) => Fam::None,
                None => self.family_in(p, r, seen),
            };
            fam = fam.meet(got);
        }
        fam
    }

    /// [`switch::named_pattern`] by the names `vs` gives, recorded for
    /// `main.rs`'s declarations ([`FnPrinter::value_name`]).
    pub(super) fn named_pattern(
        &self,
        ranges: &[(u32, u32)],
        vs: &BTreeMap<u32, String>,
    ) -> String {
        let (p, used) = switch::named_pattern(ranges, |v| vs.get(&v).cloned());
        for v in used {
            self.value_name(vs, v);
        }
        p
    }
}

/// The register number [`FnPrinter::slot_family`] marks a frame slot's
/// way in by, in the `seen` set of (block, register) ways.
const SLOT_WAY: u8 = 0xff;

/// What the ways into a value say of the family of named values it
/// takes ([`FnPrinter::value_family`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Fam {
    /// Nothing yet: only ways round a loop back to where it was asked.
    Open,
    /// Only these constants yet, which a family holding them all takes in.
    Consts(BTreeSet<u32>),
    /// This family's, its names by value.
    One(BTreeMap<u32, String>),
    /// None, or two that differ.
    None,
}

impl Fam {
    /// Both ways' family.
    pub(super) fn meet(self, o: Fam) -> Fam {
        match (self, o) {
            (Fam::Open, x) | (x, Fam::Open) => x,
            (Fam::Consts(mut a), Fam::Consts(b)) => {
                a.extend(b);
                Fam::Consts(a)
            }
            (Fam::Consts(c), Fam::One(vs)) | (Fam::One(vs), Fam::Consts(c))
                if c.iter().all(|k| vs.contains_key(k)) =>
            {
                Fam::One(vs)
            }
            (Fam::One(a), Fam::One(b)) if a == b => Fam::One(a),
            _ => Fam::None,
        }
    }
}

/// The family callee `k`'s result takes by the constant an argument
/// register holds at the call, the exit at inst `at` of `insts`
/// ([`crate::types::Types::values_of_keyed`]: `GetMonData2(mon,
/// MON_DATA_SPECIES)` gives a species): the register's last write before
/// it in the block, unguarded.
fn keyed_family<'t>(
    t: &'t crate::types::Types,
    k: u32,
    insts: &[Inst],
    at: usize,
) -> Option<&'t BTreeMap<u32, String>> {
    let mut found = None;
    for r in t.keyed_regs(k) {
        let w = insts[..at.min(insts.len())]
            .iter()
            .rposition(|i| matches!(i.op, Op::SetReg(w, _) if w.index() == r));
        let Some(Inst {
            op: Op::SetReg(_, v),
            guard: None,
            ..
        }) = w.map(|w| &insts[w])
        else {
            continue;
        };
        let Some(c) = konst(insts, *v) else { continue };
        match (found, t.values_of_keyed(k, r, c)) {
            (_, None) => {}
            (None, Some(vs)) => found = Some(vs),
            (Some(a), Some(b)) if a == b => {}
            // Two registers key two families: none.
            (Some(_), Some(_)) => return None,
        }
    }
    found
}

/// Whether a family's names are flags: three or more, each a single bit
/// (or 0, none set), so a mask of its values is their `|`
/// (readable/constants-by-name).
pub(super) fn is_flags(vs: &BTreeMap<u32, String>) -> bool {
    vs.keys().filter(|&&k| k != 0).count() >= 3 && vs.keys().all(|k| k.count_ones() <= 1)
}
