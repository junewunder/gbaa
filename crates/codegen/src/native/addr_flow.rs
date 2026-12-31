//! The function-address flow's inputs and results ([`fnref`] follows it):
//! what each function hands it (`fn_ins`), the run (`fn_flow`), dense IDs
//! and the indirect calls' callee sets.

use super::*;

/// One code context, for [`fn_flow`]: its functions and their frames, and
/// where its bytes are in ROM (an IWRAM copy's source).
pub(super) struct FlowIn<'a> {
    pub(super) ctx: &'a Ctx<'a>,
    pub(super) src: u32,
    pub(super) funcs: &'a [Func],
    pub(super) frames: &'a BTreeMap<u32, Frame>,
    /// The summaries the frames were made from: a direct call to one that
    /// may take r4-r11 passes every register ([`fnref::Out::takes`]).
    pub(super) sums: &'a Summaries,
}

/// [`fnref::follow`] over every context's functions: the flow, every
/// function word in ROM outside code (its key, and whether a literal pool
/// read it), and the addresses of the calls printed through `call_fn`.
#[allow(clippy::type_complexity)]
pub(super) fn fn_flow(
    rom: &[u8],
    disc: &Discovery,
    overlays: &[discovery::Overlay],
    ins: &[fnref::FnIn],
    pools: &BTreeSet<u32>,
    all: &BTreeSet<u32>,
    known: fnref::Program,
) -> (fnref::Flow, BTreeMap<u32, (u32, bool)>, BTreeSet<u32>) {
    // Every function word in ROM that isn't an instruction (of the ROM's
    // code, or an IWRAM copy's), and the functions an unaligned one holds
    // ([`frame::pointers`]).
    let in_code = |d: &Discovery, a: u32| {
        d.code
            .range(a.saturating_sub(3)..a + 4)
            .any(|(&k, c)| k + c.size > a)
    };
    let (mut words, mut scripted) = (BTreeMap::new(), BTreeSet::new());
    for (o, v) in frame::pointers(all, rom) {
        let w = 0x0800_0000 + o as u32;
        if in_code(disc, w) {
            continue;
        }
        let copied = overlays
            .iter()
            .any(|o| (o.src..o.src + o.len).contains(&w) && in_code(&o.disc, o.dst + (w - o.src)));
        if copied {
            continue;
        }
        // The run follows whole words. What reads an unaligned pointer
        // makes a value it doesn't know, so its function has unseen
        // callers.
        if w.is_multiple_of(4) {
            words.insert(w, (v, pools.contains(&w)));
        } else {
            scripted.insert(v);
        }
    }
    // The start's copies of ROM data (not code) to RAM.
    let copies: Vec<(u32, u32, u32)> = disc
        .copies
        .iter()
        .copied()
        .filter(|(src, _, _)| !overlays.iter().any(|o| o.src == *src))
        .collect();
    let known = fnref::Program {
        scripted: &scripted,
        ..known
    };
    let flow = pass_cache::flow(rom, all, disc, ins, &copies, known);
    (flow, words, scripted)
}

/// Function pointers as dense IDs (unit `native/fnref-dense`;
/// `docs/native-port-design.md`, section 4; `gbaa-lift --fn-ids dense`):
/// the plan, made whatever the build's IDs, so the metric says what a
/// dense build leaves.
///
/// A function is dense when the flow settled and proved every address of
/// it the run read: each ROM word holding its key that a load read, and
/// each constant the code makes of it ([`fnref::Flow::proven`]; one not
/// proven may meet a dense one in a compare, so the function keeps its
/// key everywhere). A word the run never read holds no value the program
/// uses (the closed world, [`fnref`]): it neither stops its function
/// being dense nor is rewritten, so it stays a key. Not dense either are a
/// function an unaligned word holds (a script's reader puts its key
/// together from bytes, which the run doesn't see) and one whose key a
/// stand-in's text names (hand-written code may make it). IDs
/// are from 1 in key order; a function that isn't dense keeps its key,
/// which `call_fn` still finds (`FNS`), so the two kinds never meet in a
/// compare (an ID is under 2^16, a key at least `0x0200_0000`).
#[derive(Debug, Default)]
pub(super) struct Dense {
    /// By key, the ID of each dense function.
    pub(super) ids: BTreeMap<u32, u32>,
    /// The ROM words that hold one: by address, the ID.
    pub(super) words: BTreeMap<u32, u32>,
    /// The constants printed as one: by block and inst (a placed pool
    /// load's, and a code constant's, [`fnref::Origin::Code`]).
    pub(super) at: BTreeMap<(u32, u32), u32>,
    /// The function words in ROM and code constants a dense build leaves
    /// as keys (metric `fn_keys_left`).
    pub(super) left: u64,
}

pub(super) fn dense_ids(
    flow: &fnref::Flow,
    words: &BTreeMap<u32, (u32, bool)>,
    scripted: &BTreeSet<u32>,
    ins: &[fnref::FnIn],
    rom: &[u8],
    holes: &Holes,
) -> Dense {
    let word = |a: u32| -> Option<u32> {
        let o = a.checked_sub(0x0800_0000)? as usize;
        Some(u32::from_le_bytes(rom.get(o..o + 4)?.try_into().ok()?))
    };
    // Each function's word origins the run read (a pool's in code
    // included), and its code constants.
    let mut read: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &w in &flow.read {
        if let Some(k) = word(w) {
            read.entry(k).or_default().push(w);
        }
    }
    let usable = !flow.unsettled && flow.off.is_empty() && holes.copies <= 1;
    let named = |k: u32| {
        holes
            .standins
            .values()
            .any(|(code, _)| code.contains(&format!("{k:#010x}")))
    };
    let mut keys: BTreeSet<u32> = read.keys().copied().collect();
    keys.extend(flow.consts.values());
    let dense: Vec<u32> = keys
        .into_iter()
        .filter(|&k| usable && !named(k) && !scripted.contains(&k))
        .filter(|&k| {
            read.get(&k)
                .is_none_or(|ws| ws.iter().all(|&w| flow.proven(w)))
        })
        .filter(|&k| {
            flow.consts
                .iter()
                .filter(|(_, c)| **c == k)
                .all(|(o, _)| !flow.holes.contains_key(o))
        })
        .collect();
    let mut d = Dense {
        ids: dense
            .iter()
            .enumerate()
            .map(|(i, &k)| (k, i as u32 + 1))
            .collect(),
        ..Dense::default()
    };
    for (k, ws) in &read {
        if let Some(&id) = d.ids.get(k) {
            d.words.extend(ws.iter().map(|&w| (w, id)));
        }
    }
    for f in ins {
        for (&b, fb) in &f.blocks {
            for (&i, w) in &fb.pools {
                if let Some(&id) = d.words.get(w) {
                    d.at.insert((b, i as u32), id);
                }
            }
        }
    }
    for (o, k) in &flow.consts {
        if let (fnref::Origin::Code(b, i), Some(&id)) = (o, d.ids.get(k)) {
            d.at.insert((*b, *i), id);
        }
    }
    let words_left = words.keys().filter(|w| !d.words.contains_key(w)).count();
    let consts_left = flow
        .consts
        .values()
        .filter(|k| !d.ids.contains_key(k))
        .count();
    d.left = (words_left + consts_left) as u64;
    d
}

/// Every context's functions as the flows take them ([`fnref::FnIn`]),
/// the ROM words literal pools read that hold a function's key, and the
/// addresses of the calls printed through `call_fn`. `named`: the
/// indirect calls a holes file's `[[takes]]` names, which pass every
/// register. `standins`: the functions a holes file replaces, whose
/// hand-written code returns what it will ([`fnref::FnIn::leaves`]).
#[allow(clippy::type_complexity)]
pub(super) fn fn_ins<'a>(
    codes: &[FlowIn<'a>],
    all: &BTreeSet<u32>,
    named: &BTreeSet<u32>,
    standins: &BTreeSet<u32>,
) -> (Vec<fnref::FnIn<'a>>, BTreeSet<u32>, BTreeSet<u32>) {
    let mut ins = Vec::new();
    let mut pools = BTreeSet::new();
    let mut call_fn = BTreeSet::new();
    for c in codes {
        let src = c.src;
        // The functions whose summary doesn't say what they leave: one
        // whose run stopped at a hole (a write past it is unseen), and
        // whatever calls or jumps into such a one, as the shapes have it
        // ([`shape::shapes`]).
        let mut blind: BTreeSet<u32> = c
            .funcs
            .iter()
            .map(|f| f.entry)
            .filter(|k| c.sums.get(*k).is_none_or(|s| s.stopped))
            .collect();
        loop {
            let more: Vec<u32> = c
                .funcs
                .iter()
                .map(|f| f.entry)
                .filter(|k| !blind.contains(k))
                .filter(|k| {
                    c.sums.get(*k).is_some_and(|s| {
                        s.callees
                            .iter()
                            .any(|x| blind.contains(x) || c.sums.get(*x).is_none())
                    })
                })
                .collect();
            if more.is_empty() {
                break;
            }
            blind.extend(more);
        }
        // Of r0-r3, what a function leaves as it came on every return.
        let leaves = |k: u32| -> u8 {
            let Some(s) = c.sums.get(k) else { return 0 };
            if blind.contains(&k) || standins.contains(&k) || !s.returns {
                return 0;
            }
            (0..4)
                .filter(|&r| {
                    let b = s.exit[r];
                    b.entry && !b.def && !b.clob
                })
                .fold(0, |m, r| m | 1 << r)
        };
        // And what it is given: its parameters; a register it may
        // return as it came on some path and changed on another (the
        // caller takes its return's value of that one); and one a BIOS
        // or indirect call may leave undefined, at a return or where it
        // reads it: the summaries count that a leftover, the flow keeps
        // what the call doesn't set ([`fnref`]'s BIOS table), so there
        // its entry value is still followed. All four where the summary
        // doesn't say.
        let reads = |k: u32| -> u8 {
            let Some(s) = c.sums.get(k) else { return 0xf };
            if blind.contains(&k) || standins.contains(&k) {
                return 0xf;
            }
            let undefined = s
                .undefined_reads
                .keys()
                .filter(|(_, r)| *r < 4)
                .fold(0u8, |m, (_, r)| m | 1 << r);
            (0..4)
                .filter(|&r| {
                    let b = s.exit[r];
                    b.clob || b.entry && b.def
                })
                .fold(s.params & 0xf | undefined, |m, r| m | 1 << r)
        };
        for f in c.funcs {
            let mut blocks = BTreeMap::new();
            let mut strides_of = BTreeMap::new();
            for (&k, gb) in &f.blocks {
                let insts = &gb.block.insts;
                let mut exits_of = BTreeMap::new();
                for x in exits(c.ctx, gb) {
                    let e = frame::edge(c.ctx, f, all, gb, &x);
                    if matches!(e, frame::Edge::Call { target: None, .. }) {
                        call_fn.insert(x.at);
                    }
                    let via = match x.plan {
                        Plan::CallVia { reg, .. } => Some(reg.index() as u8),
                        _ => None,
                    };
                    let takes = match e {
                        frame::Edge::Call {
                            target: Some(k), ..
                        } => c.sums.get(k).is_some_and(|s| s.may_take() != 0),
                        frame::Edge::Call { target: None, .. } => named.contains(&x.at),
                        _ => false,
                    };
                    let bios = match insts[x.index].op {
                        Op::Exit(Exit::Swi { comment, .. }) => {
                            Some(runtime::bios::number(comment, x.thumb))
                        }
                        _ => None,
                    };
                    exits_of.insert(
                        x.index,
                        fnref::Out {
                            edge: e,
                            via,
                            at: x.at,
                            bios,
                            takes,
                        },
                    );
                }
                let mut at = k & !1;
                let mut lits = BTreeMap::new();
                let mut hulls = BTreeMap::new();
                let mut strides = BTreeMap::new();
                for (i, inst) in insts.iter().enumerate() {
                    match inst.op {
                        Op::Insn(a) => at = a,
                        Op::Load { .. } | Op::Store { .. } => {
                            if let Some(x) = c.ctx.disc.rec.accesses.get(&at)
                                && let (false, false, Some(h)) = (x.sp, x.top, x.hull)
                            {
                                hulls.insert(i, h);
                                strides.insert(i, x.stride);
                            }
                        }
                        Op::Pool(v) => {
                            if let Some(w) = literal(c.ctx, src, at, gb.block.thumb, v) {
                                lits.insert(i, w);
                                if all.contains(&v) {
                                    pools.insert(w);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                blocks.insert(
                    k,
                    fnref::FBlock {
                        insts,
                        exits: exits_of,
                        pools: lits,
                        hulls,
                        bases: BTreeMap::new(),
                    },
                );
                strides_of.insert(k, strides);
            }
            // The accesses whose bounds start at a literal this function
            // loads, read by an index: tables it reads from their start.
            let lits: BTreeSet<u32> = blocks
                .values()
                .flat_map(|b: &fnref::FBlock| b.insts.iter())
                .filter_map(|inst| match inst.op {
                    Op::Pool(v) => Some(v),
                    _ => None,
                })
                .collect();
            for (k, b) in blocks.iter_mut() {
                b.bases = b
                    .hulls
                    .iter()
                    .filter(|(_, (lo, hi))| hi > lo && lits.contains(lo))
                    .map(|(&i, _)| (i, strides_of[k][&i]))
                    .collect();
            }
            ins.push(fnref::FnIn {
                entry: f.entry,
                blocks,
                frame: c.frames.get(&f.entry),
                leaves: leaves(f.entry),
                reads: reads(f.entry),
            });
        }
    }
    (ins, pools, call_fn)
}

/// The callee-set run ([`fnref`]) over one code context, the ROM's,
/// without a lift: the flow, and each indirect call's complete callee set
/// ([`complete_sets`]), for [`crate::saves::summarize_sets`]. `sums` are
/// the summaries the frames need ([`frame::of_code`]); `gbaa-recompile
/// --summaries` runs it on Emerald. The lift runs it over every context
/// with the stand-ins' code, so its sets can differ. `allocs`: the
/// program's allocators ([`Holes::allocators`], which this run has no
/// holes file to read from).
pub fn callee_sets(
    rom: &[u8],
    disc: &Discovery,
    ctx: &Ctx,
    funcs: &[Func],
    sums: &Summaries,
    allocs: &BTreeSet<u32>,
) -> (fnref::Flow, Sets) {
    let none = BTreeSet::new();
    let frames = frame::of_code(ctx, funcs, sums, &none, &frame::Vars::new());
    let all: BTreeSet<u32> = funcs.iter().map(|f| f.entry).collect();
    let overlays = discovery::overlays(rom, disc);
    let ins = [FlowIn {
        ctx,
        src: 0x0800_0000,
        funcs,
        frames: &frames,
        sums,
    }];
    let (ins, pools, _) = fn_ins(&ins, &all, &none, &none);
    let known = fnref::Program {
        allocs,
        named: &BTreeMap::new(),
        records: &BTreeMap::new(),
        scripted: &none,
    };
    let (flow, _, _) = fn_flow(rom, disc, &overlays, &ins, &pools, &all, known);
    let sets = complete_sets(&flow);
    (flow, sets)
}

/// Each indirect call's complete callee set, from the flow: the calls (not
/// the jumps by value) whose target can hold no other function. A flow
/// that didn't settle (a step cap, the rounds run out) may be missing
/// callees, so it gives no sets, as it proves no words.
pub(super) fn complete_sets(flow: &fnref::Flow) -> Sets {
    if flow.unsettled {
        return Sets::new();
    }
    flow.sites
        .iter()
        .filter(|(_, s)| s.complete && !s.tail)
        .map(|(&a, s)| (a, s.callees.clone()))
        .collect()
}
