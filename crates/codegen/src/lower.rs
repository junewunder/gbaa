//! IR to Rust (why its exits are shaped as they are:
//! `docs/codegen-design.md`): one
//! Rust fn per guest function, `loop { match pc }` over its blocks, each
//! block's IR printed by [`crate::print`].
//!
//! The output names only what the generated crate's `prelude` brings in:
//! `M` (the machine), `Flow`, `rt` (the dispatch helpers), the `armv4t`
//! types and `prim`, and the `insn!` marker macro. So the same lowering
//! serves a ROM crate (`rt` is `runtime::dispatch`) and the SingleStepTests
//! crate (`rt` is its own). A ROM crate's prelude also has `call`, the
//! indirect call through its own table (`rt::call`).

use crate::cfg::Cfg;
use crate::func::{Clock, Config, Ctx, Idle, Insn};
use crate::func::{ExitInfo, Func, GBlock, Plan, exits};
use crate::locals::{Locals, Point};
use crate::plan::{self, Edge, How, Node, Out, Planned};
use crate::print::Printer;
use analysis::ir::{Exit, Op, Timing, ValueId};
use armv4t::cycles::Cost;
use armv4t::decode::Instr;
use proc_macro2::{Ident, Literal, TokenStream};
use quote::{format_ident, quote};
use std::collections::BTreeMap;

/// The name of the fn for the function whose entry is `key`.
pub fn fn_name(key: u32) -> Ident {
    format_ident!("f_{:08x}", key)
}

/// `0x0800_0124`.
pub fn hex(x: u32) -> TokenStream {
    let s = format!("0x{:04x}_{:04x}", x >> 16, x & 0xFFFF);
    s.parse().unwrap()
}

fn lit(x: u32) -> Literal {
    Literal::u32_unsuffixed(x)
}

/// The cost of one instruction: the interpreter's own.
pub fn cost(i: &Instr) -> Cost {
    armv4t::cycles::cost(i)
}

/// The memory region (top byte) of code at `addr`, as the runtime's wait
/// tables index it.
fn region(addr: u32) -> usize {
    let r = (addr >> 24) as usize;
    if r < 16 { r } else { 0 }
}

/// The expression for `c`'s cycles, run from `addr`: its base and, at run
/// time, its fetches' wait states.
fn cost_expr(c: Cost, addr: u32, thumb: bool) -> TokenStream {
    let base = lit(c.base);
    if c.seq == 0 && c.nonseq == 0 {
        return quote!(#base);
    }
    let (r, s, n) = (
        Literal::usize_unsuffixed(region(addr)),
        lit(c.seq),
        lit(c.nonseq),
    );
    quote!(#base + rt::fetch(m, #r, #thumb, #s, #n))
}

/// The cycles of `gb`'s instructions before exit `x` (and the `bx`
/// stub a call goes through), as `clock` counts them: in mGBA's model, the
/// base and the fetches' wait states at run time; else one constant.
fn exit_cost(clock: Clock, gb: &GBlock, x: &ExitInfo) -> TokenStream {
    let thumb = gb.block.thumb;
    let mut c = gb
        .insns
        .iter()
        .take(x.insns)
        .fold(Cost::default(), |a, (_, i)| a.plus(cost(i)));
    c.base = c.base.max(1);
    let stub = match x.plan {
        Plan::CallVia { cost, stub, .. } => Some((cost, stub)),
        _ => None,
    };
    match clock {
        Clock::Exact => {
            let n = cost_expr(c, gb.key, thumb);
            match stub {
                Some((cost, stub)) => {
                    let s = cost_expr(cost, stub, thumb);
                    quote!(#n + #s)
                }
                None => n,
            }
        }
        Clock::Static => {
            let mut w = runtime::waits::Waits::default();
            w.set_waitcnt(crate::func::STATIC_WAITCNT);
            let at = |c: Cost, a: u32| c.base + w.fetch(region(a), thumb, c.seq, c.nonseq);
            let n = lit(at(c, gb.key) + stub.map_or(0, |(c, s)| at(c, s)));
            quote!(#n)
        }
        Clock::Instant => {
            let n = lit(c.base + stub.map_or(0, |(c, _)| c.base));
            quote!(#n)
        }
        Clock::Native => quote!(0),
    }
}

/// The statements that leave the block through exit `x`, ending in `then`
/// (v1's `continue`, to the `match`) or `return`. `ram`: the block is an
/// overlay's, whose ticks count as RAM code's. `kept`: the exit calls a
/// function proven to keep r4-r11 and sp ([`crate::saves`]).
fn lower_exit(
    p: &Printer,
    gb: &GBlock,
    x: &ExitInfo,
    ram: bool,
    kept: bool,
    then: TokenStream,
) -> TokenStream {
    let n = exit_cost(p.clock(), gb, x);
    let body = exit_body(p, gb, x, ram, kept, then);
    quote! {
        let cycles: u32 = #n;
        #body
    }
}

/// [`lower_exit`]'s statements after the cycles are counted into `cycles`.
fn exit_body(
    p: &Printer,
    gb: &GBlock,
    x: &ExitInfo,
    ram: bool,
    kept: bool,
    then: TokenStream,
) -> TokenStream {
    let tick_fn = match (ram, p.clock()) {
        (true, Clock::Exact) => quote!(rt::tick_ram),
        (false, Clock::Exact) => quote!(rt::tick),
        (true, _) => quote!(rt::tick_ram_flat),
        (false, _) => quote!(rt::tick_flat),
    };
    // The flags whose writes liveness deleted, which an IRQ taken at the
    // tick could see (`docs/structured-codegen-design.md`, step 2).
    let yields: Vec<usize> = (0..x.index)
        .rev()
        .take_while(|&i| matches!(gb.block.insts[i].op, Op::YieldFlag(..)))
        .collect();
    let flags = p.yield_flags(&yields);
    let loc = p.locals();
    // An IRQ or halt is taken here, nested (`rt::yield_at`), and compiled
    // code goes on; the frame end or a fault unwinds.
    let y = loc.sync(Point::Yield);
    let (wb, reload) = (y.before, y.after);
    let take = quote! {
        #wb
        if let Some(k) = yield_at(m, pc) {
            return Flow::Jump(k);
        }
        #reload
    };
    // Around a call into guest code.
    let c = loc.sync(Point::Call);
    let (call_wb, call_reload) = (c.before, c.after);
    let ret_stale = loc.ret(Point::ReturnStale, quote!(pc));
    let ret = loc.ret(Point::Return, quote!(pc));
    let sp = loc.reg(13);
    // Native timing ticks nothing, but runs the clock on an idle loop's
    // back edge.
    let tick_call = match p.clock() {
        Clock::Native if x.idle == Idle::Edge => quote!(rt::idle_edge(m)),
        Clock::Native if x.idle == Idle::Exit => quote!(rt::idle_exit(m)),
        Clock::Native if x.idle == Idle::Spin => {
            let at = hex(x.at);
            quote!(rt::spin_edge(m, #at))
        }
        Clock::Native => quote!(rt::tick_native(m)),
        _ => quote!(#tick_fn(m, cycles)),
    };
    let tick = quote! {
        if #tick_call {
            #flags
            #take
        }
    };
    let (at, thumb) = (hex(x.at), gb.block.thumb);
    let Op::Exit(e) = gb.block.insts[x.index].op else {
        unreachable!()
    };
    let set = match (x.plan, e) {
        (Plan::Static(k), _) => {
            let k = hex(k);
            quote!(pc = #k;)
        }
        (Plan::Call { target, ret }, _) => {
            let (f, t, r) = (p.fn_ident(target), hex(target), hex(ret));
            // Back at its return site from a callee that keeps r4-r11 and
            // sp, they are as the locals hold them; anywhere else (an
            // unwind past it), every local reloads.
            let reload_kept = loc.reload_kept();
            let call_reload = if kept && loc.kept && !call_reload.is_empty() {
                quote! {
                    if pc == #r {
                        #reload_kept
                    } else {
                        #call_reload
                    }
                }
            } else {
                call_reload.clone()
            };
            return quote! {
                pc = #t;
                #tick
                #call_wb
                let sp0 = #sp;
                let Flow::Jump(a) = #f(m, #t);
                // Came back elsewhere: run it to the return site here.
                pc = settle(m, a, #r, sp0);
                // The callee's tick may have asked to yield; `tick`
                // doesn't say so twice.
                if rt::yielding(m) {
                    #ret_stale;
                }
                #call_reload
                #then
            };
        }
        (
            Plan::CallVia {
                stub, reg: r, ret, ..
            },
            _,
        ) => {
            let (s, t) = (hex(stub & !1), loc.reg(r.index()));
            let (st, r) = (stub & 1 != 0, hex(ret));
            return quote! {
                // The stub's `bx`, then a call to wherever it goes.
                let t = #t;
                pc = rt::exit(m, #s, #st, Exit::Exchange(t));
                #tick
                #call_wb
                let sp0 = #sp;
                let Flow::Jump(a) = call(m, pc);
                pc = settle(m, a, #r, sp0);
                if rt::yielding(m) {
                    #ret_stale;
                }
                #call_reload
                #then
            };
        }
        (Plan::Rekey(k), _) => {
            let k = hex(k);
            quote!(pc = rt::rekey(m, #k);)
        }
        (Plan::Swi { .. }, Exit::Swi { comment, .. }) => {
            let c = hex(comment);
            quote! {
                #call_wb
                pc = rt::swi(m, #at, #thumb, #c);
                #call_reload
            }
        }
        (_, Exit::Jump(t)) => {
            let t = p.arg(t);
            quote!(pc = rt::exit(m, #at, #thumb, Exit::Jump(#t));)
        }
        (_, Exit::JumpExchange(t)) => {
            let t = p.arg(t);
            quote!(pc = rt::exit(m, #at, #thumb, Exit::Exchange(#t));)
        }
        // These two switch modes (the banks, the CPSR from the SPSR).
        (_, Exit::ExceptionReturn(t)) => {
            let t = p.arg(t);
            quote! {
                #call_wb
                pc = rt::exit(m, #at, #thumb, Exit::ExceptionReturn(#t));
                #call_reload
            }
        }
        (_, Exit::Undefined) => quote! {
            #call_wb
            pc = rt::exit(m, #at, #thumb, Exit::Undefined);
            #call_reload
        },
        (p, e) => unreachable!("{p:?} for {e:?}"),
    };
    if let Plan::Swi { .. } = x.plan {
        // A wait (`Halt`, `IntrWait`) halts, an unimplemented call faults:
        // either way the dispatcher has to take over.
        return quote! {
            #set
            if #tick_call || rt::yielding(m) {
                #take
            }
            #then
        };
    }
    if let Plan::Dynamic {
        local: false,
        ret: Some(ret),
        ..
    } = x.plan
    {
        // An unresolved indirect call: run it to the return site here,
        // through the dispatcher.
        let r = hex(ret);
        return quote! {
            let sp0 = #sp;
            #set
            #tick
            #call_wb
            pc = settle(m, pc, #r, sp0);
            if rt::yielding(m) {
                #ret_stale;
            }
            #call_reload
            #then
        };
    }
    if let Plan::Dynamic { local: false, .. } = x.plan {
        // A return, or a jump the dispatcher finds: an IRQ at its tick
        // is still taken here, so the caller doesn't unwind.
        return quote! {
            #set
            #tick
            #ret;
        };
    }
    quote! {
        #set
        #tick
        #then
    }
}

/// The `insn!` text of `i` at `a`: its assembly, with a Thumb `bl` whose
/// halves are both in the block printed whole at the first half.
fn asm_text(instrs: &BTreeMap<u32, &Instr>, a: u32, i: &Instr, thumb: bool) -> String {
    use armv4t::text::Bl;
    let half = |at: u32| instrs.get(&at).copied().copied();
    match (*i, half(a.wrapping_sub(2)), half(a.wrapping_add(2))) {
        (Instr::ThumbBlHi { offset: hi }, _, Some(Instr::ThumbBlLo { offset: lo })) => {
            Bl(a.wrapping_add(4).wrapping_add_signed(hi).wrapping_add(lo)).to_string()
        }
        (Instr::ThumbBlLo { .. }, Some(Instr::ThumbBlHi { .. }), _) => "(bl, second half)".into(),
        (i, ..) => i.text(thumb).to_string(),
    }
}

/// Where each stall of `gb` is printed (the pc and whether it follows a
/// load), by inst: run from ROM, a memory instruction or multiply ends with
/// `rt::stall` (mGBA's prefetch stall, `runtime::waits`), as in the
/// interpreter: this one's, until the next instruction starts or the block
/// exits. The printer moves nothing past one.
fn stalls_of(gb: &GBlock, instrs: &BTreeMap<u32, &Instr>, ram: bool) -> Vec<Option<(u32, bool)>> {
    let rom = !ram && region(gb.key) >= 8;
    let size = if gb.block.thumb { 2 } else { 4 };
    let insts = &gb.block.insts;
    let mut stalls = vec![None; insts.len()];
    let mut stall = None;
    for (i, inst) in insts.iter().enumerate() {
        if matches!(inst.op, Op::Insn(_) | Op::Exit(_)) {
            stalls[i] = stall.take();
        }
        if let Op::Insn(a) = inst.op
            && rom
            && let Some(load) = instrs.get(&a).and_then(|i| armv4t::cycles::stalls(i))
        {
            stall = Some((a.wrapping_add(2 * size), load));
        }
    }
    stalls
}

/// One block as a `match` arm's body. `ram`: it is an overlay's.
/// `cfg`: its function's ([`Ctx::cfg`]).
pub fn lower_block(ctx: &Ctx, cfg: &Config, gb: &GBlock, ram: bool, loc: &Locals) -> TokenStream {
    lower_block_then(ctx, cfg, gb, ram, loc, &mut |_| quote!(continue;))
}

/// What follows exit `j` of a block.
type Then<'t> = dyn FnMut(usize) -> TokenStream + 't;

/// One block, each exit that goes on in the function ending in `then` of
/// its number (in order) where v1's ends in `continue`.
fn lower_block_then(
    ctx: &Ctx,
    cfg: &Config,
    gb: &GBlock,
    ram: bool,
    loc: &Locals,
    then: &mut Then,
) -> TokenStream {
    let xs: BTreeMap<usize, ExitInfo> = exits(ctx, gb).into_iter().map(|x| (x.index, x)).collect();
    let instrs: BTreeMap<u32, &Instr> = gb.insns.iter().map(|(a, i)| (*a, i)).collect();
    let mut out = TokenStream::new();
    let r = region(gb.key);
    let insts = &gb.block.insts;
    let stalls = stalls_of(gb, &instrs, ram);
    let p = Printer::new(
        insts,
        &stalls.iter().map(Option::is_some).collect::<Vec<_>>(),
        loc,
    )
    .named(ctx.names)
    .clocked(cfg.clock);
    // A run of effects under one guard shares its `if`, until a statement
    // under another guard (or none) or an exit.
    let mut run: Option<(ValueId, TokenStream)> = None;
    let flush = |run: &mut Option<(ValueId, TokenStream)>, out: &mut TokenStream| {
        // (A run may be only the empty heads of a flag-write run whose
        // last write comes after a tuple.)
        if let Some((g, body)) = run.take()
            && !body.is_empty()
        {
            let g = p.guard(g);
            out.extend(quote!(if #g { #body }));
        }
    };
    let thumb = gb.block.thumb;
    let mut at = gb.key & !1;
    let order: BTreeMap<usize, usize> = xs.keys().enumerate().map(|(j, &i)| (i, j)).collect();
    for (i, inst) in insts.iter().enumerate() {
        let mut before = TokenStream::new();
        if let Some((pc, load)) = stalls[i]
            && cfg.clock == Clock::Exact
        {
            let (r, pc) = (Literal::usize_unsuffixed(r), hex(pc));
            before.extend(quote!(rt::stall(m, #r, #pc, #load);));
        }
        before.extend(p.tuple_before(i));
        let stmt = match &inst.op {
            Op::Insn(a) => {
                at = *a;
                let i = instrs.get(a);
                match cfg.insn {
                    // A `bl`'s second half is in its first's line.
                    Insn::Comment => match i {
                        Some(Instr::ThumbBlLo { .. })
                            if matches!(
                                instrs.get(&a.wrapping_sub(2)),
                                Some(Instr::ThumbBlHi { .. })
                            ) =>
                        {
                            TokenStream::new()
                        }
                        _ => {
                            let s = i.map_or(String::new(), |i| asm_text(&instrs, *a, i, thumb));
                            let pc = format!("0x{:04x}_{:04x}", a >> 16, a & 0xFFFF);
                            crate::emit::note(format!("{pc} {s}").trim_end())
                        }
                    },
                    insn => {
                        let s = match i {
                            Some(i) if insn == Insn::Asm => asm_text(&instrs, *a, i, thumb),
                            Some(i) => format!("{i:?}"),
                            None => String::new(),
                        };
                        let a = hex(*a);
                        quote!(insn!(#a, #s);)
                    }
                }
            }
            // Without mGBA's model a block's cost is its constant alone.
            Op::Timing(_) if cfg.clock != Clock::Exact => TokenStream::new(),
            Op::Timing(t) => {
                let r = Literal::usize_unsuffixed(r);
                match *t {
                    Timing::Skipped => {
                        let c = cost(instrs[&at]);
                        let (base, s, n) = (lit(c.base), lit(c.seq), lit(c.nonseq));
                        quote!(rt::skipped(m, #r, #thumb, #base, #s, #n);)
                    }
                    Timing::Multiply(v) => {
                        let (signed, extra) = armv4t::cycles::mul_form(instrs[&at]).unwrap();
                        let (v, extra) = (p.arg(v), lit(extra));
                        quote!(rt::multiply(m, #v, #signed, #extra);)
                    }
                    Timing::Block(n) => {
                        let n = lit(n);
                        quote!(rt::block(m, #n);)
                    }
                }
            }
            Op::Exit(_) => {
                let x = &xs[&i];
                let kept =
                    matches!(x.plan, Plan::Call { target, .. } if ctx.kept.contains(&target));
                lower_exit(&p, gb, x, ram, kept, then(order[&i]))
            }
            _ => match p.value(i) {
                Some(s) => s,
                None => p.effect(i),
            },
        };
        let guard = match inst.op {
            Op::Exit(_) | Op::SetReg(..) | Op::SetUserReg(..) | Op::SetFlag(..) => inst.guard,
            Op::SetCpsr { .. } | Op::SetSpsr { .. } | Op::Store { .. } | Op::Timing(_) => {
                inst.guard
            }
            _ => None,
        };
        if !before.is_empty() || !stmt.is_empty() && run.as_ref().map(|r| r.0) != guard {
            flush(&mut run, &mut out);
        }
        out.extend(before);
        match guard {
            Some(g) => run
                .get_or_insert_with(|| (g, TokenStream::new()))
                .1
                .extend(stmt),
            None => out.extend(stmt),
        }
        if matches!(inst.op, Op::Exit(_)) {
            flush(&mut run, &mut out);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A whole function, named for its entry.
pub fn lower_func(ctx: &Ctx, f: &Func) -> TokenStream {
    lower_func_named(ctx, f, &fn_name(f.entry))
}

/// A whole function, named `name`: structured if it has a plan
/// ([`structured`]), else v1's `loop { match pc }`.
pub fn lower_func_named(ctx: &Ctx, f: &Func, name: &Ident) -> TokenStream {
    lower_func_checked(ctx, f, name).0
}

/// [`lower_func_named`], and why its registers aren't in locals if
/// [`crate::locals::check`] failed it: then it is printed with them in
/// `Machine`.
pub fn lower_func_checked(ctx: &Ctx, f: &Func, name: &Ident) -> (TokenStream, Option<String>) {
    let plan = structured(ctx, f);
    let cfg = ctx.cfg;
    let print = |loc: &Locals| match &plan {
        Some((g, p)) => lower_structured(ctx, &cfg, f, g, p, name, loc),
        None => lower_v1(ctx, &cfg, f, name, loc),
    };
    let loc = Locals::of(&cfg, f);
    let t = print(&loc);
    if !cfg.locals {
        return (t, None);
    }
    let why = match syn::parse2::<syn::ItemFn>(t.clone()) {
        Ok(item) => crate::locals::check(&loc, &item, ctx.names, &ctx.kept).err(),
        Err(e) => Some(format!("doesn't parse: {e}")),
    };
    match why {
        None => (t, None),
        Some(w) => (print(&Locals::OFF), Some(w)),
    }
}

/// The deepest a structured function's printed Rust may nest
/// ([`plan::Depth::indent`]); a deeper one stays v1.
pub const MAX_INDENT: usize = 64;

/// Why a function is printed in v1 form rather than structured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum V1 {
    /// Structuring is off ([`crate::func::Config::structured`]).
    Off,
    /// It runs from IWRAM: an overlay, whose blocks keep their guards.
    Overlay,
    /// It has no plan, or the plan failed the structure check.
    NoPlan,
    /// A block its edges don't reach from the entry.
    Unreachable,
    /// A block whose last exit is conditional or isn't its last inst.
    LastExit,
    /// Nested deeper than [`MAX_INDENT`].
    Deep,
    /// No exit leaves it ([`never_returns`]): a main loop. A rollback's
    /// restore ends netplay's guest stacks, and a structured function
    /// resumed past its entry runs block-timed until it returns, so one
    /// that never returns would stay out of compiled code for good; v1's
    /// keys resume it compiled.
    NeverReturns,
}

/// The plan `f` is printed from, if it is printed structured
/// (`docs/structured-codegen-design.md`, step 8): a ROM function whose
/// plan passed the structure check, every block reached from the entry,
/// each block ending in its one unconditional exit (which the plan's
/// fall-throughs rely on), nested at most [`MAX_INDENT`] deep.
pub fn structured(ctx: &Ctx, f: &Func) -> Option<(Cfg, Planned)> {
    plan_or_why(ctx, f).ok()
}

/// [`structured`], or why not.
pub fn plan_or_why(ctx: &Ctx, f: &Func) -> Result<(Cfg, Planned), V1> {
    if !ctx.cfg.structured {
        return Err(V1::Off);
    }
    if f.overlay.is_some() || ctx.base != analysis::program::ROM_BASE {
        return Err(V1::Overlay);
    }
    let last_exit = |gb: &GBlock| {
        let insts = &gb.block.insts;
        matches!(insts.last(), Some(i) if matches!(i.op, Op::Exit(_)) && i.guard.is_none())
    };
    if !f.blocks.values().all(last_exit) {
        return Err(V1::LastExit);
    }
    let (g, p) = plan::of(ctx, f);
    let p = p.map_err(|_| V1::NoPlan)?;
    if !g.unreachable.is_empty() {
        return Err(V1::Unreachable);
    }
    if p.depth().indent > MAX_INDENT {
        return Err(V1::Deep);
    }
    if never_returns(ctx, f) {
        return Err(V1::NeverReturns);
    }
    Ok((g, p))
}

/// Whether every exit of `f` goes on inside it: to one of its blocks, a
/// call (which comes back to its return site, or never does) or a `swi`
/// back to one. Such a function
/// (a game's main loop) is only ever left by an IRQ or the frame's end.
pub fn never_returns(ctx: &Ctx, f: &Func) -> bool {
    let mine = |k: u32| f.blocks.contains_key(&k);
    f.blocks.values().flat_map(|gb| exits(ctx, gb)).all(|x| {
        let table = ctx.table_targets(x.at, x.thumb);
        match x.plan {
            Plan::Static(k) | Plan::Rekey(k) => mine(k),
            // A call comes back to its return site or not at all (its
            // callee never returns, so the site isn't code).
            Plan::Call { .. } | Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => true,
            Plan::Dynamic {
                ret: None, target, ..
            } => match (target, table) {
                (_, Some(ts)) => !ts.is_empty() && ts.into_iter().all(mine),
                (Some(t), None) => mine(t),
                (None, None) => false,
            },
            Plan::Swi { next } => mine(next),
            Plan::Undefined { .. } | Plan::Unwind => false,
        }
    })
}

/// A function printed from its plan: `loop`s, labeled blocks, `if`s and
/// `match`es over its blocks, each block's code v1's but for what follows
/// each edge's tick (`pc = K; continue` becomes a `break`, a `continue`, a
/// fall-through or the target's code). It is only ever called at its
/// entry; a key it doesn't take is returned to the dispatcher, as v1's `_`
/// arm does.
fn lower_structured(
    ctx: &Ctx,
    cfg: &Config,
    f: &Func,
    g: &Cfg,
    p: &Planned,
    name: &Ident,
    loc: &Locals,
) -> TokenStream {
    let s = Structured {
        ctx,
        cfg,
        f,
        g,
        loc,
    };
    let body = s.seq(&p.tree);
    let load = loc.load();
    quote! {
        pub fn #name(m: &mut M, mut pc: u32) -> Flow {
            #load
            #body
        }
    }
}

struct Structured<'a> {
    ctx: &'a Ctx<'a>,
    cfg: &'a Config,
    f: &'a Func,
    g: &'a Cfg,
    loc: &'a Locals,
}

fn label(kind: &str, node: usize) -> syn::Lifetime {
    syn::Lifetime::new(&format!("'{kind}{node}"), proc_macro2::Span::call_site())
}

impl Structured<'_> {
    fn seq(&self, seq: &[Node]) -> TokenStream {
        seq.iter().map(|n| self.node(n)).collect()
    }

    /// A block's code, each exit going on as its planned edges say.
    /// `region`: the label of the region it is in.
    fn block(&self, node: usize, exits: &[Out], region: Option<&syn::Lifetime>) -> TokenStream {
        let gb = &self.f.blocks[&self.g.keys[node]];
        let mut used = vec![false; exits.len()];
        let (ctx, cfg, loc) = (self.ctx, self.cfg, self.loc);
        let code = lower_block_then(ctx, cfg, gb, false, loc, &mut |j| {
            used[j] = true;
            let out = &exits[j];
            self.edges(&out.edges, out.fallback, region)
        });
        // An exit whose code returns (a return, a jump the dispatcher
        // finds) has no edges in the plan.
        for (j, u) in used.iter().enumerate() {
            assert!(
                *u || exits[j].edges.is_empty(),
                "{:#x}: exit {j} of block {:#x} drops its edges",
                self.f.entry,
                gb.key
            );
        }
        code
    }

    fn node(&self, n: &Node) -> TokenStream {
        match n {
            Node::Block { node, exits } => self.block(*node, exits, None),
            Node::Loop { label: n, body } => {
                let (l, body) = (label("l", *n), self.seq(body));
                quote!(#l: loop { #body })
            }
            Node::Labeled { label: l, body } => {
                let (l, body) = (label("b", *l), self.seq(body));
                quote!(#l: { #body })
            }
            // v1's `loop { match pc }` over the region's blocks, entered
            // at the key the edge into it set; leaving it, `match pc`
            // picks the edge on.
            Node::Region {
                label: l,
                blocks,
                exits,
                ..
            } => {
                let l = label("r", *l);
                let arms = blocks.iter().map(|b| {
                    let Node::Block { node, exits } = b else {
                        unreachable!("a region holds blocks")
                    };
                    let (k, body) = (hex(self.g.keys[*node]), self.block(*node, exits, Some(&l)));
                    quote!(#k => { #body })
                });
                let out = self.edges(exits, true, None);
                let ret = self.loc.ret(Point::Return, quote!(pc));
                quote! {
                    #l: loop {
                        match pc {
                            #(#arms)*
                            _ => #ret,
                        }
                    }
                    #out
                }
            }
        }
    }

    /// What follows an exit's tick, with `pc` its key: its one edge, or
    /// `match pc` over its edges and, with `fallback`, the dispatcher.
    fn edges(&self, edges: &[Edge], fallback: bool, region: Option<&syn::Lifetime>) -> TokenStream {
        let ret = self.loc.ret(Point::Return, quote!(pc));
        match edges {
            [] => quote!(#ret;),
            [e] if !fallback => self.edge(e, region),
            _ => {
                let arms = edges.iter().map(|e| {
                    let (k, body) = (hex(self.g.keys[e.to]), self.edge(e, region));
                    quote!(#k => { #body })
                });
                quote! {
                    match pc {
                        #(#arms)*
                        _ => #ret,
                    }
                }
            }
        }
    }

    fn edge(&self, e: &Edge, region: Option<&syn::Lifetime>) -> TokenStream {
        match &e.how {
            How::Break(l) => {
                let l = label("b", *l);
                quote!(break #l;)
            }
            How::Continue(l) => {
                let l = label("l", *l);
                quote!(continue #l;)
            }
            How::Next => TokenStream::new(),
            How::Inline(seq) => self.seq(seq),
            How::Goto => {
                let l = region.expect("a goto inside a region");
                quote!(continue #l;)
            }
            How::Leave => {
                let l = region.expect("a leave inside a region");
                quote!(break #l;)
            }
        }
    }
}

/// A whole function as v1's `loop { match pc }` over its blocks.
pub fn lower_v1(ctx: &Ctx, cfg: &Config, f: &Func, name: &Ident, loc: &Locals) -> TokenStream {
    let ret = loc.ret(Point::Return, quote!(pc));
    let arms = f.blocks.values().map(|gb| {
        let k = hex(gb.key);
        let ram = f.overlay.is_some();
        let body = lower_block_then(ctx, cfg, gb, ram, loc, &mut |_| quote!(continue;));
        // An overlay block runs only while IWRAM holds the bytes it was
        // compiled from; a store (its function's own, even) may change
        // them between blocks. Only that block goes to the fallback,
        // unless IWRAM holds one of its variants'.
        let Some(o) = f.block_overlay(gb.key) else {
            return quote!(#k => { #body });
        };
        let variants = f.variants.get(&gb.key).into_iter().flatten();
        let versions = std::iter::once(body)
            .chain(variants.map(|v| lower_block(ctx, cfg, &v.block, true, loc)));
        let versions = versions.enumerate().map(|(i, body)| {
            let o = Literal::usize_unsuffixed(o as usize + i);
            quote! {
                if rt::overlay_valid(m, #o) {
                    #body
                }
            }
        });
        quote!(#k => {
            #(#versions)*
            #ret;
        })
    });
    let load = loc.load();
    quote! {
        pub fn #name(m: &mut M, mut pc: u32) -> Flow {
            #load
            loop {
                match pc {
                    #(#arms)*
                    _ => #ret,
                }
            }
        }
    }
}
