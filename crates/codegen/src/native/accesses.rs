//! Memory accesses: which global, field, ROM object or I/O register each
//! is, its address's text, and its count in the metrics.

use super::*;

impl FnPrinter<'_, '_> {
    /// A block's accesses printed as a typed global's field, and the
    /// address arithmetic only they used, which isn't printed; the
    /// computed accesses into one global; and those through a heap
    /// `Ref<T>` ([`FnPrinter::block`]; `cur` the block).
    #[allow(clippy::type_complexity)]
    pub(super) fn accesses(
        &self,
        insts: &[Inst],
    ) -> (Vec<Option<Place>>, Vec<Option<Obj>>, Vec<Option<HeapRef>>) {
        let mut typed: Vec<Option<Place>> = insts
            .iter()
            .map(|inst| {
                let (a, w) = const_access(insts, &inst.op)?;
                self.globals.place(a, w)
            })
            .collect();
        // The computed accesses into one global (native/ref-in-object),
        // which print their address: the pointer finds or checks the field.
        let mut pc = 0;
        let objs: Vec<Option<Obj>> = insts
            .iter()
            .enumerate()
            .map(|(i, inst)| {
                if let Op::Insn(a) = inst.op {
                    pc = a;
                }
                if const_access(insts, &inst.op).is_some() {
                    return None;
                }
                let (lo, hi, w) = computed_ram(self.ctx, insts, i, pc)?;
                self.globals
                    .object(globals::guest(lo), globals::guest(hi), w)
            })
            .collect();
        // The bitfields the accesses through a typed pointer name
        // (native/lift-bitfields).
        let bitfields = self.bitfields(insts);
        // The accesses the value sets don't bound that the heap's run
        // types (native/ref-heap): a field through a `Ref<T>`, which
        // prints its address too.
        let mut pc = 0;
        let mut refs: Vec<Option<HeapRef>> = insts
            .iter()
            .enumerate()
            .map(|(i, inst)| {
                if let Op::Insn(a) = inst.op {
                    pc = a;
                }
                let (Op::Load { addr, .. } | Op::Store { addr, .. }) = inst.op else {
                    return None;
                };
                if typed[i].is_some() || objs[i].is_some() {
                    return None;
                }
                // A load from one of ROM's statics indexes it instead
                // (native/rom-data-statics).
                if self.rom_static(insts, &inst.op, pc).is_some() {
                    return None;
                }
                let heap = (self.vsa_where(insts, addr, pc) == Where::Unknown)
                    .then(|| self.heap.access.get(&(self.f.entry, self.cur, i)).copied())
                    .flatten();
                // Else through a pointer the names files type
                // (native/lift-typed-access), where it lands on a field:
                // not a frame's local, which prints as one. One that is a
                // typed pointer plus a scaled index prints as an element
                // (native/lift-index-names), where it names one: that
                // takes the place of its bitfields (native/lift-bitfields).
                let mut idx = None;
                let mut bits = bitfields.bits.get(&i).copied();
                let (f, named) = match heap {
                    Some(f) => (f, false),
                    None => {
                        let at = self.field_at.get(&(self.cur, i))?;
                        let maps = self.holes.fields.as_deref()?;
                        let width = match inst.op {
                            Op::Load { width, .. } | Op::Store { width, .. } => bytes(width),
                            _ => unreachable!(),
                        };
                        let local = self.in_local(i);
                        if local {
                            return None;
                        }
                        idx = self.field_idx.get(&(self.cur, i)).filter(|x| {
                            fields::pointer_indexed(&maps.types, x, width, "", "", "").is_some()
                        });
                        if idx.is_some() {
                            bits = None;
                        }
                        // Bitfields it names none of: through the
                        // accessor of all it holds.
                        let joined = bits.is_none() && self.holds_bitfields(i, inst);
                        let printed = match (idx, joined) {
                            (Some(_), _) => true,
                            (None, true) => maps.types.joined(&at.ty, at.off, width).is_some(),
                            (None, false) => {
                                fields::pointer(&maps.types, at, width, "", 0, bits).is_some()
                            }
                        };
                        if !printed {
                            return None;
                        }
                        let f = heap::Field {
                            ty: 0,
                            off: at.off,
                            width: width as u8,
                        };
                        (f, true)
                    }
                };
                // Through the pointer the address adds a constant to, if
                // that's in the object: the addition isn't printed. And
                // the one that adds a constant to, and so on, while the
                // constants stay in it (`p + 0x888 + 4` is `p`;
                // readable/index-fold).
                let plus = |v: ValueId, off: u32| match insts[v.index()].op {
                    Op::Bin(BinOp::Add, x, y) if konst(insts, v).is_none() => {
                        match (konst(insts, x), konst(insts, y)) {
                            (None, Some(c)) if c <= off => Some((x, c)),
                            (Some(c), None) if c <= off => Some((y, c)),
                            _ => None,
                        }
                    }
                    // Thumb's `adds rd, rn, #k` (agbcc's address of a
                    // field past a load's reach), for a named field.
                    Op::Adc { a, b, c }
                        if named && matches!(insts[c.index()].op, Op::Bit(false)) =>
                    {
                        match (konst(insts, a), konst(insts, b)) {
                            (None, Some(c)) if c <= off => Some((a, c)),
                            (Some(c), None) if c <= off => Some((b, c)),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                let mut base = plus(addr, f.off);
                while let Some((x, c)) = base
                    && let Some((y, d)) = plus(x, f.off - c)
                {
                    base = Some((y, c + d));
                }
                let (base, ix, ix2) = match idx {
                    Some(x) => (Some((x.base, 0)), Some(x.i), x.j.map(|(j, _)| j)),
                    None => (base, None, None),
                };
                Some(HeapRef {
                    f,
                    base,
                    idx: ix,
                    idx2: ix2,
                    named,
                    bits: bits.filter(|_| named),
                    fold: None,
                    joined: named
                        && ix.is_none()
                        && bits.is_none()
                        && self.holds_bitfields(i, inst),
                })
            })
            .collect();
        // A fold needs its load printed by name too: it takes its place.
        for (&s, fold) in &bitfields.folds {
            let named = |i: usize| refs[i].is_some_and(|r| r.named && r.bits.is_some());
            if named(s) && named(fold.load) {
                refs[s].as_mut().expect("named").fold = Some(*fold);
            }
        }
        // A struct global's bitfield the code names prints as its getter
        // or setter (native/lift-global-bitfields).
        for (&i, &bits) in &bitfields.bits {
            let Some((a, w)) = const_access(insts, &insts[i].op) else {
                continue;
            };
            let (Some(p), Some((owner, ident))) =
                (&mut typed[i], self.globals.bitfield(a, w, bits))
            else {
                continue;
            };
            p.bit = Some(globals::Bit {
                owner,
                ident,
                lo: bits.0,
                read: bitfields.reads.contains(&i),
                fold: None,
                set: bitfields.sets.contains(&i).then_some(bits.0),
            });
        }
        for (&s, fold) in &bitfields.folds {
            let named = |i: usize| typed[i].as_ref().is_some_and(|p| p.bit.is_some());
            if named(s) && named(fold.load) {
                typed[s]
                    .as_mut()
                    .and_then(|p| p.bit.as_mut())
                    .expect("named")
                    .fold = Some(*fold);
            }
        }
        (typed, objs, refs)
    }

    /// Each load and store of the block from `from` on whose RAM place
    /// the lift knows, into [`Soft::touches`] ([`find_field`]): a
    /// constant address, one the value sets bound (each element of an
    /// array global it indexes, else each aligned slot of its range), or
    /// a field through a pointer the names files type.
    pub(super) fn touches(&mut self, insts: &[Inst], from: usize, objs: &[Option<Obj>]) {
        let mut pc = 0;
        for (i, inst) in insts.iter().enumerate() {
            if let Op::Insn(a) = inst.op {
                pc = a;
            }
            let write = match inst.op {
                Op::Store { .. } => true,
                Op::Load { .. } => false,
                _ => continue,
            };
            if i < from {
                continue;
            }
            let place = if let Some((lo, w)) = const_access(insts, &inst.op) {
                find_field::Place::Ram {
                    lo,
                    hi: lo,
                    w,
                    stride: w,
                }
            } else if let Some((lo, hi, w)) = computed_ram(self.ctx, insts, i, pc) {
                let stride = match &objs[i] {
                    Some(Obj::Index { elem, .. }) => (*elem).max(w),
                    _ => w,
                };
                find_field::Place::Ram { lo, hi, w, stride }
            } else if let Some((at, w, _)) = self.typed_access(i, inst) {
                find_field::Place::Typed {
                    ty: at.ty.clone(),
                    off: at.off,
                    w,
                }
            } else {
                continue;
            };
            self.soft.touches.push(find_field::Touch {
                func: self.f.entry,
                at: pc,
                write,
                place,
            });
        }
    }

    /// The bitfields access `i` of the block can name through a pointer
    /// the names files type ([`fields`], [`crate::types::Types::bits_at`]):
    /// empty for any other access or inst, or one that holds bitfields
    /// with no accessor of its width.
    fn bitfield_unit(&self, i: usize, inst: &Inst) -> Vec<(u32, u32)> {
        match self.typed_access(i, inst) {
            Some((at, w, maps)) => maps.types.bits_at(&at.ty, at.off, w),
            None => Vec::new(),
        }
    }

    /// Whether access `i` of the block holds a bitfield (with others or
    /// not) through a pointer the names files type
    /// ([`crate::types::Types::joined`]).
    fn holds_bitfields(&self, i: usize, inst: &Inst) -> bool {
        self.typed_access(i, inst)
            .is_some_and(|(at, w, maps)| maps.types.joined(&at.ty, at.off, w).is_some())
    }

    /// Access `i` through a pointer the names files type, not a frame's
    /// local: where it is in its object, its width and the types.
    fn typed_access(&self, i: usize, inst: &Inst) -> Option<(&fields::At, u32, &fields::Maps)> {
        let (Op::Load { width, .. } | Op::Store { width, .. }) = inst.op else {
            return None;
        };
        let at = self.field_at.get(&(self.cur, i))?;
        let maps = self.holes.fields.as_deref()?;
        let local = self.in_local(i);
        (!local).then_some((at, bytes(width), maps))
    }

    /// The block's bitfield accesses ([`bitfields`]): which field each
    /// names, and the stores printed as `set_bits`; through a typed
    /// pointer or into a struct global at its constant address.
    fn bitfields(&self, insts: &[Inst]) -> bitfields::Found {
        if self.holes.fields.is_none() {
            return bitfields::Found::default();
        }
        let unread = self.dead.get(&self.cur).filter(|d| d.len() == insts.len());
        bitfields::find(
            insts,
            |i| match const_access(insts, &insts[i].op) {
                // A struct global's, at its constant address
                // (native/lift-global-bitfields).
                Some((a, w)) => self.globals.bits_at(a, w),
                None if self.holds_bitfields(i, &insts[i]) => self.bitfield_unit(i, &insts[i]),
                None => Vec::new(),
            },
            |i| unread.is_some_and(|d| d[i]),
        )
    }

    /// Count access `i` where it holds bitfields through a typed pointer
    /// ([`FnPrinter::bitfield_unit`]): by the field it names, or as one
    /// left to the arithmetic (native/lift-bitfields).
    ///
    /// One into a struct global (at its constant address, or pinned to
    /// it: `off`, its offset in `Game::ram`) whose layout holds the bitfields prints through their storage
    /// field, named for them all: joined, but where it is the getter or
    /// setter, counted where printed (native/lift-global-bitfields).
    pub(super) fn count_bitfield(
        &mut self,
        i: usize,
        inst: &Inst,
        r: Option<HeapRef>,
        typed: &Option<Place>,
        off: Option<u32>,
    ) {
        let w = match inst.op {
            Op::Load { width, .. } | Op::Store { width, .. } => bytes(width),
            _ => return,
        };
        if off.is_some_and(|o| self.globals.holds_bits(o, w)) {
            match typed.as_ref().and_then(|p| p.bit.as_ref()) {
                Some(b) if b.read || b.fold.is_some() || b.set.is_some() => {}
                _ => self.soft.bitfield_joined += 1,
            }
            return;
        }
        if !self.holds_bitfields(i, inst) {
            return;
        }
        match r.filter(|r| r.named) {
            Some(r) if r.bits.is_some() => {}
            Some(r) if r.joined => self.soft.bitfield_joined += 1,
            _ => self.soft.bitfield_arith += 1,
        }
    }

    /// The names of the values the field or global the access at inst `i`
    /// reads or writes whole takes (`[values]`; native/lift-value-names),
    /// by value: a typed global's ([`Place::values`]) or a field through a
    /// pointer the names files type ([`fields::values`]).
    pub(super) fn access_values(
        &self,
        insts: &[Inst],
        i: usize,
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
    ) -> Option<BTreeMap<u32, String>> {
        if let Some(p) = &typed[i] {
            return p.values.clone();
        }
        let r = refs[i]?;
        if !r.named {
            return None;
        }
        let (Op::Load { width, .. } | Op::Store { width, .. }) = insts[i].op else {
            return None;
        };
        let maps = self.holes.fields.as_deref()?;
        let at = self.field_at.get(&(self.cur, i))?;
        fields::values(&maps.types, at, bytes(width)).cloned()
    }

    /// `k` by its name where `x` is a value of the current block whose
    /// family [`FnPrinter::load_values`] holds: a compare's constant, or
    /// (`bit`) a mask's bit, where the family is flags ([`is_flags`]).
    pub(super) fn load_value(&self, x: ValueId, k: u32, bit: bool) -> Option<String> {
        let vs = self.load_values.get(&x.index())?;
        if bit && !is_flags(vs) {
            return None;
        }
        self.value_name(vs, k)
    }

    /// Whether the access `i` names ([`FnPrinter::field_ptr`]) is a whole
    /// signed integer field ([`crate::types::Types::signed_at`]).
    pub(super) fn field_signed(&self, i: usize, r: HeapRef) -> bool {
        let Some(maps) = self.holes.fields.as_deref() else {
            return false;
        };
        let w = r.f.width as u32;
        if r.idx.is_some() {
            return self
                .field_idx
                .get(&(self.cur, i))
                .is_some_and(|x| fields::indexed_signed(&maps.types, x, w));
        }
        !r.joined
            && r.bits.is_none()
            && self
                .field_at
                .get(&(self.cur, i))
                .is_some_and(|at| maps.types.signed_at(&at.ty, at.off, w))
    }

    /// The printed pointer of the access at inst `i` through a pointer
    /// the names files type ([`fields::pointer`]), counted.
    pub(super) fn field_ptr(&mut self, i: usize, r: HeapRef, addr: ValueId) -> String {
        let maps = self
            .holes
            .fields
            .as_deref()
            .expect("a named access has types");
        if let Some(ix) = r.idx {
            let x = &self.field_idx[&(self.cur, i)].clone();
            let (p, ix, start) = match self.ptr_reads.get(&(self.cur, x.base.index())) {
                // A stepped pointer: what it pointed into before the loop
                // ([`FnPrinter::stepped_base`]).
                Some((_, p, ix)) if x.i == fields::Leaf::Val(x.base) => {
                    let (reg, round) = &self.ptr_rounds[&(self.cur, x.base.index())];
                    match self
                        .stepped_base(*reg, round, x.at.off)
                        .filter(|_| x.at.off != 0)
                    {
                        Some(m) => {
                            self.soft.field_bases += 1;
                            (m, ix.clone(), true)
                        }
                        None => (p.clone(), ix.clone(), false),
                    }
                }
                // The base a field's address in a register is from
                // ([`field_base`]).
                _ => match self
                    .field_base(i, x.base, x.at.off)
                    .filter(|_| x.at.off != 0)
                {
                    Some(m) => {
                        self.soft.field_bases += 1;
                        (m, fields::index_text(x, &self.leaf(ix)), true)
                    }
                    None => (
                        self.val(x.base),
                        fields::index_text(x, &self.leaf(ix)),
                        false,
                    ),
                },
            };
            let j = x.j.map_or(String::new(), |(j, _)| self.leaf(j));
            let (e, whole) =
                fields::pointer_indexed_at(&maps.types, x, r.f.width as u32, &p, &ix, &j, start)
                    .expect("checked when the access was found");
            self.soft.named_index += 1;
            if whole {
                self.soft.named_fields += 1;
            } else {
                self.soft.named_inside += 1;
            }
            return e;
        }
        let at = self.field_at[&(self.cur, i)].clone();
        let (x, k) = match r.base {
            Some((b, c)) => (b, at.off - c),
            None => (addr, at.off),
        };
        // A field's address a register holds, on its base's register
        // ([`field_base`]): the same address.
        let (p, k) = match self.field_base(i, x, k).filter(|_| k != 0) {
            Some(m) => {
                self.soft.field_bases += 1;
                (m, 0)
            }
            None => (self.val(x), k),
        };
        if r.joined {
            return fields::joined_pointer(
                &maps.types,
                &mut self.soft.joined,
                &at,
                r.f.width as u32,
                &p,
                k,
            )
            .expect("checked when the access was found");
        }
        let (e, whole) = fields::pointer(&maps.types, &at, r.f.width as u32, &p, k, r.bits)
            .expect("checked when the access was found");
        if whole {
            self.soft.named_fields += 1;
        } else {
            self.soft.named_inside += 1;
        }
        e
    }

    /// Count an access by the instruction at `at`: one printed `typed` as
    /// a field as that; a constant address by
    /// its region; else as the value-set analysis knows the instruction's
    /// addresses (code it didn't reach, such as discovery's gaps, is
    /// unknown). An sp-relative one also by whether the slot it reaches
    /// escapes ([`frame`]; one the frame's run didn't place, as escaping).
    pub(super) fn count(
        &mut self,
        insts: &[Inst],
        addr: ValueId,
        at: u32,
        i: usize,
        store: bool,
        typed: Option<Where>,
    ) -> Where {
        let w = typed.unwrap_or_else(|| self.vsa_where(insts, addr, at));
        *self.soft.access.entry((store, w)).or_default() += 1;
        self.soft.ref_unexplained += (w == Where::Unknown
            && self.heap.unexplained.contains(&(self.f.entry, self.cur, i)))
            as u64;
        self.soft.unexplained += (w == Where::Computed(0)) as u64;
        if w == Where::Sp {
            let esc = self
                .frame
                .and_then(|f| f.escapes_at(self.cur, i))
                .unwrap_or(true);
            let callers = self.frame.is_some_and(|f| f.in_callers(self.cur, i));
            let k = match (esc, callers) {
                (true, _) => 1,
                (false, true) => 2,
                (false, false) => 0,
            };
            self.soft.sp_slots[k] += 1;
        }
        w
    }

    /// The address of a byte access by `width` at `addr`, aligned by
    /// `mask` (` & !1`): a constant one in I/O space by the register's name
    /// (`REG_IME`, `(REG_VCOUNT + 0x1)`; [`crate::io_regs::base`],
    /// `native/lift-io-names`), the same value; else the value.
    pub(super) fn io_addr(
        &mut self,
        insts: &[Inst],
        addr: ValueId,
        width: Width,
        mask: &str,
    ) -> String {
        let w = bytes(width);
        let Some(x) = konst(insts, addr).filter(|&x| metrics::region(x) == 1) else {
            return format!("{}{mask}", self.val(addr));
        };
        let Some((reg, off)) = crate::io_regs::base(x, w) else {
            self.soft.io_unnamed += 1;
            return format!("{}{mask}", self.val(addr));
        };
        self.soft.io_named += 1;
        self.soft.io_regs.insert(reg);
        let name = crate::io_regs::ident(reg);
        let a = match off {
            0 => name,
            o => format!("({name} + {o:#x})"),
        };
        // An aligned constant's mask changes nothing.
        if x % w == 0 { a } else { format!("{a}{mask}") }
    }

    /// Both the printer and its use counts substitute the index for the
    /// address, so the base and scale disappear when nothing else reads them.
    pub(super) fn rom_table(
        &self,
        insts: &[Inst],
        i: usize,
    ) -> Option<(rom_data::RomObj, &fields::Indexed)> {
        let x = self.field_idx.get(&(self.cur, i))?;
        let base = konst(insts, x.base)?;
        let at = insts[..i].iter().rev().find_map(|inst| match inst.op {
            Op::Insn(a) => Some(a),
            _ => None,
        })?;
        let extent = computed_rom(self.ctx, insts, &insts[i].op, at)?;
        let t = &self.holes.fields.as_ref()?.types;
        Some((
            self.rom_data.table(t, &self.holes.names, base, x, extent)?,
            x,
        ))
    }

    /// The ROM static a load reads ([`rom_data`]), if the value sets bound
    /// it to one.
    pub(super) fn rom_static(&self, insts: &[Inst], op: &Op, at: u32) -> Option<&rom_data::RomObj> {
        let (lo, hi, w) = computed_rom(self.ctx, insts, op, at)?;
        self.rom_data.object(lo, hi, w)
    }

    /// Where an access by the instruction at `at` is, untyped: a constant
    /// address by its region; else as the value-set analysis knows the
    /// instruction's addresses.
    pub(super) fn vsa_where(&self, insts: &[Inst], addr: ValueId, at: u32) -> Where {
        match konst(insts, addr) {
            Some(a) => Where::Const(metrics::region(a)),
            None => match self.ctx.disc.rec.accesses.get(&at) {
                Some(x) if x.stack_only() => Where::Sp,
                Some(x) if !x.sp && !x.top => x
                    .hull
                    .and_then(|(lo, hi)| metrics::region_of(lo, hi))
                    .map_or(Where::Unknown, Where::Computed),
                _ => Where::Unknown,
            },
        }
    }
}

/// The report's line on the names files' types (unit
/// `native/mirror-katam-names`): of the constant accesses into EWRAM or
/// IWRAM (`ram`: their offsets in `Game::ram` and widths), those in a
/// typed global, those exactly one of its scalars (an element or field,
/// [`crate::types::Types::walk`]), and those of these inside a struct or
/// union field (`gKirbys[1].base.x`). Counted only: the printer still
/// prints them as `Ram`'s fields ([`globals`]).
pub(super) fn typed_fields(t: &crate::types::Types, ram: &[(u32, u32)]) -> String {
    let (mut all, mut typed, mut whole, mut field) = (0, 0, 0, 0);
    for &(o, w) in ram {
        let a = globals::guest(o);
        all += 1;
        let Some((k, ty)) = t.global_at(a) else {
            continue;
        };
        typed += 1;
        let Some((p, _)) = t.walk(ty, a - k, w, None) else {
            continue;
        };
        whole += 1;
        if p.iter().any(|s| matches!(s, crate::types::Step::Field(_))) {
            field += 1;
        }
    }
    format!(
        "types (gbaa-lift --names): of {all} constant RAM accesses, {typed} in a typed global, \
         {whole} exactly one of its scalars, {field} a named struct field"
    )
}

/// How an access printed typed is counted: a constant address's field
/// (`Global`), a computed one's (`Object`), or a heap object's through
/// its `Ref<T>` (`Ref`).
pub(super) fn typed_as(field: &Option<Place>, obj: &Option<Obj>, r: bool) -> Option<Where> {
    match (field, obj, r) {
        (Some(_), _, _) => Some(Where::Global),
        (None, Some(_), _) => Some(Where::Object),
        (None, None, true) => Some(Where::Ref),
        (None, None, false) => None,
    }
}

/// An access printed as a heap object's field (native/ref-heap): the
/// field, and the pointer it goes through if not its address: a value
/// the address adds a constant to.
#[derive(Clone, Copy)]
pub(super) struct HeapRef {
    /// Not the heap's: a field of a type the names files give
    /// ([`fields`]), printed over the same `ld*`/`st*` (`f.ty` unused).
    pub(super) named: bool,
    pub(super) f: heap::Field,
    pub(super) base: Option<(ValueId, u32)>,
    /// A named access's index, the base then the typed pointer it is
    /// added to scaled ([`fields::Indexed`]; native/lift-index-names).
    pub(super) idx: Option<fields::Leaf>,
    /// Its second index, into an array in the first's element
    /// ([`fields::Indexed::j`]; readable/index-fold).
    pub(super) idx2: Option<fields::Leaf>,
    /// A named access's bitfield, by its bits ([`bitfields`]).
    bits: Option<(u32, u32)>,
    /// A named store printed as `g.set_bits(..)` with its load.
    pub(super) fold: Option<bitfields::Fold>,
    /// A named access holding bitfields that names none of them: through
    /// the accessor of all the fields it holds
    /// ([`fields::joined_pointer`]).
    joined: bool,
}

pub(super) fn bytes(w: Width) -> u32 {
    match w {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    }
}

/// A load or store whose address is a constant in RAM: its offset in
/// `Game::ram` (aligned as the access aligns it) and width in bytes.
pub(super) fn const_access(insts: &[Inst], op: &Op) -> Option<(u32, u32)> {
    let (Op::Load { width, addr } | Op::Store { width, addr, .. }) = *op else {
        return None;
    };
    let w = bytes(width);
    Some((globals::ram_at(konst(insts, addr)? & !(w - 1))?, w))
}

/// How the value sets know the address of the load or store `insts[i]`,
/// by the instruction at `at` (`analysis::vsa::func::Access`): its own
/// transfer's, where the instruction makes several (an `ldm`'s or `stm`'s
/// words, `Recovery::transfers`) and the block still has each of them,
/// else the whole instruction's, which an `ldm`'s words share
/// (readable/word-load-byte-fields: a struct copy's `stm` stores each
/// word at one address, not anywhere in the struct).
fn access_of(ctx: &Ctx, insts: &[Inst], i: usize, at: u32) -> Option<analysis::vsa::func::Access> {
    let whole = ctx.disc.rec.accesses.get(&at).copied();
    let Some(each) = ctx.disc.rec.transfers.get(&at).filter(|e| !e.is_empty()) else {
        return whole;
    };
    let start = insts[..=i]
        .iter()
        .rposition(|x| x.op == Op::Insn(at))
        .map_or(0, |s| s + 1);
    let end = insts[start..]
        .iter()
        .position(|x| matches!(x.op, Op::Insn(_)))
        .map_or(insts.len(), |e| start + e);
    let mem: Vec<usize> = (start..end)
        .filter(|&j| matches!(insts[j].op, Op::Load { .. } | Op::Store { .. }))
        .collect();
    match mem.iter().position(|&j| j == i) {
        Some(k) if mem.len() == each.len() => Some(each[k]),
        _ => whole,
    }
}

/// A load or store whose address isn't a constant in its block but which
/// the value sets bound to RAM ([`access_of`] `insts[i]`, by the
/// instruction at `at`): the offsets in `Game::ram` of its lowest and
/// highest address (aligned as the access aligns them, in one mirror) and
/// its width in bytes.
pub(super) fn computed_ram(
    ctx: &Ctx,
    insts: &[Inst],
    i: usize,
    at: u32,
) -> Option<(u32, u32, u32)> {
    let (Op::Load { width, addr } | Op::Store { width, addr, .. }) = insts[i].op else {
        return None;
    };
    if konst(insts, addr).is_some() {
        return None;
    }
    let x = access_of(ctx, insts, i, at)?;
    let (lo, hi) = x.hull.filter(|_| !x.sp && !x.top)?;
    if metrics::region_of(lo, hi) != Some(0) {
        return None;
    }
    let w = bytes(width);
    let (lo, hi) = (lo & !(w - 1), hi & !(w - 1));
    let (o_lo, o_hi) = (globals::ram_at(lo)?, globals::ram_at(hi)?);
    (o_hi >= o_lo && o_hi - o_lo == hi - lo).then_some((o_lo, o_hi, w))
}

/// A load whose address isn't a constant in its block but which the value
/// sets bound to ROM, by the instruction at `at`: its lowest and highest
/// address (aligned as the load aligns them) and its width in bytes
/// ([`rom_data`], native/rom-data-statics).
pub(super) fn computed_rom(ctx: &Ctx, insts: &[Inst], op: &Op, at: u32) -> Option<(u32, u32, u32)> {
    let Op::Load { width, addr } = *op else {
        return None;
    };
    if konst(insts, addr).is_some() {
        return None;
    }
    let x = ctx.disc.rec.accesses.get(&at)?;
    let (lo, hi) = x.hull.filter(|_| !x.sp && !x.top)?;
    if metrics::region_of(lo, hi) != Some(2) {
        return None;
    }
    let w = bytes(width);
    Some((lo & !(w - 1), hi & !(w - 1), w))
}

/// The values of a block's address arithmetic (constants and the ops
/// [`konst`] folds) that nothing uses but the accesses `typed` prints as
/// fields, which don't print their address; and the loads from constant
/// ROM addresses nothing uses (a literal pool's, whose word the IR has as
/// a `Pool` constant), with their addresses.
pub(super) fn dead_addresses(insts: &[Inst], typed: &[Option<Place>]) -> Vec<bool> {
    let mut uses = vec![0u32; insts.len()];
    for (i, inst) in insts.iter().enumerate() {
        let skip = match inst.op {
            Op::Load { addr, .. } | Op::Store { addr, .. } if typed[i].is_some() => Some(addr),
            _ => None,
        };
        let mut ops = inst.op.operands();
        if let Some(a) = skip {
            let k = ops
                .iter()
                .position(|&o| o == a)
                .expect("the access's address");
            ops.remove(k);
        }
        for o in ops.into_iter().chain(inst.guard) {
            uses[o.index()] += 1;
        }
    }
    let mut dead = vec![false; insts.len()];
    for i in (0..insts.len()).rev() {
        let folds = matches!(
            insts[i].op,
            Op::Const(_) | Op::Pool(_) | Op::Bin(..) | Op::Not(_)
        ) && konst(insts, ValueId(i as u32)).is_some();
        // A literal pool's load whose word the IR has as a `Pool` constant:
        // ROM reads change nothing.
        let pool = match insts[i].op {
            Op::Load { addr, .. } => konst(insts, addr).is_some_and(|a| metrics::region(a) == 2),
            _ => false,
        };
        if (folds && insts[i].guard.is_none() || pool) && uses[i] == 0 {
            dead[i] = true;
            for o in insts[i].op.operands() {
                uses[o.index()] -= 1;
            }
        }
    }
    dead
}
