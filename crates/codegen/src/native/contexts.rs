// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! One [`Code`] per context (the cartridge's code, each overlay's and RAM
//! copy's): the functions discovery missed, their frames, shapes and block
//! edges, and what the contexts take from and give to each other.

use super::*;

/// Fold the diamonds whose select has a declared helper's text
/// ([`fold`]; native/lift-task-struct): a `[[helper]]`'s `like` names a
/// folded select's region (its whole tree or its core,
/// [`helpers::regions_at`]) by its first instruction, and every diamond
/// whose fold has one of those texts is folded. The rest stay as they
/// are.
pub(super) fn fold_helper_diamonds(
    ctxs: &[(Ctx, u32)],
    built: &mut [Vec<Func>],
    specs: &[helpers::Spec],
) {
    let mut all: Vec<(usize, usize, Vec<fold::Fold>)> = Vec::new();
    for (ci, ((ctx, _), funcs)) in ctxs.iter().zip(built.iter()).enumerate() {
        for (fi, f) in funcs.iter().enumerate() {
            let fs = fold::folds(ctx, f);
            if !fs.is_empty() {
                all.push((ci, fi, fs));
            }
        }
    }
    let texts_of = |d: &fold::Fold| -> Vec<(u32, usize, usize, String)> {
        let insts = &d.block.block.insts;
        let (epochs, ats) = clones::positions(insts);
        d.selects
            .iter()
            .flat_map(|&s| helpers::regions_at(insts, &epochs, &ats, s))
            .map(|r| (r.first, r.inputs.len(), r.ops(), r.text()))
            .collect()
    };
    let mut texts: BTreeSet<String> = BTreeSet::new();
    for spec in specs.iter().filter(|s| s.kind == "fn") {
        for (_, _, fs) in &all {
            for d in fs {
                for (first, n, ops, t) in texts_of(d) {
                    if first == spec.like
                        && n == spec.params.len()
                        && spec.ops.is_none_or(|o| o == ops)
                    {
                        texts.insert(t);
                    }
                }
            }
        }
    }
    if texts.is_empty() {
        return;
    }
    for (ci, fi, fs) in all {
        let keep: Vec<fold::Fold> = fs
            .into_iter()
            .filter(|d| texts_of(d).iter().any(|(_, _, _, t)| texts.contains(t)))
            .collect();
        fold::apply(&mut built[ci][fi], keep);
    }
}

/// The literals of `funcs`' constant jumps (not calls) to a RAM
/// address, by their address in `ctx`: a pc-relative load of the target
/// in the jump's block, which no store there writes anywhere. Such a word
/// is a way in by a jump, which passes every register, not a pointer a
/// call may take ([`Passing::pointed`]; m4a's `SoundMain`, `ldr r3, =…;
/// bx r3` into its IWRAM mixer). Returned with the bytes every other
/// pc-relative load in `funcs` reads: a compiler shares one pool entry
/// between all the loads of a constant in a function, so a literal one
/// of those loads also reads may be stored, passed or called through,
/// and is not only a jump's ([`literals_only_jumped`]).
pub(super) fn jump_literals(ctx: &Ctx, funcs: &[Func]) -> (BTreeSet<u32>, BTreeSet<u32>) {
    // Each pc-relative load, by the instruction's address: the word it
    // reads, and whether some block has it as a qualifying jump's load.
    let mut loads: BTreeMap<u32, (u32, u32, bool)> = BTreeMap::new();
    for gb in funcs.iter().flat_map(|f| f.blocks.values()) {
        let b = &gb.block;
        let read = |a: u32, instr| {
            let insn = analysis::program::Insn {
                addr: a,
                thumb: b.thumb,
                size: if b.thumb { 2 } else { 4 },
                instr,
                bl: None,
            };
            analysis::vsa::func::pool_read(&insn)
        };
        for &(a, instr) in &gb.insns {
            if let Some((p, e)) = read(a, instr) {
                loads.entry(a).or_insert((p, e, false));
            }
        }
        for x in exits(ctx, gb) {
            let t = match x.plan {
                Plan::Static(t)
                | Plan::Dynamic {
                    ret: None,
                    target: Some(t),
                    ..
                } if x.ret.is_none() => t,
                _ => continue,
            };
            if !analysis::vsa::func::is_ram(t & !1) {
                continue;
            }
            let stored = b.insts.iter().any(
                |i| matches!(i.op, Op::Store { value, .. } if crate::func::fold(b, value) == Some(t)),
            );
            if stored {
                continue;
            }
            for &(a, instr) in &gb.insns {
                // A word's load, of the target.
                if let Some((p, e)) = read(a, instr)
                    && e.wrapping_sub(p) == 4
                    && p.checked_sub(ctx.base)
                        .is_some_and(|o| (o as usize) + 4 <= ctx.rom.len())
                    && ctx.read(p, 4) == t
                {
                    loads.insert(a, (p, e, true));
                }
            }
        }
    }
    let mut jumps = BTreeSet::new();
    let mut other = BTreeSet::new();
    for (p, e, jump) in loads.into_values() {
        if jump {
            jumps.insert(p);
        } else {
            let mut q = p;
            while q != e {
                other.insert(q);
                q = q.wrapping_add(1);
            }
        }
    }
    (jumps, other)
}

/// The jump literals ([`jump_literals`]' first set, ROM addresses) no
/// other load reads a byte of (its second): only those words are a jump's
/// alone, and dropped from the words a pointer may call through.
pub(super) fn literals_only_jumped(jumps: BTreeSet<u32>, other: &BTreeSet<u32>) -> BTreeSet<u32> {
    jumps
        .into_iter()
        .filter(|&p| !(0..4).any(|i| other.contains(&p.wrapping_add(i))))
        .collect()
}

/// One code context: the ROM, or an IWRAM copy at its destination.
pub(super) struct Code<'a> {
    pub(super) ctx: Ctx<'a>,
    pub(super) funcs: Vec<Func>,
    pub(super) sums: Summaries,
    pub(super) proof: Proof,
    /// Each function's stack frame ([`frame`]).
    pub(super) frames: BTreeMap<u32, Frame>,
}

/// The ROM targets `funcs` jump to (not call: a call's return site with
/// no code follows a call that never returns) where discovery found no
/// code.
pub(super) fn missing(ctx: &Ctx, funcs: &[Func]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for gb in funcs.iter().flat_map(|f| f.blocks.values()) {
        for x in exits(ctx, gb) {
            // A `bx` to a known place (a `bx pc` veneer's ARM code) too.
            if let Plan::Static(k)
            | Plan::Rekey(k)
            | Plan::Dynamic {
                target: Some(k), ..
            } = x.plan
                && (0x0800_0000..0x0A00_0000).contains(&(k & !1))
                && !ctx.is_code(k)
            {
                out.insert(k);
            }
        }
    }
    out
}

/// Take the ROM from `k` (a key) as code, up to the next instruction
/// discovery has, a Thumb `bx pc` or an ARM `b`, `bx lr` or `bx pc`, or
/// 64 instructions on: the block builder stops at the first exit, so what
/// lies past it is used only if something reaches it.
/// A Thumb `bl`'s halves are joined, the prefix's entry too if discovery
/// split them.
pub(crate) fn force_code(rom: &[u8], disc: &mut Discovery, k: u32) {
    use analysis::discovery::{Code, Evidence};
    use armv4t::decode::{Cond, Instr, Reg, decode_arm, decode_thumb};
    let thumb = k & 1 != 0;
    let mut a = k & !1;
    let half = |a: u32| -> Option<u16> {
        let o = (a - 0x0800_0000) as usize;
        rom.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let code = |size| Code {
        size,
        thumb,
        evidence: Evidence::Scanned,
    };
    // A `bl` whose return site (past any `nop`s, `mov r8, r8`) is data
    // discovery knows (a literal pool) never returns: what follows it
    // isn't code. Decoding on would take the pool for instructions
    // (agb's qrcodegen: a panic call, a `nop`, then the pool).
    let pools = &disc.data;
    let data = |a: u32| {
        let i = pools.partition_point(|&(_, end)| end <= a);
        pools.get(i).is_some_and(|&(start, _)| start <= a)
    };
    let no_return = |mut a: u32| {
        while half(a) == Some(0x46C0) {
            a += 2;
        }
        data(a)
    };
    // A Thumb `bx pc` ends the run too, and in ARM an unconditional `b`,
    // `bx lr` or `bx pc` (a `bx rN` may be a call, after `mov lr, pc`):
    // what follows is reached only by a jump, in the other state (a `bx
    // pc` veneer's ARM code two or four bytes on, which a Thumb run past
    // it would claim as Thumb, and the next veneer's Thumb code after
    // that ARM `b`: newlib's, side by side). Thumb runs on past its `b`s:
    // a gap function's every branch a round of its own would outrun the
    // rounds. For the same reason code discovery has in the other state
    // stops the run past its first instruction: the two would overwrite
    // each other.
    for i in 0..64 {
        if disc.code.get(&a).is_some_and(|c| c.thumb == thumb || i > 0) {
            return;
        }
        if !thumb {
            let o = (a - 0x0800_0000) as usize;
            let Some(w) = rom.get(o..o + 4) else { return };
            disc.code.insert(a, code(4));
            a += 4;
            match decode_arm(u32::from_le_bytes(w.try_into().unwrap()), a - 4) {
                Instr::Branch {
                    cond: Cond::Al,
                    link: false,
                    ..
                }
                | Instr::Bx {
                    cond: Cond::Al,
                    rm: Reg::Pc | Reg::Lr,
                } => return,
                _ => continue,
            }
        }
        let Some(h) = half(a) else { return };
        match decode_thumb(h, a) {
            Instr::ThumbBlHi { .. }
                if half(a + 2)
                    .is_some_and(|l| matches!(decode_thumb(l, a + 2), Instr::ThumbBlLo { .. })) =>
            {
                disc.code.insert(a, code(4));
                a += 4;
                if no_return(a) {
                    return;
                }
            }
            Instr::ThumbBlLo { .. }
                if disc
                    .code
                    .get(&(a - 2))
                    .is_some_and(|c| c.thumb && c.size == 2)
                    && half(a - 2).is_some_and(|p| {
                        matches!(decode_thumb(p, a - 2), Instr::ThumbBlHi { .. })
                    }) =>
            {
                disc.code.insert(a - 2, code(4));
                a += 2;
                if no_return(a) {
                    return;
                }
            }
            Instr::Bx { rm: Reg::Pc, .. } => {
                disc.code.insert(a, code(2));
                return;
            }
            _ => {
                disc.code.insert(a, code(2));
                a += 2;
            }
        }
    }
}

/// The ROM address of the literal an `ldr rN, [pc, #k]` at `at` reads, if
/// it is one and the word there is `c`. `src`: where the context's bytes
/// are in ROM (an IWRAM copy's source).
pub(super) fn literal(ctx: &Ctx, src: u32, at: u32, thumb: bool, c: u32) -> Option<u32> {
    let rd = |a: u32, n: usize| -> Option<u32> {
        let o = a.checked_sub(ctx.base)? as usize;
        let b = ctx.rom.get(o..o + n)?;
        Some(b.iter().rev().fold(0, |x, &y| x << 8 | y as u32))
    };
    let a = if thumb {
        let h = rd(at, 2)?;
        (h & 0xf800 == 0x4800).then(|| ((at + 4) & !3) + (h & 0xff) * 4)?
    } else {
        let w = rd(at, 4)?;
        let off = w & 0xfff;
        match w & 0x0fff_0000 {
            0x059f_0000 => at + 8 + off,
            0x051f_0000 => (at + 8).wrapping_sub(off),
            _ => return None,
        }
    };
    (rd(a, 4)? == c).then(|| a - ctx.base + src)
}

/// `holes` with a stand-in for each library routine the code has
/// (`Ctx::library`: libgcc's `__muldf3` and `__divdf3`, a call of
/// `runtime::softfloat`) and for each function inside one's code (its
/// special-case paths, which only it calls: never run), unless the holes
/// file has its own.
pub(super) fn library_standins(holes: &Holes, codes: &[Code]) -> Holes {
    let mut h = holes.clone();
    for c in codes {
        let lib = c.ctx.library();
        for f in c.funcs.iter().filter(|f| lib.inside(f.entry)) {
            let k = f.entry;
            let (code, why) = match lib.routines.get(&k) {
                Some(r) => (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n    \
                         let r = {}(a[0] as u64 | (a[1] as u64) << 32, a[2] as u64 | (a[3] as u64) << 32);\n    \
                         Ok([r as u32, (r >> 32) as u32, a[2], a[3]])\n}}\n",
                        r.call()
                    ),
                    format!(
                        "libgcc's {} (analysis::softfloat), found by its code: {}, bit-exact",
                        r.name(),
                        r.call()
                    ),
                ),
                None => (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n    \
                         unreachable!(\"0x{k:08x} is inside a libgcc routine that runtime::softfloat stands in for\")\n}}\n"
                    ),
                    "a path inside a libgcc routine the runtime stands in for (analysis::softfloat); only the routine calls it".into(),
                ),
            };
            h.standins.entry(k).or_insert((code, why));
        }
    }
    h
}

/// The functions whose entry lr (`r14` of their extended entry, `x_`) is
/// [`RET`] however they're entered (`native/lift-pop-return`). A call
/// (`f_`, `a_`, `call_fn`, an IRQ) passes `RET`; a fall or jump into
/// another function's entry (and the code after a call, where it is one)
/// passes the jumper's r14, which is `RET` where the summary's run saw r14
/// still the jumper's entry lr there ([`Summary::lr_into`]) and the
/// jumper is one of these, or where the run never reached the jump and
/// no path of it was cut short at a hole (the jump can't run: the code
/// after a call that never returns). The greatest such set: a cycle of
/// falls is entered from outside it. A jumper with no settled summary,
/// or a stand-in (its code is the holes file's), proves nothing of what
/// it jumps into.
///
/// A return the summary's run proved a jump to the entry lr
/// ([`Summary::lr_returns`]) is then a plain return: the word it pops is
/// the one its prologue pushed, under the run's assumptions, which the
/// lift's callers already rest on ([`crate::saves`]: a store through an
/// address it can't place doesn't hit a saved register's slot; a local
/// slot is a Rust local, which none can).
pub(super) fn lr_entries(codes: &[Code], all: &BTreeSet<u32>, holes: &Holes) -> BTreeSet<u32> {
    // (jumper, the function it jumps into, r14 proven its entry lr there)
    let mut pairs: Vec<(u32, u32, bool)> = Vec::new();
    for c in codes {
        for f in &c.funcs {
            let sum = c
                .sums
                .get(f.entry)
                .filter(|_| !holes.standins.contains_key(&f.entry));
            for gb in f.blocks.values() {
                for x in exits(&c.ctx, gb) {
                    for k in successors(&c.ctx, &x) {
                        if f.blocks.contains_key(&k) || !all.contains(&k) {
                            continue;
                        }
                        // A jump the run never reached, with no path of
                        // it cut short, can't run (the code after a call
                        // that never returns).
                        let ok =
                            sum.is_some_and(|s| s.lr_into.get(&k).copied().unwrap_or(!s.stopped));
                        pairs.push((f.entry, k, ok));
                    }
                }
            }
        }
    }
    let mut set = all.clone();
    loop {
        let out: Vec<u32> = pairs
            .iter()
            .filter(|&&(j, k, ok)| set.contains(&k) && (!ok || !set.contains(&j)))
            .map(|&(_, k, _)| k)
            .collect();
        if out.is_empty() {
            return set;
        }
        for k in out {
            set.remove(&k);
        }
    }
}

/// The functions that pass sp on to code needing the guest's sp exactly
/// (`native/lift-frame-gone`), whose sp arithmetic stays printed though
/// nothing of their frame is in memory: a frameless function's callees run
/// on its entry sp, and one that may store an address in its frame outside
/// the stack (a pointer to a local, in a global) stores one the native
/// check holds to the guest's. Code needs sp exactly where its own frame's
/// addresses may be stored outside the stack ([`frame::stores`],
/// native/lift-frame-exact-narrow: by itself, or by a callee it hands one
/// to; not a frame only lent to callees that read and write through the
/// address, nor one stored only into the DMA registers, a DMA's source,
/// which the native check doesn't compare; a frame whose sp the run lost
/// stores whatever it puts in it but its saves), or it switches stacks, it
/// is a stand-in or has no frame; or it passes sp on to such code: a call,
/// a tail call or fall, a call by value to one of a complete callee set
/// (to any function if the set isn't complete), unless sp is a constant
/// there (the reset's crt0 sets each mode's stack before it calls the
/// game's main: [`Frame::apart`]); or, where the IRQ handlers need it (an
/// IRQ wrapper's own code does), where they may run, on the stack
/// `bank_sp` gives them: a BIOS call, an idle loop's edge, or a store that
/// may run them ([`may_release_irq`]: to `IME` or `HALTCNT`;
/// native/lift-frame-exact-narrow).
pub(super) fn exact_sp(
    rom: &[u8],
    codes: &[Code],
    lends: &[frame::lend::Lends],
    all: &BTreeSet<u32>,
    holes: &Holes,
    sets: &Sets,
    psr: &PsrFns,
) -> ExactSp {
    // Whether each function's frame addresses may be stored outside the
    // stack, where the native check holds them to the guest's
    // (native/lift-frame-exact-narrow).
    let blocks: Vec<Vec<(u32, BTreeMap<u32, frame::FBlock>)>> = codes
        .iter()
        .map(|c| {
            c.funcs
                .iter()
                .map(|f| (f.entry, frame::fblocks(&c.ctx, f, all)))
                .collect()
        })
        .collect();
    let ios: Vec<_> = codes
        .iter()
        .map(|c| {
            // The DMA registers (DMA0SAD to DMA3CNT), which the native
            // check doesn't compare: a constant address, else Recovery's
            // value set.
            move |insts: &[Inst], addr: ValueId, at: u32| {
                let (lo, hi) = match konst(insts, addr) {
                    Some(a) => (a, a),
                    None => match c.ctx.disc.rec.accesses.get(&at) {
                        Some(x) if !x.sp && !x.top => match x.hull {
                            Some(h) => h,
                            None => return false,
                        },
                        _ => return false,
                    },
                };
                (0x0400_00B0..0x0400_00DC).contains(&lo) && (0x0400_00B0..0x0400_00DC).contains(&hi)
            }
        })
        .collect();
    let store_fns: Vec<frame::StoreFn> = codes
        .iter()
        .zip(&blocks)
        .zip(&ios)
        .flat_map(|((c, bs), io)| {
            bs.iter().map(move |(e, b)| frame::StoreFn {
                io,
                entry: *e,
                blocks: b,
                frame: c.frames.get(e),
            })
        })
        .collect();
    // A jump by value's callees, where it is closed (as below).
    let mut jumps: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for c in codes {
        for f in &c.funcs {
            for gb in f.blocks.values() {
                for x in exits(&c.ctx, gb) {
                    let Plan::Dynamic {
                        ret: None, target, ..
                    } = x.plan
                    else {
                        continue;
                    };
                    let thumb = gb.block.thumb;
                    let Ok(ts) = dyn_targets(&c.ctx, holes, x.at, thumb, target) else {
                        continue;
                    };
                    let out: Vec<u32> = ts
                        .into_iter()
                        .filter(|t| !f.blocks.contains_key(t))
                        .collect();
                    if closed_jump(&c.ctx, x.at, thumb) && out.iter().all(|t| all.contains(t)) {
                        jumps.insert(x.at, out);
                    }
                }
            }
        }
    }
    let set_of = |at: u32| {
        sets.get(&at)
            .map(|cs| cs.iter().copied().collect())
            .or_else(|| jumps.get(&at).cloned())
    };
    let stores = frame::stores(&store_fns, &set_of);
    // What each function passes sp on to.
    #[derive(Default)]
    struct Passes {
        to: BTreeSet<u32>,
        unknown: bool,
        irq: bool,
        own: bool,
        why: Vec<String>,
    }
    let mut fns: BTreeMap<u32, Passes> = BTreeMap::new();
    for (c, lend) in codes.iter().zip(lends) {
        for f in &c.funcs {
            let mut p = Passes::default();
            // A stand-in saying what it passes sp on to: those, and
            // nothing of the guest's code it replaces.
            if let Some(ts) = holes.sp_to.get(&f.entry)
                && holes.standins.contains_key(&f.entry)
            {
                p.to.extend(ts);
                fns.insert(f.entry, p);
                continue;
            }
            let frame = c.frames.get(&f.entry);
            // Its frame's addresses may be stored outside the stack, or
            // sp isn't the frame's.
            if holes.standins.contains_key(&f.entry) {
                p.why
                    .push("a stand-in (its holes entry has no sp_to)".into());
            }
            if stores.get(&f.entry).is_none_or(|m| m & frame::SP != 0) {
                p.why
                    .push("its frame's address may be stored outside the stack".into());
            }
            if frame.is_none_or(|fr| !fr.switches.is_empty() || !fr.fresh.is_empty()) {
                p.why
                    .push("sp isn't its frame's (a stack switch, or no frame)".into());
            }
            p.own = !p.why.is_empty();
            let sum = c.sums.get(f.entry);
            for (&k, gb) in &f.blocks {
                for x in exits(&c.ctx, gb) {
                    // On a stack of its own: the callee doesn't run on
                    // this function's sp, nor do the IRQ handlers.
                    if frame.is_some_and(|fr| fr.apart.contains(&x.at)) {
                        continue;
                    }
                    let mut callee = |t: u32| {
                        if !f.blocks.contains_key(&t) {
                            if all.contains(&t) {
                                p.to.insert(t);
                            } else {
                                {
                                    p.unknown = true;
                                    p.why.push(format!("a callee not lifted at {:#010x}", x.at));
                                }
                            }
                        }
                    };
                    match x.plan {
                        Plan::Call { target, ret } => {
                            callee(target);
                            // A return site that is another function's
                            // entry: the call returns into it, on this sp.
                            if !f.blocks.contains_key(&ret) && all.contains(&ret) {
                                p.to.insert(ret);
                            }
                        }
                        Plan::Static(t) | Plan::Rekey(t) => {
                            if !f.blocks.contains_key(&t) && all.contains(&t) {
                                p.to.insert(t);
                            }
                        }
                        Plan::Dynamic {
                            ret: Some(_),
                            target: Some(t),
                            ..
                        } if all.contains(&t) => callee(t),
                        Plan::Dynamic { ret: Some(_), .. }
                            if let Some(ts) =
                                rom_table_callees(&c.ctx, &gb.block.insts, &x, rom, all) =>
                        {
                            ts.into_iter().for_each(&mut callee)
                        }
                        Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => {
                            match sets.get(&x.at) {
                                Some(cs) => cs.iter().for_each(|&t| callee(t)),
                                None => {
                                    p.unknown = true;
                                    p.why.push(format!(
                                        "a call by value with no complete callee set at {:#010x}",
                                        x.at
                                    ));
                                }
                            }
                        }
                        Plan::Dynamic {
                            ret: None, target, ..
                        } => {
                            if sum.is_some_and(|s| s.lr_returns.contains(&x.at)) {
                                continue;
                            }
                            let thumb = gb.block.thumb;
                            match dyn_targets(&c.ctx, holes, x.at, thumb, target) {
                                Ok(ts) => ts.into_iter().for_each(&mut callee),
                                Err(_) => {
                                    p.unknown = true;
                                    p.why.push(format!(
                                        "a jump by value not resolved at {:#010x}",
                                        x.at
                                    ));
                                }
                            }
                            if !closed_jump(&c.ctx, x.at, thumb) {
                                {
                                    p.unknown = true;
                                    p.why.push(format!("a jump by value, not a proven return nor a closed table, at {:#010x}", x.at));
                                }
                            }
                        }
                        Plan::Swi { .. } => p.irq = true,
                        Plan::Undefined { .. } => {}
                        // Into another frame, on the sp it loaded.
                        Plan::Unwind => {
                            p.unknown = true;
                            p.why.push(format!("an unwind at {:#010x}", x.at));
                        }
                    }
                    if x.idle != Idle::No {
                        p.irq = true;
                    }
                }
                let insts = &gb.block.insts;
                let mut at = k & !1;
                for (i, inst) in insts.iter().enumerate() {
                    if let Op::Insn(a) = inst.op {
                        at = a;
                    }
                    let Op::Store { addr, width, .. } = inst.op else {
                        continue;
                    };
                    let stack = frame
                        .and_then(|fr| fr.places.get(&(k, i)))
                        .is_some_and(|pl| matches!(pl, frame::Place::Exact(..)));
                    // Through a borrowed parameter: a host local's
                    // (native/lift-lent-print).
                    let lent = lend
                        .through
                        .get(&f.entry)
                        .is_some_and(|t| t.contains_key(&(k, i)));
                    if !stack && !lent && may_release_irq(&c.ctx, insts, addr, width, at) {
                        p.irq = true;
                    }
                }
            }
            fns.insert(f.entry, p);
        }
    }
    let exact = |irq: bool| -> BTreeSet<u32> {
        let mut set: BTreeSet<u32> = fns
            .iter()
            .filter(|(_, p)| p.own || p.unknown || (irq && p.irq))
            .map(|(&k, _)| k)
            .collect();
        // A callee nothing is known of (not lifted) needs it too.
        loop {
            let more: Vec<u32> = fns
                .iter()
                .filter(|(k, p)| {
                    !set.contains(k) && p.to.iter().any(|t| set.contains(t) || !fns.contains_key(t))
                })
                .map(|(&k, _)| k)
                .collect();
            if more.is_empty() {
                return set;
            }
            set.extend(more);
        }
    };
    // What turns the IRQ rule on: the functions the IRQ wrappers reach
    // (passing sp on, by the edges above, the wrappers themselves too)
    // that need sp exactly themselves, each with why and the way from a
    // wrapper (native/lift-frame-exact-irq-reach; barred).
    let mut holders: BTreeMap<u32, (String, Vec<u32>)> = BTreeMap::new();
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut by: BTreeMap<u32, u32> = BTreeMap::new();
    let mut work: std::collections::VecDeque<u32> = psr.wrappers.iter().copied().collect();
    while let Some(k) = work.pop_front() {
        if !seen.insert(k) {
            continue;
        }
        let p = fns.get(&k);
        let why = match p {
            None => Some("not lifted".to_string()),
            Some(p) if p.own || p.unknown => Some(p.why.join("; ")),
            Some(_) => None,
        };
        if let Some(why) = why {
            let mut way = Vec::new();
            let mut c = k;
            while let Some(&q) = by.get(&c) {
                if way.contains(&q) || q == k {
                    break;
                }
                way.push(q);
                c = q;
            }
            holders.insert(k, (why, way));
        }
        if let Some(p) = p {
            for &t in &p.to {
                if !seen.contains(&t) {
                    by.entry(t).or_insert(k);
                    work.push_back(t);
                }
            }
        }
    }
    let mut irq = false;
    loop {
        let set = exact(irq);
        let now = psr.wrappers.iter().any(|w| set.contains(w));
        if now == irq {
            // Those that pass it on: all but the ones needing it for their
            // own frame alone.
            let set = fns
                .iter()
                .filter(|(_, p)| {
                    p.unknown
                        || (irq && p.irq)
                        || p.to.iter().any(|t| set.contains(t) || !fns.contains_key(t))
                })
                .map(|(&k, _)| k)
                .collect();
            return ExactSp { set, irq, holders };
        }
        irq = now;
    }
}

/// What [`exact_sp`] finds.
pub(super) struct ExactSp {
    /// The functions passing sp on to code needing the guest's exactly.
    pub(super) set: BTreeSet<u32>,
    /// Whether the IRQ rule is on: an IRQ wrapper needs it.
    pub(super) irq: bool,
    /// The functions the IRQ wrappers reach that need sp exactly
    /// themselves, turning the rule on: why, and the way from a wrapper
    /// (the caller first).
    pub(super) holders: BTreeMap<u32, (String, Vec<u32>)>,
}

/// What each function of every context takes of r4-r11 from its callers
/// ([`Summary::takes`]) where another context jumps into it
/// ([`Summary::foreign`]), calls it directly ([`Summary::callees`]: a
/// constant call into a RAM copy) or reaches it by a named indirect call
/// (`sites`, [`Passing::sites`]; unit `native/lift-takes-across-copies`):
/// [`Passing::foreign`].
pub(super) fn foreign_takes(
    codes: &[Code],
    sites: &BTreeMap<u32, BTreeSet<u32>>,
) -> BTreeMap<u32, u8> {
    let mut out = BTreeMap::new();
    for (i, c) in codes.iter().enumerate() {
        for s in c.sums.by_entry.values() {
            let named = s
                .indirect_sites
                .iter()
                .filter_map(|at| sites.get(at))
                .flatten()
                .chain(&s.callees)
                .filter(|&&k| c.sums.get(k).is_none());
            for &k in s.foreign.keys().chain(named) {
                let t = codes
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != i)
                    .find_map(|(_, o)| o.sums.get(k));
                if let Some(t) = t {
                    out.insert(k, t.takes);
                }
            }
        }
    }
    out
}

/// What each function of every context that another context jumps into
/// ([`Summary::foreign`]) may change of r4-r11 ([`Summary::changes`]),
/// and what the jumpers need each to give back ([`Summary::gives_foreign`]):
/// [`Passing::foreign_changes`] and [`Passing::foreign_gives`].
pub(super) fn foreign_gives(codes: &[Code]) -> (BTreeMap<u32, u16>, BTreeMap<u32, u8>) {
    let mut changes = BTreeMap::new();
    let mut gives: BTreeMap<u32, u8> = BTreeMap::new();
    for (i, c) in codes.iter().enumerate() {
        for s in c.sums.by_entry.values() {
            for &k in s.foreign.keys() {
                let t = codes
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != i)
                    .find_map(|(_, o)| o.sums.get(k));
                if let Some(t) = t {
                    changes.insert(k, t.changes);
                }
            }
            for (&k, &m) in &s.gives_foreign {
                *gives.entry(k).or_default() |= m;
            }
        }
    }
    (changes, gives)
}

/// Whether `s` jumps into, calls, or calls through a named site
/// ([`Passing::sites`]), one of `changed`: another context's functions
/// whose [`Passing::foreign`] changed.
pub(super) fn reaches_changed(
    s: &Summary,
    sites: &BTreeMap<u32, BTreeSet<u32>>,
    changed: &BTreeSet<u32>,
) -> bool {
    s.foreign
        .keys()
        .chain(&s.callees)
        .any(|k| changed.contains(k))
        || s.indirect_sites
            .iter()
            .filter_map(|at| sites.get(at))
            .flatten()
            .any(|k| changed.contains(k))
}

/// Whether a store may run the IRQ handlers in the native build: one that
/// may reach `IME` (written 0 to 1, it runs what is due:
/// [`runtime::hw::write_ime`]) or `HALTCNT` (a halt syncs). No other
/// store runs them (a DMA's runs through the program's memory, a sound
/// register's counts the timers, neither syncs). Where it may reach, as
/// the printer's `bank_sp` has it: a constant address, else Recovery's
/// value set (`FnPrinter::vsa_where`); unknown, it may.
fn may_release_irq(ctx: &Ctx, insts: &[Inst], addr: ValueId, width: Width, at: u32) -> bool {
    let (lo, hi) = match konst(insts, addr) {
        Some(a) => (a, a),
        None => match ctx.disc.rec.accesses.get(&at) {
            Some(x) if x.stack_only() => return false,
            Some(x) if !x.top => match x.hull {
                Some(h) => h,
                None => return false,
            },
            _ => return true,
        },
    };
    let n = match width {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    };
    let (lo, hi) = (lo & !(n - 1), (hi & !(n - 1)).saturating_add(n));
    // IME's halfword, and POSTFLG's with HALTCNT (a halfword store to
    // POSTFLG halts too).
    [(0x0400_0208, 0x0400_020A), (0x0400_0300, 0x0400_0302)]
        .iter()
        .any(|&(a, b)| lo < b && a < hi)
}

/// The registers of r4-r11 (bit `n - 4` for rN) `s` gives back in r0-r3
/// as they came ([`Summary::echoes`]) where a caller may read them: all,
/// for a function with no shape; for a shaped one, those in r0-r3 it
/// gives back (`shape`'s results). One no caller reads (agbcc's `pop
/// {r3}; mov r8, r3` after a `void` function) prints as nothing, so its
/// call needs no `Regs` to pass the caller's r8 in.
pub(super) fn echoed(s: &Summary, shape: Option<&Shape>) -> u8 {
    let read = shape.map_or(0xf, |c| c.results);
    s.echoes
        .iter()
        .filter(|(r, _)| read & 1 << **r != 0)
        .fold(0, |m, (_, &n)| m | 1 << (n - 4))
}

/// Each context's stack locals lent to callees ([`frame::lend`];
/// native/lift-lent-print). A function borrows nothing that is a
/// stand-in, a checked one, a four-register one (its registers come in an
/// array, which can't hold a host local), one a call reaches by its `x_`
/// entry (it takes r4-r11 or r12 from its callers, or gives r4-r11 back
/// as they came where a caller reads them, [`echoed`]), or one another context calls or jumps to by address (a
/// RAM copy's call, which this context's run doesn't see).
pub(super) fn code_lends(
    codes: &[Code],
    holes: &Holes,
    shaped: &BTreeMap<u32, Shape>,
    stack: &frame::StackParams,
) -> Vec<frame::lend::Lends> {
    codes
        .iter()
        .zip(borrow_skips(codes, holes, shaped))
        .map(|(c, skip)| {
            let l = frame::lend::of_code(&c.ctx, &c.funcs, &c.sums, shaped, &c.frames, stack, &skip);
            // `GBAA_LEND_DEBUG=1`: what this skip takes out of the run's own.
            if std::env::var_os("GBAA_LEND_DEBUG").is_some() {
                let none = BTreeSet::new();
                let all = frame::lend::of_code(&c.ctx, &c.funcs, &c.sums, shaped, &c.frames, stack, &none);
                for (k, m) in all.borrowed.iter().filter(|(k, _)| !l.borrowed.contains_key(k)) {
                    let s = c.sums.get(*k);
                    eprintln!(
                        "lend {k:#x}: borrows {m:#x} but skipped: standin {} checked {} shaped {} foreign {} passed {:#x} echoes {} ip {}",
                        holes.standins.contains_key(k),
                        holes.fn_check.contains_key(k),
                        shaped.contains_key(k),
                        foreign_of(codes).contains(k),
                        s.map_or(0, |s| s.passed()),
                        s.is_some_and(|s| echoed(s, shaped.get(k)) != 0),
                        s.is_some_and(|s| s.ip.is_some()),
                    );
                }
            }
            l
        })
        .collect()
}

/// The functions each context's run can't see every call of: those
/// another context calls or jumps to by address.
fn foreign_of(codes: &[Code]) -> BTreeSet<u32> {
    let mut foreign: BTreeSet<u32> = BTreeSet::new();
    for c in codes {
        let own: BTreeSet<u32> = c.funcs.iter().map(|f| f.entry).collect();
        for f in &c.funcs {
            for gb in f.blocks.values() {
                for x in exits(&c.ctx, gb) {
                    let t = match x.plan {
                        Plan::Call { target, .. } => Some(target),
                        Plan::Static(k) | Plan::Rekey(k) => Some(k),
                        Plan::Dynamic { target, .. } => target,
                        _ => None,
                    };
                    foreign.extend(t.filter(|t| !own.contains(t)));
                }
            }
        }
    }
    foreign
}

/// Stack parameters for these shapes, before promoting caller slots to locals.
pub(super) fn stack_params_of(
    c: &Code,
    skip: &BTreeSet<u32>,
    shaped: &BTreeMap<u32, Shape>,
    reach: &BTreeSet<u32>,
    lr_ret: &BTreeSet<u32>,
) -> frame::StackParams {
    // Its body in its plain entry, which takes them: r4-r11 and
    // lr as they came unused ([`FnPrinter::entries`]).
    frame::stack_params(c.ctx.rom, &c.frames, |k| {
        !skip.contains(&k)
            && !reach.contains(&k)
            && lr_ret.contains(&k)
            && shaped
                .get(&k)
                .is_some_and(|sh| unused_high(c.sums.get(k), sh.results))
    })
}

/// Per context, the functions that take nothing from their callers but
/// in registers by name ([`code_lends`]'s, and [`frame::stack_params`]'s):
/// a stand-in, a checked one, a four-register one, one a call reaches by
/// its `x_` entry, or one another context reaches ([`foreign_of`]).
pub(super) fn borrow_skips(
    codes: &[Code],
    holes: &Holes,
    shaped: &BTreeMap<u32, Shape>,
) -> Vec<BTreeSet<u32>> {
    let foreign = foreign_of(codes);
    codes
        .iter()
        .map(|c| {
            c.funcs
                .iter()
                .map(|f| f.entry)
                .filter(|k| {
                    // A call passing it r4-r11 or r12, or taking r4-r11
                    // back as they came where a caller reads them
                    // ([`echoed`]), goes by `x_` and its `Regs`
                    // ([`FnPrinter::call`]).
                    let by_regs = c.sums.get(*k).is_some_and(|s| {
                        s.passed() != 0 || echoed(s, shaped.get(k)) != 0 || s.ip.is_some()
                    });
                    holes.standins.contains_key(k)
                        || holes.fn_check.contains_key(k)
                        || !shaped.contains_key(k)
                        || foreign.contains(k)
                        || by_regs
                })
                .collect()
        })
        .collect()
}

/// Whether a function's r4-r11 as they came reach no use, and come back
/// in none of the `returned` registers' results ([`FnPrinter::entries`]).
pub(super) fn unused_high(sum: Option<&Summary>, returned: u8) -> bool {
    sum.is_some_and(|s| {
        s.takes == 0
            && s.echoes.keys().all(|&r| returned & 1 << r == 0)
            && s.entry_returns.keys().all(|&r| returned & 1 << r == 0)
    })
}

/// One context's functions, summaries and frames. `named`: the indirect
/// calls a holes file's `[[takes]]` names, where a stack address in a
/// register the callees take escapes.
pub(super) fn code<'a>(
    ctx: Ctx<'a>,
    funcs: Vec<Func>,
    named: &BTreeSet<u32>,
    passing: &Passing,
    maps: Option<&fields::Maps>,
) -> Code<'a> {
    // The proof depends only on the blocks. Passing and the indirect
    // callee sets change between summary runs, the blocks stay fixed.
    let proof = prove(&ctx, &funcs);
    let sums = summarize_proven(
        &ctx,
        &funcs,
        Assume::default(),
        &Sets::new(),
        passing,
        &proof,
    );
    // The C variables in each frame bound what an escaping address
    // reaches (readable/stack-slot-locals).
    let vars = frame::vars_of(&funcs, maps);
    let frames = frame::of_code(&ctx, &funcs, &sums, named, &vars);
    Code {
        ctx,
        funcs,
        sums,
        proof,
        frames,
    }
}

/// Where the exit `x` of a block, its exit inst `op`, may go on
/// ([`FnPrinter::jumps`]): a jump's targets, a call's return site.
pub(super) fn exit_targets(ctx: &Ctx, holes: &Holes, op: &Op, x: &ExitInfo) -> Vec<u32> {
    match x.plan {
        Plan::Static(k) | Plan::Rekey(k) => vec![k],
        Plan::Call { ret, .. } | Plan::CallVia { ret, .. } => vec![ret],
        Plan::Dynamic { ret: Some(r), .. } => vec![r],
        Plan::Dynamic { ret: None, .. } if matches!(op, Op::Exit(Exit::ExceptionReturn(_))) => {
            vec![]
        }
        Plan::Dynamic {
            ret: None, target, ..
        } => dyn_targets(ctx, holes, x.at, x.thumb, target)
            .unwrap_or_else(|_| target.into_iter().collect()),
        Plan::Swi { next } => vec![next],
        Plan::Undefined { .. } | Plan::Unwind => vec![],
    }
}

/// Every edge between `f`'s blocks its exits print ([`exit_targets`]), with
/// how it leaves the registers ([`narrow::starts`], [`aligned::starts`]):
/// after a direct call, less the r4-r11 its callee may give back changed
/// (`sums`, `f`'s context's: all of them for a callee it has no summary of).
pub(super) fn block_edges(
    ctx: &Ctx,
    holes: &Holes,
    sums: &Summaries,
    f: &Func,
) -> Vec<aligned::Edge> {
    use narrow::After;
    let mut edges = Vec::new();
    for (&k, gb) in &f.blocks {
        for x in exits(ctx, gb) {
            let after = match x.plan {
                Plan::Static(_) | Plan::Rekey(_) | Plan::Dynamic { ret: None, .. } => After::Jump,
                Plan::Call { .. } | Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => {
                    After::KeptCall
                }
                // A BIOS call keeps r4-r11 and sp as a call does (for the
                // constants' flow, nothing known after it).
                Plan::Swi { .. } => After::KeptCall,
                Plan::Undefined { .. } | Plan::Unwind => After::Unknown,
            };
            let clear = match x.plan {
                Plan::Call { target, .. } if holes.standins.contains_key(&target) => 0,
                Plan::Call { target, .. } => sums.get(target).map_or(0xff, |s| s.gives) as u16,
                _ => 0,
            } << 4;
            for to in exit_targets(ctx, holes, &gb.block.insts[x.index].op, &x) {
                if f.blocks.contains_key(&to) {
                    edges.push(aligned::Edge {
                        from: k,
                        exit: x.index,
                        to,
                        after,
                        clear,
                        bios: matches!(x.plan, Plan::Swi { .. }),
                    });
                }
            }
        }
    }
    edges
}

/// The blocks of `f` an unwind lands in ([`longjmp`]): a save's return
/// sites in its caller, a restore's targets. Registers no edge brings
/// reach them, so they start with no alignment known.
pub(super) fn unwind_lands(jumps: &longjmp::Jumps, f: &Func) -> BTreeSet<u32> {
    let mut out: BTreeSet<u32> = jumps.catches.get(&f.entry).cloned().unwrap_or_default();
    out.extend(
        jumps
            .resumes
            .values()
            .flatten()
            .filter(|k| f.blocks.contains_key(k)),
    );
    out
}

/// Each function's registers' known-zero bits at its entry, from its
/// callers' (native/lift-aligned-params): where every way into it is a
/// direct call in its own code context from a lifted function, what all
/// those calls agree on, as each caller knows its registers there
/// ([`aligned::starts`] from its own entry's). None for a function a
/// pointer may reach (`reach`, `FNS`'s), one another function jumps,
/// falls or returns into, one an unwind lands in, one a stand-in's text
/// names or replaces, one a stand-in's or a mod's cut's guest code
/// calls, or one another context calls. A fixed point from
/// all bits known 0, as the facts only fall; `--plant-aligned=KEY`'s
/// function is passed r0-r3 word-aligned whatever its callers pass.
pub(super) fn aligned_entries(
    codes: &[Code],
    holes: &Holes,
    reach: &BTreeSet<u32>,
    jumps: &longjmp::Jumps,
) -> BTreeMap<u32, aligned::Regs> {
    struct Fn_<'a> {
        ctx: usize,
        f: &'a Func,
        edges: Vec<aligned::Edge>,
        known: BTreeMap<u32, Vec<Option<u32>>>,
        lands: BTreeSet<u32>,
        /// Its direct calls: block, exit inst, callee.
        calls: Vec<(u32, usize, u32)>,
    }
    let mut fns: Vec<Fn_> = Vec::new();
    let mut ctx_of: BTreeMap<u32, usize> = BTreeMap::new();
    // Entered other than by a direct call of its own context's.
    let mut barred: BTreeSet<u32> = reach.clone();
    for (code, _) in holes.standins.values() {
        for c in codes {
            for f in &c.funcs {
                let k = f.entry;
                if code.contains(&format!("{k:08x}")) {
                    barred.insert(k);
                }
            }
        }
    }
    for (ci, c) in codes.iter().enumerate() {
        for f in &c.funcs {
            ctx_of.insert(f.entry, ci);
            // A stand-in's or a mod's cut's code isn't this guest code:
            // what it passes its callees is unknown.
            if holes.standins.contains_key(&f.entry) || holes.cuts.contains_key(&f.entry) {
                barred.insert(f.entry);
                for gb in f.blocks.values() {
                    for x in exits(&c.ctx, gb) {
                        if let Plan::Call { target, .. } = x.plan {
                            barred.insert(target);
                        }
                    }
                }
                continue;
            }
            let edges = block_edges(&c.ctx, holes, &c.sums, f);
            let nstarts = narrow::starts(
                f.entry,
                &edges
                    .iter()
                    .map(|e| narrow::Edge {
                        from: e.from,
                        exit: e.exit,
                        to: e.to,
                        after: if e.bios {
                            narrow::After::Unknown
                        } else {
                            e.after
                        },
                    })
                    .collect::<Vec<_>>(),
                |k| &f.blocks[&k].block.insts,
            );
            let none = BTreeMap::new();
            let known = f
                .blocks
                .iter()
                .map(|(&k, b)| {
                    (
                        k,
                        narrow::values(&b.block.insts, nstarts.get(&k).unwrap_or(&none)),
                    )
                })
                .collect();
            let mut calls = Vec::new();
            for (&k, gb) in &f.blocks {
                for x in exits(&c.ctx, gb) {
                    if let Plan::Call { target, .. } = x.plan {
                        calls.push((k, x.index, target));
                    }
                    for t in exit_targets(&c.ctx, holes, &gb.block.insts[x.index].op, &x) {
                        if !f.blocks.contains_key(&t) {
                            barred.insert(t);
                        }
                    }
                }
            }
            let lands = unwind_lands(jumps, f);
            fns.push(Fn_ {
                ctx: ci,
                f,
                edges,
                known,
                lands,
                calls,
            });
        }
    }
    for t in jumps
        .resumes
        .values()
        .chain(jumps.catches.values())
        .flatten()
    {
        barred.insert(*t);
    }
    // A callee another context calls.
    for fun in &fns {
        for &(_, _, t) in &fun.calls {
            if ctx_of.get(&t) != Some(&fun.ctx) {
                barred.insert(t);
            }
        }
    }
    let callees: BTreeSet<u32> = fns
        .iter()
        .flat_map(|f| f.calls.iter().map(|c| c.2))
        .collect();
    let mut top = [u32::MAX; 16];
    top[14] = 0;
    top[15] = 0;
    let mut entry: BTreeMap<u32, aligned::Regs> = callees
        .iter()
        .filter(|&&t| !barred.contains(&t) && ctx_of.contains_key(&t))
        .map(|&t| (t, top))
        .collect();
    let planted = |k: u32, r: aligned::Regs| match holes.plant_aligned {
        Some(p) if p == k => {
            let mut r = r;
            for z in &mut r[..4] {
                *z |= 3;
            }
            r
        }
        _ => r,
    };
    let index: BTreeMap<u32, usize> = fns
        .iter()
        .enumerate()
        .map(|(i, f)| (f.f.entry, i))
        .collect();
    // Each eligible callee's call sites' facts: caller, block, exit inst.
    let mut sites: BTreeMap<u32, BTreeMap<(usize, u32, usize), aligned::Regs>> = BTreeMap::new();
    let mut work: std::collections::VecDeque<usize> = (0..fns.len()).collect();
    let mut queued = vec![true; fns.len()];
    while let Some(i) = work.pop_front() {
        queued[i] = false;
        let fun = &fns[i];
        let at = planted(
            fun.f.entry,
            entry.get(&fun.f.entry).copied().unwrap_or(aligned::NONE),
        );
        let block = |k: u32| (&fun.f.blocks[&k].block.insts[..], &fun.known[&k][..]);
        let starts = aligned::starts(fun.f.entry, at, &fun.edges, &fun.lands, block);
        let mut changed = BTreeSet::new();
        for &(b, x, t) in &fun.calls {
            if !entry.contains_key(&t) {
                continue;
            }
            let (insts, known) = block(b);
            let r = aligned::regs_at(insts, known, starts.get(&b).unwrap_or(&aligned::NONE), x);
            let slot = sites.entry(t).or_default();
            if slot.insert((i, b, x), r) != Some(r) {
                changed.insert(t);
            }
        }
        for t in changed {
            let mut m = top;
            for r in sites[&t].values() {
                for (a, b) in m.iter_mut().zip(r) {
                    *a &= b;
                }
            }
            if entry.get(&t) != Some(&m) {
                entry.insert(t, m);
                if let Some(&j) = index.get(&t)
                    && !queued[j]
                {
                    queued[j] = true;
                    work.push_back(j);
                }
            }
        }
    }
    if let Some(p) = holes.plant_aligned {
        let r = planted(p, entry.get(&p).copied().unwrap_or(aligned::NONE));
        entry.insert(p, r);
    }
    entry.retain(|_, r| *r != aligned::NONE);
    entry
}

/// Every function's shape ([`shape::shapes`]), over all code contexts.
pub(super) fn shapes_of(
    codes: &[Code],
    all: &BTreeSet<u32>,
    holes: &Holes,
    reach: &BTreeSet<u32>,
    jumps: &longjmp::Jumps,
) -> Shapes {
    let mut nodes = BTreeMap::new();
    for (i, c) in codes.iter().enumerate() {
        let edges = |f: &Func| {
            let mut e = shape::edges(&c.ctx, f, all, |at, thumb, target| {
                dyn_targets(&c.ctx, holes, at, thumb, target).unwrap_or_default()
            });
            // A jump after a context restore in its block goes back into
            // the save's caller by unwinding (`longjmp`), which takes all
            // four from it: no function's return.
            e.by_value.retain(|at| {
                !f.blocks.values().any(|b| {
                    b.insns.iter().any(|(a, _)| a == at)
                        && b.insns.iter().any(|(a, _)| jumps.restores.contains_key(a))
                })
            });
            // A stand-in that only forwards to a lifted function is a
            // jump into it: its guest code never runs.
            if let Some(k) = holes
                .standins
                .get(&f.entry)
                .and_then(|(code, _)| shape::forwarded_to(code))
                .filter(|k| all.contains(k))
            {
                e = shape::Edges {
                    jumps: [k].into(),
                    ..shape::Edges::default()
                };
            }
            e
        };
        let proto = |k: u32| {
            let &(params, results) = holes.protos.get(&k)?;
            Some(match holes.plant_proto == Some(k) {
                true => (Shape { params, results: 0 }, true),
                false => (Shape { params, results }, holes.plant_protos.contains(&k)),
            })
        };
        nodes.extend(shape::nodes_of(
            i,
            &c.funcs,
            &c.sums,
            edges,
            |k| holes.standins.contains_key(&k),
            // A checked function with no stand-in of the holes file's is
            // replaced by its lift or a mod's cut (`synthetic`'s empty code).
            |k| {
                holes.fn_check.contains_key(&k)
                    && holes
                        .standins
                        .get(&k)
                        .is_some_and(|(code, _)| code.is_empty())
            },
            |k| reach.contains(&k),
            proto,
            &holes.proto_forms,
        ));
    }
    // A stand-in in its prototype's shape (native/lift-proto-overrides);
    // a checked one keeps the check's four-register wrapper.
    for (k, n) in nodes.iter_mut() {
        n.standin_shaped =
            n.standin && holes.standin_protos.contains(k) && !holes.fn_check.contains_key(k);
    }
    shape::shapes(&nodes)
}
