// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! [`lift`], the driver, which prints a whole program: the order it works
//! in is in `native.rs`'s map.

use super::*;

/// Lift `rom` whole. `name` is the program's name for its front end.
pub fn lift(rom: &[u8], name: &str, holes: &Holes) -> Lifted {
    let mut last = std::env::var_os("GBAA_LIFT_TIMINGS").map(|_| std::time::Instant::now());
    let mut timed = |stage: &str| {
        if let Some(t) = &mut last {
            eprintln!("gbaa-lift: {stage} {:.3}s", t.elapsed().as_secs_f64());
            *t = std::time::Instant::now();
        }
    };
    // The holes file's roots: function starts only data reaches.
    let roots: Vec<u32> = holes.roots.keys().copied().collect();
    let mut disc = crate::pass_cache::discover(rom, &roots);
    timed("discovery");
    fn build(ctx: &Ctx) -> Vec<Func> {
        let entries: Vec<_> = ctx.entries.iter().copied().collect();
        entries
            .par_iter()
            .with_min_len(32)
            .map(|&e| build_func(ctx, e))
            .collect()
    }
    // Discovery's gaps: a jump into ROM where it found no code (a scanned
    // fragment it stopped short in, a `bl`'s second half it took for a
    // literal pool; a `bx` to a known place, a `bx pc` veneer's ARM
    // code). Each such target is decoded as code from there, and
    // again from what that reaches, so the lift has the code the play
    // build would hand to its interpreter. Listed in the report.
    // The holes file's targets for jumps Recovery left unresolved are
    // followed as a table's cases, and decoded the same way if discovery
    // has no code there.
    let given = || holes.jumps.iter().map(|(&a, (ts, _))| (a, ts.as_slice()));
    let mut gaps = BTreeSet::new();
    let mut rom_funcs = None;
    for _ in 0..64 {
        let ctx = Ctx::new(rom, &disc)
            .with_library()
            .with_idle_exits()
            .with_jumps(given());
        let funcs = build(&ctx);
        let mut missing = missing(&ctx, &funcs);
        missing.extend(
            given()
                .flat_map(|(_, ts)| ts.iter().copied())
                .filter(|&k| (0x0800_0000..0x0A00_0000).contains(&(k & !1)) && !ctx.is_code(k)),
        );
        if missing.is_empty() {
            // The final gap check built the same ROM functions needed
            // below. Rebuild only if discovery changed on the last pass.
            rom_funcs = Some(funcs);
            break;
        }
        gaps.extend(missing.iter().copied());
        let before = disc.code.len();
        for &k in &missing {
            force_code(rom, &mut disc, k);
        }
        if disc.code.len() == before {
            break;
        }
    }
    timed("fill code gaps");
    let disc = disc;
    let mut overlays = discovery::overlays(rom, &disc);
    // The holes file's copies, which only a run shows.
    let mut bad_copies = Vec::new();
    for c in &holes.copies_seen {
        let ok = c.len > 0
            && c.src >= 0x0800_0000
            && (c.src - 0x0800_0000) as usize + c.len as usize <= rom.len()
            && [0x0200_0000..0x0204_0000, 0x0300_0000..0x0300_8000]
                .iter()
                .any(|r| r.contains(&c.dst) && c.dst + c.len <= r.end)
            && c.roots
                .iter()
                .all(|k| (c.dst..c.dst + c.len).contains(&(k & !1)))
            && !overlays
                .iter()
                .any(|o| c.dst < o.dst + o.len && o.dst < c.dst + c.len);
        if !ok {
            bad_copies.push(Hole {
                func: c.dst,
                at: c.dst,
                kind: HoleKind::HolesFile,
                what: "the holes file's copy is outside the ROM, EWRAM or IWRAM, has a root outside it, or overlaps another copy"
                    .into(),
            });
            continue;
        }
        let image = rom[(c.src - 0x0800_0000) as usize..][..c.len as usize].to_vec();
        let mut o_disc = discovery::discover_at(c.dst, image, &c.roots);
        // The IRQ handlers the ROM's code installs in the copy: its own
        // run's, for the summaries' run of an IRQ wrapper (`saves`).
        o_disc.irq_handlers.extend(
            disc.irq_handlers
                .iter()
                .filter(|&&h| (c.dst..c.dst + c.len).contains(&h)),
        );
        overlays.push(discovery::Overlay {
            src: c.src,
            dst: c.dst,
            len: c.len,
            disc: o_disc,
        });
    }
    let overlays = overlays;
    // The instructions of the copies a run saw the code patch
    // ([`crate::patches`]): each built as every version seen, by copy;
    // one that may leave its block is a hard hole, once its function is
    // known. `--patches-ignored` runs the copies' own bytes, as before.
    let mut patched: Vec<BTreeMap<u32, Vec<u32>>> = vec![BTreeMap::new(); overlays.len()];
    let mut unpatchable: Vec<(u32, String)> = Vec::new();
    if !holes.patches_ignored {
        for (at, (thumb, words)) in pass_cache::patches(rom, &overlays) {
            let Some(i) = overlays
                .iter()
                .position(|o| (o.dst..o.dst + o.len).contains(&at))
            else {
                continue;
            };
            let words: Vec<u32> = words.into_iter().collect();
            let o = &overlays[i];
            let n = if thumb { 2 } else { 4 };
            let off = (o.src - 0x0800_0000 + (at - o.dst)) as usize;
            let ours = rom[off..off + n]
                .iter()
                .rev()
                .fold(0u32, |x, &y| x << 8 | y as u32);
            let all: Vec<u32> = std::iter::once(ours).chain(words.iter().copied()).collect();
            match crate::patches::mergeable(at, thumb, &all) {
                Ok(()) => {
                    patched[i].insert(at, words);
                }
                Err(why) => {
                    let seen: Vec<String> = words.iter().map(|w| format!("{w:#x}")).collect();
                    let why = format!(
                        "IWRAM held {} here, the copy {ours:#x}; {why}",
                        seen.join(", ")
                    );
                    unpatchable.push((at, why))
                }
            }
        }
    }
    let patch_count = (
        patched.iter().map(BTreeMap::len).sum::<usize>(),
        patched
            .iter()
            .flat_map(|p| p.values())
            .map(Vec::len)
            .sum::<usize>(),
        unpatchable.len(),
    );
    // The indirect calls the holes file's `[[takes]]` names: they pass
    // their callees the caller's r4-r11.
    let named_sites: BTreeSet<u32> = holes
        .takes
        .values()
        .flat_map(|(sites, _)| sites.iter().copied())
        .collect();
    let mut ctxs = vec![(
        Ctx::new(rom, &disc)
            .with_library()
            .with_idle_exits()
            .with_jumps(given()),
        0x0800_0000,
    )];
    for (o, p) in overlays.iter().zip(patched) {
        let o_rom = &rom[(o.src - 0x0800_0000) as usize..][..o.len as usize];
        ctxs.push((
            Ctx::at(o.dst, o_rom, &o.disc)
                .with_library()
                .with_idle_exits()
                .with_jumps(given())
                .with_patches(p),
            o.src,
        ));
    }
    timed("overlays and patches");
    let mut built = vec![rom_funcs.unwrap_or_else(|| build(&ctxs[0].0))];
    built.extend(ctxs[1..].iter().map(|(ctx, _)| build(ctx)));
    // The context restores that load sp and pc from a saved block: their
    // jumps unwind ([`longjmp`]), so the functions are built again with
    // them so.
    fn pairs<'a, 'r>(
        ctxs: &'a [(Ctx<'r>, u32)],
        built: &'a [Vec<Func>],
    ) -> Vec<(&'a Ctx<'r>, &'a [Func])> {
        ctxs.iter()
            .zip(built)
            .map(|((c, _), f)| (c, f.as_slice()))
            .collect()
    }
    let mut unwinds = longjmp::find_unwinds(&pairs(&ctxs, &built));
    if !unwinds.is_empty() {
        for (i, (ctx, _)) in ctxs.iter_mut().enumerate() {
            ctx.unwinds = unwinds
                .iter()
                .filter(|u| u.ctx == i)
                .map(|u| u.at)
                .collect();
        }
        built = ctxs.iter().map(|(ctx, _)| build(ctx)).collect();
        longjmp::rewrite_sets(&mut unwinds, &pairs(&ctxs, &built));
    }
    // A patched instruction the lift runs as its copy's bytes alone: a
    // hard hole in each function whose blocks have it.
    for (at, why) in unpatchable {
        for f in built.iter().flatten() {
            let has = f
                .blocks
                .values()
                .any(|b| b.insns.iter().any(|&(a, _)| a == at));
            if has {
                bad_copies.push(Hole {
                    func: f.entry,
                    at,
                    kind: HoleKind::Undefined,
                    what: format!(
                        "a patched instruction: {why}, so the lift can't run its versions"
                    ),
                });
            }
        }
    }
    let spans: Vec<(u32, u32, u32)> = match holes.find_touches {
        true => built
            .iter()
            .flatten()
            .flat_map(|f| {
                f.blocks
                    .values()
                    .filter_map(|b| Some((b.insns.first()?.0, b.end, f.entry)))
            })
            .collect(),
        false => Vec::new(),
    };
    if holes.spans_only {
        return Lifted {
            files: Vec::new(),
            holes: Vec::new(),
            report: String::new(),
            metrics: Metrics::default(),
            cut_texts: BTreeMap::new(),
            dense_words: BTreeMap::new(),
            touches: Vec::new(),
            spans,
            pc_table: String::new(),
            clones: String::new(),
        };
    }
    // A RAM copy's functions a pointer may call: the ROM words that hold
    // a RAM address, but a constant jump's literal.
    let pointed = {
        let (mut jumps, mut other) = (BTreeSet::new(), BTreeSet::new());
        for ((ctx, src), funcs) in ctxs.iter().zip(&built) {
            let to_rom = |p: u32| p.wrapping_sub(ctx.base).wrapping_add(*src);
            let (j, o) = jump_literals(ctx, funcs);
            jumps.extend(j.into_iter().map(to_rom));
            other.extend(o.into_iter().map(to_rom));
        }
        let literals = literals_only_jumped(jumps, &other);
        rom.as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .map(|(i, &w)| (0x0800_0000 + 4 * i as u32, u32::from_le_bytes(w)))
            .filter(|&(p, w)| analysis::vsa::func::is_ram(w & !1) && !literals.contains(&p))
            .map(|(_, w)| w)
            .collect()
    };
    // The diamonds a declared helper names, each folded into its head
    // (native/lift-task-struct; [`fold`]): its region is then a tree the
    // helpers' matcher takes.
    if !holes.fn_ids_dense && !holes.helpers.is_empty() {
        fold_helper_diamonds(&ctxs, &mut built, &holes.helpers);
    }
    timed("build functions");
    let first = Passing {
        pointed: Some(pointed),
        ..Passing::default()
    };
    let mut codes: Vec<Code> = ctxs
        .into_iter()
        .zip(built)
        .map(|((ctx, _), funcs)| code(ctx, funcs, &named_sites, &first, holes.fields.as_deref()))
        .collect();
    timed("initial summaries");
    let holes = &library_standins(holes, &codes);
    // A function checked with no stand-in (`--fn-check`) is its own
    // replacement: a stand-in in name, so its callers take it as one.
    let synthetic: BTreeSet<u32> = holes
        .fn_check
        .keys()
        .copied()
        .filter(|k| !holes.standins.contains_key(k))
        .collect();
    let holes = &{
        let mut h = holes.clone();
        for &k in &synthetic {
            h.standins
                .insert(k, (String::new(), "the lift itself (--fn-check)".into()));
        }
        h
    };
    // A stand-in's names for the lift's functions and data, as the lift's
    // keys and addresses (native/standin-lift-names): so the reach, the
    // r4-r11 takers' check and the names pass see them as they see a
    // stand-in written by key.
    let holes = &{
        let mut h = holes.clone();
        if !(h.fn_names.is_empty() && h.names.is_empty()) {
            let own = named::code_word_set(&prelude(holes.layout));
            for (code, _) in h.standins.values_mut() {
                *code = named::resolve(code, &holes.fn_names, &holes.names, &own);
            }
        }
        h
    };
    // Every function, by key, over all contexts.
    let mut all: BTreeSet<u32> = BTreeSet::new();
    for c in &codes {
        all.extend(c.funcs.iter().map(|f| f.entry));
    }
    // The reset (the ROM's entry) and the IRQ wrappers the code installs,
    // whose `msr` and `mrs` are printed ([`PsrFns`]).
    let psr_fns = PsrFns::of(&disc, &overlays);
    // RAM's globals: what the constant-address accesses of the functions
    // printed (a stand-in's code is its own) reach. A checked cut's are
    // the lift's, as its stock build has them: the cut reads them so.
    // And what their computed ones reach, where the value sets bound it
    // (native/ref-in-object): one address is an access like a constant
    // one; a range, an object's extent.
    let mut ram = Vec::new();
    let mut konst = Vec::new();
    let mut ranges = Vec::new();
    let mut rom_ranges = Vec::new();
    let mut rom_sites = Vec::new();
    // The code's constants and pool words, for its text
    // (native/lift-text-editable).
    let mut code_consts = BTreeSet::new();
    for c in &codes {
        for f in c
            .funcs
            .iter()
            .filter(|f| !holes.standins.contains_key(&f.entry) || holes.cuts.contains_key(&f.entry))
        {
            for gb in f.blocks.values() {
                let insts = &gb.block.insts;
                let mut at = 0;
                for (i, inst) in insts.iter().enumerate() {
                    if let Op::Insn(a) = inst.op {
                        at = a;
                    }
                    if let Op::Const(x) | Op::Pool(x) = inst.op {
                        code_consts.insert(x);
                    }
                    if let Some((a, w)) = const_access(insts, &inst.op) {
                        ram.push((a, w));
                        konst.push((a, w));
                    } else if let Some((lo, hi, w)) = computed_ram(&c.ctx, insts, i, at) {
                        if lo == hi {
                            ram.push((lo, w));
                        } else {
                            ranges.push((lo, hi + w, w));
                        }
                    } else if let Some((lo, hi, w)) = computed_rom(&c.ctx, insts, &inst.op, at) {
                        rom_ranges.push((lo, hi + w, w));
                        rom_sites.push((at, lo, hi, w));
                    }
                }
            }
        }
    }
    timed("collect constants");
    let mut globals = Globals::carve(&ram, &ranges, &holes.names);
    // A global the names files type as a struct is that struct, its
    // accesses its fields (native/lift-struct-globals).
    if let Some(t) = &holes.types {
        globals.type_structs(t, &ram, &ranges);
    }
    // A field or global that takes named values prints them
    // (native/lift-value-names).
    if let Some(t) = &holes.values {
        globals.name_values(t.clone());
    }
    let typed_line = holes.types.as_deref().map(|t| typed_fields(t, &konst));
    let flow_ins: Vec<FlowIn> = codes
        .iter()
        .enumerate()
        .map(|(i, c)| FlowIn {
            ctx: &c.ctx,
            src: if i == 0 {
                0x0800_0000
            } else {
                overlays[i - 1].src
            },
            funcs: &c.funcs,
            frames: &c.frames,
            sums: &c.sums,
        })
        .collect();
    let no_flow = holes.holes_only && !holes.holes_flow;
    let (ins, pools, call_fn) = if no_flow {
        Default::default()
    } else {
        let standins: BTreeSet<u32> = holes.standins.keys().copied().collect();
        fn_ins(&flow_ins, &all, &named_sites, &standins)
    };
    timed("globals and flow input");
    let mut scripted = BTreeSet::new();
    let fnrefs = match &holes.skip_fn_flow {
        None if !no_flow => {
            let (flow, words, held) =
                // (The named data's extents, [`Holes::names`] where the
                // size is known, are the flow's RAM objects.)
                {
                    let named = holes
                        .names
                        .iter()
                        .filter(|(_, n)| n.1 > 0)
                        .map(|(a, n)| (*a, n.1))
                        .collect();
                    let records = holes.types.as_ref().map(|t| t.records()).unwrap_or_default();
                    let known = fnref::Program {
                        allocs: &holes.allocators,
                        named: &named,
                        records: &records,
                        scripted: &BTreeSet::new(),
                    };
                    fn_flow(rom, &disc, &overlays, &ins, &pools, &all, known)
                };
            scripted = held;
            Some((flow, words, call_fn))
        }
        _ => None,
    };
    // ROM's objects: what the computed loads the value sets bound to ROM
    // reach (native/rom-data-statics); one past the flow's widest read
    // only where it read no function word (native/rom-statics; without
    // a flow, where there is none).
    timed("function flow");
    let rom_data = {
        let read = fnrefs.as_ref().map(|(f, _, _)| &f.read);
        RomData::carve(
            &rom_ranges,
            rom,
            |x| all.contains(&x),
            |a| read.is_none_or(|r| r.contains(&a)),
        )
    };
    // The computed ROM loads no static holds (`load_computed_rom`, if the
    // function is printed): where, and the extent the value sets give.
    let rom_left: Vec<(u32, u32, u32, u32)> = rom_sites
        .into_iter()
        .filter(|&(_, lo, hi, w)| rom_data.object(lo, hi, w).is_none())
        .collect();
    // The game's text as statics an editor can change
    // (native/lift-text-editable).
    let texts = match &holes.text {
        Some(map) => text_statics::collect(
            &codes[0].ctx,
            map,
            &code_consts,
            &rom_data,
            &holes.text_edits,
        ),
        None => text_statics::collect(
            &codes[0].ctx,
            &Default::default(),
            &code_consts,
            &rom_data,
            &holes.text_edits,
        ),
    };
    let texts = match texts {
        Ok(t) => t,
        Err(e) => panic!("{e}"),
    };
    // A flow that didn't settle (its rounds or its token bound ran out:
    // native/whole-lift-memory) gives the heap what a skipped one does:
    // its sites and taken functions may be missing some.
    let settled = fnrefs.as_ref().filter(|(f, _, _)| !f.unsettled);
    let no_sites = BTreeMap::new();
    let taken: Option<BTreeSet<u32>> = settled.map(|(f, words, _)| {
        f.consts
            .values()
            .chain(words.values().map(|(k, _)| k))
            .chain(&scripted)
            .copied()
            .collect()
    });
    timed("ROM data and text");
    let heap = if holes.holes_only {
        heap::Heap::default()
    } else {
        heap::cached_follow(
            &ins,
            settled.map_or(&no_sites, |(f, _, _)| &f.sites),
            taken.as_ref(),
            rom,
            &disc.copies,
            &globals,
        )
    };
    // Function pointers as dense IDs (native/fnref-dense): the plan
    // always, for the metric; printed only at `--fn-ids dense`.
    timed("heap");
    let dense = match &fnrefs {
        Some((f, words, _)) => dense_ids(f, words, &scripted, &ins, rom, holes),
        None => Dense::default(),
    };
    // The function words a ROM static holds that the run read and a dense
    // build leaves as keys (native/rom-statics): by address, the key.
    let static_keys: BTreeMap<u32, u32> = match &fnrefs {
        Some((f, words, _)) => words
            .iter()
            .filter(|(w, _)| f.read.contains(w) && !dense.words.contains_key(w))
            .filter(|(w, _)| rom_data.overlapping(**w, **w + 4).is_some())
            .map(|(w, (k, _))| (*w, *k))
            .collect(),
        None => BTreeMap::new(),
    };
    let (dense_at, dense_ids_map) = match holes.fn_ids_dense {
        true => (dense.at.clone(), dense.ids.clone()),
        false => (BTreeMap::new(), BTreeMap::new()),
    };
    drop(ins);
    drop(flow_ins);
    // The summaries again, each indirect call with a complete callee set
    // taken as calling exactly those (native/indirect-call-args). The
    // frames, which the flows read, stay the first summaries'. With the
    // flow skipped there are no sets, and the first summaries stand.
    let sets = fnrefs
        .as_ref()
        .map(|f| complete_sets(&f.0))
        .unwrap_or_default();
    // And with what the holes file says of r4-r11's passing: its
    // `[[takes]]`, and a stand-in takes nothing.
    let mut passing = Passing {
        replaced: holes.standins.keys().copied().collect(),
        ..first
    };
    for (&k, (sites, _)) in &holes.takes {
        passing.named.insert(k);
        for &at in sites {
            passing.sites.entry(at).or_default().insert(k);
        }
    }
    let replaced_takes = codes.iter().any(|c| {
        let takes = |k| c.sums.get(k).is_some_and(|s| s.takes != 0);
        passing.replaced.iter().any(|&k| takes(k))
    });
    // And what each jump into another context's function passes it: the
    // jumper takes what the target takes (`Passing::foreign`), and its
    // callers in turn; and a named indirect call into another context's
    // likewise (unit `native/lift-takes-across-copies`). A context whose
    // jumps' or named calls' targets take more than its summaries saw is
    // summarized again, until none does (each pass only adds takers: a
    // few at most).
    // So does what such a jump's target changes of r4-r11 and what its
    // jumper needs it to give back (`Passing::foreign_changes`,
    // `Passing::foreign_gives`; unit native/warioware-stop-80f0669).
    passing.foreign = foreign_takes(&codes, &passing.sites);
    (passing.foreign_changes, passing.foreign_gives) = foreign_gives(&codes);
    let jumps_take = codes.iter().any(|c| {
        c.sums.by_entry.values().any(|s| {
            s.foreign
                .iter()
                .any(|(k, &m)| passing.foreign.get(k).is_some_and(|t| t & m != 0))
        })
    });
    let jumps_change = passing.foreign_changes.values().any(|&m| m & 0x0ff0 != 0);
    if !sets.is_empty() || !passing.named.is_empty() || replaced_takes || jumps_take || jumps_change
    {
        for c in &mut codes {
            c.sums = summarize_proven(
                &c.ctx,
                &c.funcs,
                Assume::default(),
                &sets,
                &passing,
                &c.proof,
            );
        }
    }
    for _ in 0..8 {
        let now = foreign_takes(&codes, &passing.sites);
        let (changes, gives) = foreign_gives(&codes);
        let changed: BTreeSet<u32> = now
            .iter()
            .filter(|&(k, t)| passing.foreign.get(k) != Some(t))
            .map(|(&k, _)| k)
            .chain(
                changes
                    .iter()
                    .filter(|&(k, m)| passing.foreign_changes.get(k) != Some(m))
                    .map(|(&k, _)| k),
            )
            .collect();
        let gave: BTreeSet<u32> = gives
            .iter()
            .filter(|&(k, m)| passing.foreign_gives.get(k) != Some(m))
            .map(|(&k, _)| k)
            .collect();
        if changed.is_empty() && gave.is_empty() {
            break;
        }
        passing.foreign = now;
        (passing.foreign_changes, passing.foreign_gives) = (changes, gives);
        for c in &mut codes {
            let jumps = c
                .sums
                .by_entry
                .values()
                .any(|s| reaches_changed(s, &passing.sites, &changed))
                || gave.iter().any(|&k| c.sums.get(k).is_some());
            if jumps {
                c.sums = summarize_proven(
                    &c.ctx,
                    &c.funcs,
                    Assume::default(),
                    &sets,
                    &passing,
                    &c.proof,
                );
            }
        }
    }
    // The functions a pointer can reach, `FNS`'s (unit
    // `native/lift-one-entry`): with a settled flow, those whose key the
    // code makes as a constant or reads from ROM (its closed world: no
    // other value is a function's address), and every one ROM holds at any
    // byte ([`frame::pointers`]), the program's entry, the IWRAM copies'
    // functions, the holes file's `[[takes]]` and `[[roots]]` and any key
    // a stand-in's text names. Without one (skipped, unsettled, or
    // `--copies`), every function.
    timed("passing summaries");
    let reach: BTreeSet<u32> = match &taken {
        Some(taken) if holes.copies <= 1 => {
            let mut r = taken.clone();
            r.insert(key(0x0800_0000, false));
            r.extend(frame::taken(&all, rom));
            r.extend(all.iter().filter(|&&k| k >> 24 != 0x08));
            r.extend(holes.takes.keys());
            // A `[[roots]]` key is one only data reaches: a pointer, by
            // definition, though the flow may miss how the code makes it
            // (WarioWare's sound driver keeps a literal in a stack slot
            // and ORs the Thumb bit in after loading it back).
            r.extend(holes.roots.keys().filter(|k| all.contains(k)));
            for (code, _) in holes.standins.values() {
                r.extend(all.iter().filter(|k| code.contains(&format!("{k:#010x}"))));
            }
            r
        }
        _ => all.clone(),
    };
    // `setjmp`'s callers and `longjmp`'s restores (native/lift-longjmp).
    let jumps = longjmp::find(&codes, &unwinds);
    // Each function's registers' known-zero bits at entry, from its
    // callers (native/lift-aligned-params).
    let align_in = aligned_entries(&codes, holes, &reach, &jumps);
    timed("alignment");
    let shapes = shapes_of(&codes, &all, holes, &reach, &jumps);
    // The summaries' shapes alone, to score them against the prototypes
    // (native/lift-signature-holes; `--no-prototype-shapes` prints them).
    let sum_shapes = (!holes.protos.is_empty()).then(|| {
        let mut h = holes.clone();
        h.protos.clear();
        h.plant_proto = None;
        h.plant_protos.clear();
        shapes_of(&codes, &all, &h, &reach, &jumps)
    });
    // A checked function's shape as if it weren't replaced: what its
    // callers would read, which the check compares (`--fn-check`).
    let mut cut_stack = frame::StackParams::new();
    let check_shapes = (!holes.fn_check.is_empty()).then(|| {
        let mut h = holes.clone();
        h.standins.retain(|k, _| !holes.fn_check.contains_key(k));
        let shaped = shapes_of(&codes, &all, &h, &reach, &jumps).shaped;
        // Recover the cuts' original signatures, but leave their callers'
        // slots in memory for the check's four-register wrapper.
        if !h.no_stack_params && h.fn_check.keys().any(|k| h.cuts.contains_key(k)) {
            h.fn_check.clear();
            let lr = lr_entries(&codes, &all, &h);
            for (c, skip) in codes.iter().zip(borrow_skips(&codes, &h, &shaped)) {
                cut_stack.extend(stack_params_of(c, &skip, &shaped, &reach, &lr));
            }
        }
        shaped
    });
    timed("shapes");
    let args = call_fn_args(&sets, &codes, &shapes.shaped);
    // The functions that take r4-r11 from their callers, over all
    // contexts; a stand-in that calls one by its plain entry would run
    // into its stop.
    let passed_by: BTreeMap<u32, u8> = codes
        .iter()
        .flat_map(|c| c.sums.by_entry.iter())
        .filter(|(k, s)| s.passed() != 0 && !holes.standins.contains_key(k))
        .map(|(&k, s)| (k, s.passed()))
        .collect();
    let takers: BTreeSet<u32> = passed_by.keys().copied().collect();
    // What every context's functions may change of r4-r11 and give back:
    // a jump into another context's takes what it gives
    // ([`FnPrinter::gives`]).
    let gives_by: BTreeMap<u32, (u16, u8)> = codes
        .iter()
        .flat_map(|c| c.sums.by_entry.iter())
        .map(|(&k, s)| (k, (s.changes, s.gives)))
        .collect();
    // The flags each callee gives back to its direct callers
    // ([`flag_gives`]).
    let flag_gives = flag_gives::givers(&codes, |k| holes.standins.contains_key(&k));
    let lr_ret = lr_entries(&codes, &all, holes);
    // The callees that take their stack arguments as parameters
    // (readable/lift-stack-args; [`frame::stack_params`]): shaped ones
    // that borrow by name ([`borrow_skips`]) and no pointer reaches.
    // Their callers' frames again, those slots now locals.
    let mut stack_params = frame::StackParams::new();
    if !holes.no_stack_params {
        let skips = borrow_skips(&codes, holes, &shapes.shaped);
        for (c, skip) in codes.iter_mut().zip(skips) {
            let ps = stack_params_of(c, &skip, &shapes.shaped, &reach, &lr_ret);
            if !ps.is_empty() || !sets.is_empty() {
                let vars = frame::vars_of(&c.funcs, holes.fields.as_deref());
                c.frames = frame::of_code_with(
                    &c.ctx,
                    &c.funcs,
                    &c.sums,
                    &named_sites,
                    &ps,
                    &vars,
                    Some((&sets, &passing.replaced)),
                );
                stack_params.extend(ps);
            }
        }
    }
    timed("stack parameters");
    let lends = code_lends(&codes, holes, &shapes.shaped, &stack_params);
    // Lent objects of their DWARF variable's type (native/lift-stack-typed-locals).
    let lent_types: Vec<lent_types::LentTypes> = codes
        .iter()
        .zip(&lends)
        .map(|(c, l)| lent_types::of_code(l, &c.frames, &c.funcs, holes.fields.as_deref()))
        .collect();
    let field_types = holes.fields.as_deref().map(|m| &m.types);
    timed("loans");
    let sp_exact = exact_sp(rom, &codes, &lends, &all, holes, &sets, &psr_fns);
    // What RAM each function may store to (native/lift-for-ram-bounds).
    let ram_writes = writes::ram_writes(
        codes.iter().map(|c| (&c.ctx, &c.funcs[..], &c.frames)),
        holes,
        psr_fns.wrappers.iter().copied(),
        settled.map_or(&no_sites, |(f, _, _)| &f.sites),
    );
    // Each function's text by key, in print order: the modules' contents.
    timed("stack and RAM writes");
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut report = String::new();
    let mut hard = bad_copies;
    let mut soft = Soft::default();
    // The helpers file's patterns, each the region at its `like` site
    // (native/lift-helper-match); one refused is a hard hole naming why.
    // Function IDs as dense IDs would print the regions' constants and
    // ROM pointers otherwise: no helper is matched there.
    let mut helper_pats: Vec<helpers::Pattern> = Vec::new();
    for spec in holes.helpers.iter().filter(|_| !holes.fn_ids_dense) {
        let blocks = codes
            .iter()
            .flat_map(|c| c.funcs.iter().map(|f| (f.entry, &f.blocks)));
        let what = match helpers::resolve(spec, blocks, &holes.fn_names) {
            Ok(p) => match helper_pats
                .iter()
                .find(|q| q.text == p.text || q.spec.name == p.spec.name)
            {
                Some(q) => format!(
                    "helper {} (like {:#010x}): the same name or region as helper {}",
                    spec.name, spec.like, q.spec.name
                ),
                None => {
                    helper_pats.push(p);
                    continue;
                }
            },
            Err(why) => why,
        };
        hard.push(Hole {
            func: spec.like,
            at: spec.like,
            kind: HoleKind::HolesFile,
            what,
        });
    }
    // The clone count's repeated regions past the bar, each a helper
    // named by its shape (readable/lift-helper-auto); a declared one of
    // the same text names it instead.
    if let Some(bar) = holes.generated_helpers.filter(|_| !holes.fn_ids_dense) {
        let blocks = codes
            .iter()
            .flat_map(|c| c.funcs.iter().map(|f| (f.entry, &f.blocks)));
        let made = helpers::generate(blocks, bar, &helper_pats);
        helper_pats.extend(made);
    }
    // A helper checked (`--fn-check-helper`) must be one with a body of
    // its own: else there is nothing to check it against.
    for name in holes.fn_check_helpers.keys() {
        let what = match helper_pats.iter().find(|p| &p.spec.name == name) {
            Some(p) if p.spec.body.is_some() => continue,
            Some(p) => (
                p.spec.like,
                format!(
                    "--fn-check-helper {name}: the helper has no body of its own, so its body is the region and there is nothing to check"
                ),
            ),
            None => (
                0,
                format!(
                    "--fn-check-helper {name}: no helper of that name was resolved (see the helpers file and the refusals above)"
                ),
            ),
        };
        hard.push(Hole {
            func: what.0,
            at: what.0,
            kind: HoleKind::HolesFile,
            what: what.1,
        });
    }
    let mut helper_texts = HelperTexts::default();
    for (n, p) in helper_pats.iter().enumerate() {
        helper_texts.exact.insert(p.text.clone(), n);
        helper_texts
            .masked
            .entry(p.masked.clone())
            .or_default()
            .push(n);
    }
    timed("helper patterns");
    let mut fns = Vec::new();
    let entry = key(0x0800_0000, false);
    for (ci, ((c, lends), lent_types)) in codes.iter().zip(&lends).zip(&lent_types).enumerate() {
        fns.extend(c.funcs.iter().map(|f| f.entry));
        let print_batch = |funcs: &[Func], joined: fields::Joined| {
            let mut out = Vec::with_capacity(funcs.len());
            let mut hard = Vec::new();
            let mut soft = Soft {
                joined,
                ..Soft::default()
            };
            for f in funcs {
                let check = holes.fn_check.get(&f.entry);
                if let Some((code, why)) = holes.standins.get(&f.entry)
                    && check.is_none()
                {
                    let mut t = format!("// f_{:08x}: a stand-in: {why}\n", f.entry);
                    t.push_str(code);
                    if !t.ends_with('\n') {
                        t.push('\n');
                    }
                    // One in its prototype's shape (`proto = true`): the
                    // adapter `FNS` and pointer calls take.
                    if let Some(sh) = shapes.shaped.get(&f.entry) {
                        t.push_str(&shaped_adapter("a_", f.entry, *sh, "f_"));
                    }
                    t.push('\n');
                    out.push((f.entry, t));
                    soft.standins += 1;
                    continue;
                }
                if shapes.callee_hole.contains_key(&f.entry) {
                    soft.callee_holes += 1;
                }
                let print = |holes: &Holes, soft: &mut Soft| {
                    let mut p = FnPrinter {
                        ctx: &c.ctx,
                        f,
                        all: &all,
                        sums: &c.sums,
                        takers: &takers,
                        passed_by: &passed_by,
                        gives_by: &gives_by,
                        flag_gives: &flag_gives,
                        jumps: &jumps,
                        shapes: &shapes.shaped,
                        me: shapes
                            .shaped
                            .get(&f.entry)
                            .copied()
                            .filter(|_| check.is_none()),
                        holes,
                        found: Vec::new(),
                        soft,
                        labels: f.blocks.keys().enumerate().map(|(i, &k)| (k, i)).collect(),
                        in_region: Vec::new(),
                        rest_from: 0,
                        unguard: Vec::new(),
                        blind: Vec::new(),
                        quiet: Vec::new(),
                        scrutinee: None,
                        region: None,
                        outs: None,
                        edges: None,
                        frame: c.frames.get(&f.entry),
                        locals: c
                            .frames
                            .get(&f.entry)
                            .map(|fr| fr.locals(&lent_types.spans(lends, f.entry, field_types)))
                            .unwrap_or_default(),
                        lends,
                        stack_params: &stack_params,
                        lent_types,
                        exit_i: None,
                        cur: f.entry,
                        globals: &globals,
                        rom_data: &rom_data,
                        args: &args,
                        dense: &dense_at,
                        ids: &dense_ids_map,
                        heap: &heap,
                        psr: psr_fns.place(f.entry),
                        starts: narrow::Starts::new(),
                        align_in: align_in.get(&f.entry).copied().unwrap_or(aligned::NONE),
                        zstarts: BTreeMap::new(),
                        aligned_loads: BTreeSet::new(),
                        lr_ret: lr_ret.contains(&f.entry),
                        dead: BTreeMap::new(),
                        live_in: BTreeMap::new(),
                        divs: BTreeMap::new(),
                        field_in: FieldFacts::default(),
                        local: BTreeMap::new(),
                        bound: Default::default(),
                        fors: BTreeMap::new(),
                        steps: BTreeMap::new(),
                        top_fors: BTreeMap::new(),
                        ptr_cands: Vec::new(),
                        ptr_steps: BTreeMap::new(),
                        ptr_reads: BTreeMap::new(),
                        ptr_rounds: BTreeMap::new(),
                        first_lets: BTreeSet::new(),
                        tail_for: false,
                        banked: BTreeMap::new(),
                        field_at: BTreeMap::new(),
                        field_idx: BTreeMap::new(),
                        elem_addr: BTreeMap::new(),
                        inl: Vec::new(),
                        links: Vec::new(),
                        uses_now: Vec::new(),
                        frameless: false,
                        sp_exact: sp_exact.set.contains(&f.entry),
                        ram_writes: &ram_writes,
                        load_values: BTreeMap::new(),
                        arg_sums: BTreeMap::new(),
                        named_writes: BTreeMap::new(),
                        reg_fams: BTreeMap::new(),
                        ways_in: None,
                        printed: BTreeSet::new(),
                        fall: None,
                        tail_edge: false,
                        loops: Vec::new(),
                        join_depth: 0,
                        suffixes: BTreeMap::new(),
                        direct: None,
                        block_direct: None,
                        mark: None,
                        open_mark: None,
                        restoring: false,
                        helpers: &helper_pats,
                        helper_texts: &helper_texts,
                        helper_at: BTreeMap::new(),
                    };
                    let text = p.print(c.sums.get(f.entry));
                    // Its pure regions, as printed: a dead write uses nothing.
                    p.soft.clones.func(ci, f.entry, &f.blocks, &p.dead);
                    (text, p.found)
                };
                let (text, found) = match check {
                    None => print(holes, &mut soft),
                    Some(chk) => {
                        let (t, found) = fn_check_texts(
                            f.entry,
                            chk,
                            holes,
                            &synthetic,
                            check_shapes.as_ref().and_then(|s| s.get(&f.entry)).copied(),
                            c.sums.get(f.entry),
                            cut_stack.get(&f.entry).map_or(&[], Vec::as_slice),
                            &print,
                            &mut soft,
                        );
                        soft.standins += 1;
                        (t, found)
                    }
                };
                if found.is_empty() {
                    out.push((f.entry, text));
                } else {
                    let mut t = String::new();
                    for h in &found {
                        writeln!(
                            t,
                            "compile_error!(\"{}\");",
                            h.to_string().replace('"', "'")
                        )
                        .unwrap();
                    }
                    out.push((f.entry, t));
                    hard.extend(found);
                }
            }
            (out, hard, soft)
        };
        // Indexed collection keeps every function, diagnostic and metric
        // in serial print order regardless of work stealing.
        const BATCH: usize = 16;
        let batches: Vec<_> = c
            .funcs
            .par_chunks(BATCH)
            .map(|fs| print_batch(fs, fields::Joined::new()))
            .collect();
        for (fs, mut batch) in c.funcs.chunks(BATCH).zip(batches) {
            // Joined field accessors pick their name on first use. A
            // collision across batches needs the earlier names in scope.
            if fields::conflicts(&soft.joined, &batch.2.joined) {
                batch = print_batch(fs, std::mem::take(&mut soft.joined));
            }
            out.extend(batch.0);
            hard.extend(batch.1);
            soft.merge(batch.2);
        }
    }
    timed("print functions");
    // The protos file's prototypes and the stand-ins in their
    // prototype's shape (native/lift-proto-overrides): asked for, so a
    // refusal fails the lift.
    for (&k, why) in &shapes.refused {
        let what = if holes.proto_overrides.contains_key(&k) {
            "the protos file's prototype"
        } else if holes.standin_protos.contains(&k) && holes.standins.contains_key(&k) {
            "the stand-in's prototype (proto = true)"
        } else {
            continue;
        };
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: format!("{what} is refused, where the summaries prove it wrong: {why}"),
        });
    }
    for &k in holes.proto_overrides.keys().filter(|k| !all.contains(k)) {
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: "the protos file's prototype matches no function".into(),
        });
    }
    for &k in holes
        .standin_protos
        .iter()
        .filter(|k| holes.standins.contains_key(k) && !holes.protos.contains_key(k))
    {
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: "the stand-in says proto = true, but no names file or protos file gives its function a prototype".into(),
        });
    }
    for k in holes.standins.keys().filter(|k| !all.contains(k)) {
        hard.push(Hole {
            func: *k,
            at: *k,
            kind: HoleKind::HolesFile,
            what: "the holes file's stand-in matches no function".into(),
        });
    }
    for &k in holes.cuts.keys().chain(&holes.cut_want) {
        let what = if !all.contains(&k) {
            "the mod's cut matches no function"
        } else if holes.standins.contains_key(&k) && !synthetic.contains(&k) {
            // A checked cut is the check's replacement (`fn_check_texts`).
            "the mod's cut is of a function the holes file replaces: cut the lift only"
        } else {
            continue;
        };
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: what.into(),
        });
    }
    for (&f, (code, _)) in &holes.standins {
        for &k in takers
            .iter()
            .filter(|k| code.contains(&format!("f_{k:08x}(")))
        {
            hard.push(Hole {
                func: f,
                at: f,
                kind: HoleKind::HolesFile,
                what: format!("the stand-in calls f_{k:08x}, which takes r4-r11 from its callers and stops the program when called so"),
            });
        }
    }
    for (&k, (sites, _)) in &holes.takes {
        for &at in sites.iter().filter(|&&at| !soft.passes.contains(&(at, k))) {
            hard.push(Hole {
                func: k,
                at,
                kind: HoleKind::HolesFile,
                what: "the holes file's takes matches no indirect call (printed through call_fn) to a function that takes one of r4-r11 from its callers".into(),
            });
        }
        // One with no sites names a function only jumped into: stale if
        // the function takes nothing.
        if sites.is_empty() && !takers.contains(&k) {
            hard.push(Hole {
                func: k,
                at: k,
                kind: HoleKind::HolesFile,
                what: "the holes file's takes, with no sites, names a function that takes none of r4-r11 from its callers".into(),
            });
        }
    }
    // A jump into another context's function passes every register, and
    // the jumper takes from its callers what the target reads as it came
    // (`Passing::foreign`, unit `native/ram-jump-passes-regs`; m4a's
    // SoundMain sets r4, r5, r6 and r8 itself before its jump into the
    // IWRAM mixer, WarioWare's sound driver's callers before 0x080efe6d's
    // into its routines). A register the target reads that the jumper's
    // summary didn't take (the passes above didn't settle) is a hole.
    for c in &codes {
        for (&f, s) in &c.sums.by_entry {
            if holes.standins.contains_key(&f) {
                continue;
            }
            for (&k, &m) in &s.foreign {
                let Some(t) = codes
                    .iter()
                    .find_map(|o| o.sums.get(k))
                    .filter(|_| !holes.standins.contains_key(&k))
                else {
                    continue;
                };
                let missed = t.takes & m & !passing.foreign.get(&k).copied().unwrap_or(0);
                if missed != 0 {
                    let regs: Vec<String> = (4..12)
                        .filter(|r| missed & 1 << (r - 4) != 0)
                        .map(|r| format!("r{r}"))
                        .collect();
                    hard.push(Hole {
                        func: f,
                        at: f,
                        kind: HoleKind::Takes,
                        what: format!(
                            "a jump into {k:#010x}, another code context's, with {} as they came, which {k:#010x} reads at entry",
                            regs.join(", ")
                        ),
                    });
                }
            }
        }
    }
    if holes.holes_only {
        return Lifted {
            files: Vec::new(),
            report: format!(
                "gbaa-lift: {name}: {} functions; {} hard holes (--holes-only)\n",
                fns.len(),
                hard.len()
            ),
            holes: hard,
            metrics: Metrics::default(),
            cut_texts: BTreeMap::new(),
            dense_words: BTreeMap::new(),
            touches: std::mem::take(&mut soft.touches),
            spans,
            pc_table: String::new(),
            clones: String::new(),
        };
    }
    fns.sort_unstable();
    timed("validate");
    let entries_extra = one_entry(&mut out, &soft.entries, &reach, &holes.fn_names);
    // Functions that can't exit return no `Result` (unit
    // `native/lift-no-exit-result`); a stand-in's and a checked
    // function's text is the holes file's or the check's, so they keep it.
    let forced: BTreeSet<u32> = holes
        .standins
        .keys()
        .chain(holes.fn_check.keys())
        .copied()
        .collect();
    let printed = out.len();
    let never = cannot_exit(&out, &forced);
    no_result(&mut out, &never);
    // Pointer parameters typed in their signatures (unit
    // `native/lift-pointer-signatures`): not a stand-in's or a checked
    // function's, nor one a mod's cut calls (by key or name: the cut's
    // text is the mod's). Nor one a function being cut calls (`--cut`):
    // the cut is printed as the mod's build will call it
    // (native/cut-callee-shapes).
    timed("entry and result rewrites");
    let cutting: Vec<&str> = out
        .iter()
        .filter(|(k, _)| holes.cut_want.contains(k))
        .map(|(_, t)| t.as_str())
        .collect();
    let ref_skip: BTreeSet<u32> = forced
        .iter()
        .copied()
        .chain(out.iter().map(|o| o.0).filter(|k| {
            let name = holes.fn_names.get(k).map(|n| format!("{n}("));
            holes
                .cuts
                .values()
                .map(String::as_str)
                .chain(cutting.iter().copied())
                .any(|c| {
                    c.contains(&format!("f_{k:08x}"))
                        || name.as_ref().is_some_and(|n| c.contains(n))
                })
        }))
        .collect();
    ref_params::lift(&mut out, &ref_skip);
    timed("pointer parameter rewrites");
    // And results that hold a pointer, after the parameters (one it
    // typed counts as held).
    ref_results::lift(&mut out, &ref_skip);
    timed("pointer result rewrites");
    let plain = |k: u32| plain(&shapes.shaped, &never, k);
    let fns_reached: Vec<u32> = fns.iter().copied().filter(|k| reach.contains(k)).collect();
    let mut table = String::new();
    writeln!(
        table,
        "pub static FNS: [(u32, Fn); {}] = [",
        fns_reached.len()
    )
    .unwrap();
    for k in &fns_reached {
        writeln!(table, "    ({k:#010x}, {}),", plain(*k)).unwrap();
    }
    table.push_str("];\n");
    // The dense functions' entries by ID less one (native/fnref-dense);
    // empty, one line of wiring, at `--fn-ids rom`.
    let dense_fns: Vec<u32> = match holes.fn_ids_dense {
        true => dense.ids.keys().copied().collect(),
        false => Vec::new(),
    };
    writeln!(
        table,
        "\n/// By ID less one: the dense functions (`gbaa-lift --fn-ids dense`)."
    )
    .unwrap();
    match dense_fns.is_empty() {
        true => table.push_str("pub static DENSE: [Fn; 0] = [];\n"),
        false => {
            writeln!(table, "pub static DENSE: [Fn; {}] = [", dense_fns.len()).unwrap();
            for k in &dense_fns {
                writeln!(table, "    {},", plain(*k)).unwrap();
            }
            table.push_str("];\n");
        }
    }
    let n_funcs = fns.len();
    let mut main = String::new();
    main.push_str("// Generated by gbaa-lift (crates/codegen/src/native.rs). Don't edit; rerun `just lift`.\n");
    main.push_str("#![allow(unused_mut, unused_parens, unused_variables, unused_imports, unused_assignments, unreachable_code, unused_labels, non_snake_case, non_upper_case_globals, dead_code, long_running_const_eval, clippy::all)]\n\n");
    let mut pre = prelude(holes.layout);
    if !soft.rom_tables.is_empty() {
        pre.push_str(include_str!("prelude_rom_table.rs"));
    }
    for (on, flag) in [
        (holes.irq_at_waits, "IRQ_HOLD"),
        (holes.ime_at_waits, "IME_RELEASE"),
    ] {
        let set = format!("pub const {flag}: bool = true;");
        debug_assert!(pre.contains(&set));
        if on {
            pre = pre.replace(&set, &format!("pub const {flag}: bool = false;"));
        }
    }
    // The per-function check's build: functions checked, or helpers.
    let checking = !holes.fn_check.is_empty() || !holes.fn_check_helpers.is_empty();
    if checking {
        pre = fn_check_main(
            &pre,
            holes.fn_check.keys(),
            holes.fn_check_helpers.keys(),
            holes.fn_check_interp,
        );
    }
    main.push_str(&pre);
    main.push('\n');
    let ram_struct = globals.ram_struct(holes.layout, holes.plant_layout);
    main.push_str(&ram_struct);
    for &t in &soft.ref_tys {
        main.push_str(&heap.types[t].decl());
    }
    // ROM's objects as typed statics (native/rom-data-statics): data,
    // like the names files' types, so not in `lines`.
    let mut rom_statics = rom_data.decls(&holes.names);
    if !rom_statics.is_empty() {
        rom_statics.insert_str(0, "\n/// ROM's objects the computed loads read, as views of `ROM` typed by their width.\n");
    }
    let mut rom_lines = rom_statics.lines().count();
    main.push_str(&rom_statics);
    // The I/O registers the code names (native/lift-io-names): like the
    // names' constants, not lifted code, so not in `lines`.
    let mut io_consts = String::new();
    if !soft.io_regs.is_empty() {
        io_consts.push_str("\n/// The GBA's I/O registers the code reads and writes, by address (pret's `REG_*`).\n");
        for &r in crate::io_regs::REGS
            .iter()
            .filter(|r| soft.io_regs.contains(r.0))
        {
            writeln!(
                io_consts,
                "pub const {}: u32 = {:#010x};",
                crate::io_regs::ident(r.0),
                r.1
            )
            .unwrap();
        }
    }
    let io_lines = io_consts.lines().count();
    main.push_str(&io_consts);
    // The named values the code stores and compares (native/lift-value-
    // names): like the I/O registers' names, not lifted code.
    let mut value_consts = String::new();
    let value_names = soft.value_names.take();
    if !value_names.is_empty() {
        value_consts.push_str("\n/// The named values (the names files' `[values]`: the decomp's constants and enums) a field or global the code stores or compares takes.\n");
        for (n, x) in &value_names {
            writeln!(value_consts, "pub const {n}: u32 = {x};").unwrap();
        }
    }
    let io_lines = io_lines + value_consts.lines().count();
    main.push_str(&value_consts);
    writeln!(main, "\npub const NAME: &str = {name:?};").unwrap();
    writeln!(main, "pub const ENTRY: Fn = {};\n", plain(entry)).unwrap();
    let named =
        (holes.copies <= 1 && !(holes.fn_names.is_empty() && holes.names.is_empty())).then(|| {
            named::apply(
                &mut main,
                &ram_struct,
                &mut table,
                &mut out,
                &fns,
                &holes.fn_names,
                &holes.names,
            )
        });
    // The table views have their own namespace. Emit their declarations
    // after naming so they don't claim the bare u32 addresses used by cuts.
    if !soft.rom_tables.is_empty() {
        let start = main.len();
        main.push_str("\npub mod rom_tables {\n");
        for table in soft.rom_tables.values() {
            table.declare_table(&mut main);
        }
        main.push_str("}\n");
        rom_lines += main[start..].lines().count();
    }
    // The per-function check's RAM names (native/lift-mod-run-edit-report):
    // after the names pass, which would take its strings for words in use.
    if checking {
        main.push_str(&fn_check_names::table(&holes.names, holes.types.as_deref()));
    }
    // Each statement at its block's depth (native/lift-indent): the
    // pieces above carry fixed indents. Before the cut's base text is kept,
    // so a cut and its re-cut see the same text; a cut itself is left as
    // written.
    // And a source line's comment with nothing under it goes
    // ([`drop_bare_notes`]): last, over every pass's text.
    for (k, t) in out.iter_mut() {
        if !forced.contains(k) {
            *t = chains::apply(t);
        }
        *t = indent::reindent(t);
        if !forced.contains(k) {
            *t = drop_bare_notes(t);
        }
    }
    // A mod's cut (unit `native/lift-mod-cut`): the function's text as
    // lifted kept for `gbaa-lift --cut`, then the cut's in its place.
    timed("name functions");
    let cut_texts: BTreeMap<u32, String> = out
        .iter()
        .filter(|(k, _)| holes.cut_want.contains(k) || holes.cuts.contains_key(k))
        .filter(|(k, _)| !holes.fn_check.contains_key(k))
        // As the crate's src/ has it: no block markers (pc_marks).
        .map(|(k, t)| (*k, pc_marks::strip(t).0))
        .collect();
    let mut cut_in = 0;
    for (k, t) in out.iter_mut() {
        // A checked cut goes where the check's replacement left it room,
        // after the names pass as any cut (which would rename what the
        // cut calls by name: `pen_set_`).
        if let Some(c) = holes.cuts.get(k)
            && holes.fn_check.contains_key(k)
        {
            if let Ok(r) = cut::Replacement::of(c, *k) {
                *t = t.replacen(&cut_marker(*k), &r.text, 1);
            }
            continue;
        }
        if let Some(c) = holes.cuts.get(k) {
            *t = c.clone();
            if !t.ends_with('\n') {
                t.push('\n');
            }
            cut_in += 1;
        }
    }
    // The names files' types, declared: like the names' constants, not
    // lifted code, so not in `lines`.
    // The struct globals' structs (`ram_t`, printed with `Ram`) too.
    let mut type_lines = globals.structs().lines().count();
    if let Some(maps) = &holes.fields {
        let text = fields::module(&maps.types, &soft.joined);
        type_lines += text.lines().count();
        main.push_str(&text);
    }
    let plains: Vec<String> = fns_reached.iter().map(|&k| plain(k)).collect();
    let mut files = modules::split(main, table, &plains, &out, &holes.fn_srcs, holes.copies);
    // The helpers' bodies (native/lift-helper-match), a module of their
    // own the root takes in whole.
    if helper_pats
        .iter()
        .any(|p| p.generated.is_none() || soft.helpers.calls.contains_key(&p.spec.name))
    {
        let text = helpers::module(
            &helper_pats,
            &soft.helpers,
            holes.plant_helper,
            &holes.fn_check_helpers,
        );
        files.files[0].1.push_str("mod helpers;\nuse helpers::*;\n");
        files.wiring += 2 + 6;
        files.files.push(("helpers.rs".into(), text));
    }
    // The block markers out of the text, into `pcs.txt` (native/lift-pc-markers).
    let pc_table = pc_marks::strip_modules(&mut files.files);
    if dense_fns.is_empty() {
        // DENSE's blank line, comment and empty table.
        files.wiring += 3;
    }
    // The game's text, a module of its own (native/lift-text-editable):
    // data, so not in `lines`; the prelude patches the ROM with it.
    let text_module = texts.module();
    let text_lines = text_module.lines().count();
    files.files[0].1.push_str("mod text;\n");
    files.wiring += 1;
    files.files.push(("text.rs".into(), text_module));
    if checking {
        files
            .files
            .push(("fn_check.rs".into(), FN_CHECK_DRIVER.into()));
    }
    timed("split modules");
    let blocks: usize = codes
        .iter()
        .flat_map(|c| &c.funcs)
        .map(|f| f.blocks.len())
        .sum();
    writeln!(
        report,
        "gbaa-lift: {name}: {n_funcs} functions ({} from IWRAM copies), {blocks} blocks; {} hard holes, {} stand-ins; code discovery missed, descended from {} targets: {}",
        codes[1..].iter().map(|c| c.funcs.len()).sum::<usize>(),
        hard.len(),
        soft.standins,
        gaps.len(),
        gaps.iter().map(|k| format!("{k:#010x}")).collect::<Vec<_>>().join(" ")
    )
    .unwrap();
    for h in &hard {
        writeln!(report, "  {h}").unwrap();
    }
    writeln!(report, "{}", texts.report()).unwrap();
    writeln!(
        report,
        "instructions of RAM copies the code patches (a run of {} frames; native/lift-patched-iwram-loops): {}, run as the {} versions seen besides their own; {} that may leave their block, not run so{}",
        crate::patches::FRAMES,
        patch_count.0,
        patch_count.1,
        patch_count.2,
        if holes.patches_ignored {
            " (--patches-ignored: no run, each copy run as its ROM bytes)"
        } else {
            ""
        }
    )
    .unwrap();
    writeln!(
        report,
        "falls and jumps into another function's entry, run on with the caller's registers and flags: {}{}",
        soft.falls,
        if holes.fall_as_tail_call {
            " (--fall-as-tail-call: every one a tail call, r4-r12 and the flags zeroed)"
        } else {
            ""
        }
    )
    .unwrap();
    // What is left: those still returning one that the text says can't
    // exit (0 unless the rewrite missed one).
    let result_left = cannot_exit(&out, &forced)
        .into_iter()
        .filter(|k| out.iter().any(|(o, t)| o == k && returns_result(t, *k)))
        .count();
    writeln!(
        report,
        "functions that can't exit, themselves or through a callee, printed without Result<_, Exit> (native/lift-no-exit-result): {} of {printed}; still returning one: {result_left}",
        never.len()
    )
    .unwrap();
    writeln!(
        report,
        "bank_sp calls printed: {} ({} stores' or waits' left out, the bank already holding their sp; {} left out of frameless functions)",
        soft.bank_sp_calls, soft.banks_left_out, soft.banks_frameless
    )
    .unwrap();
    writeln!(
        report,
        "flag writes printed: {}, of which nothing reads {}{}",
        soft.flag_writes,
        soft.dead_flag_writes,
        if holes.keep_dead_writes {
            " (--keep-dead-writes: every write of a register or flag printed)"
        } else {
            ""
        }
    )
    .unwrap();
    writeln!(
        report,
        "register locals: {} writes printed, {} register values as lets of their own; \
         {} registers and flags taken at entries, {} functions taking one never read as it came; \
         {} functions' bodies in their plain entry, parameters by name, {} packing them into Regs::call",
        soft.reg_writes, soft.reg_lets, soft.unpacked, soft.unpacked_unread, soft.body_in_plain, soft.regs_call
    )
    .unwrap();
    writeln!(
        report,
        "value lets printed: {}, values printed inside their use: {}, lets named for what they hold: {}{}",
        soft.value_lets,
        soft.inlined,
        soft.lets_named,
        if holes.keep_temps {
            " (--keep-temps: every value its own let)"
        } else {
            ""
        }
    )
    .unwrap();
    writeln!(
        report,
        "loops printed as for: {}, as loop: {}{}",
        soft.loops_for,
        soft.loops_plain,
        if holes.no_for_loops {
            " (--no-for-loops: every loop a loop)"
        } else {
            ""
        }
    )
    .unwrap();
    if holes.irq_at_waits {
        writeln!(
            report,
            "--irq-at-waits: IRQs run at waits whatever the CPSR's I bit (stage A's old Game::cpsr)"
        )
        .unwrap();
    }
    if holes.ime_at_waits {
        writeln!(
            report,
            "--ime-at-waits: an IRQ pending when IME is set again waits for the next wait (the old IME)"
        )
        .unwrap();
    }
    writeln!(
        report,
        "parameters and results from the summaries: {} functions shaped; four registers for the {} whose summary has a hole and the {} whose parameters rest on a callee's run that stopped at a hole; read after a tail call by value: {{{}}}",
        shapes.shaped.len(),
        soft.summary_holes,
        soft.callee_holes,
        reg_list(shapes.by_value as u16)
    )
    .unwrap();
    for (f, c) in &shapes.callee_hole {
        writeln!(report, "  f_{f:08x}: through f_{c:08x}").unwrap();
    }
    // Prototype shapes (native/lift-signature-holes): those taken, and
    // each refused by name with why.
    writeln!(
        report,
        "parameters and results from the prototypes: {} functions of {} with one ({} of them with a summary hole); refused for {}, where the summaries prove the prototype wrong{}",
        shapes.from_proto.len(),
        holes.protos.len(),
        shapes
            .from_proto
            .iter()
            .filter(|k| codes.iter().any(|c| c.sums.get(**k).is_some_and(|s| !s.holes.is_empty())))
            .count(),
        shapes.refused.len(),
        match holes.plant_proto {
            Some(k) => format!("; --plant-proto: f_{k:08x} taken to return nothing"),
            None => String::new(),
        } + &holes
            .plant_protos
            .iter()
            .map(|k| format!("; --plant-protos: f_{k:08x}'s taken unchecked"))
            .collect::<String>()
    )
    .unwrap();
    for (f, why) in &shapes.refused {
        let name = holes.fn_names.get(f).map_or("", String::as_str);
        writeln!(report, "  prototype refused: f_{f:08x} {name}: {why}").unwrap();
    }
    report.push_str(&hole_causes(
        &codes,
        sum_shapes.as_ref().unwrap_or(&shapes),
        holes,
    ));
    if let Some(alone) = &sum_shapes {
        report.push_str(&proto_agreement(&alone.shaped, holes));
    }
    writeln!(
        report,
        "callee-saves not proven (soft: each function's r4-r11 and sp are its own locals): {}",
        soft.unproven.len()
    )
    .unwrap();
    for (f, why) in &soft.unproven {
        writeln!(report, "  f_{f:08x}: {why}").unwrap();
    }
    // The stack frames of the functions printed (a stand-in's isn't).
    let frames: Vec<&Frame> = codes
        .iter()
        .flat_map(|c| {
            c.funcs
                .iter()
                .filter(|f| !holes.standins.contains_key(&f.entry))
                .filter_map(|f| c.frames.get(&f.entry))
        })
        .collect();
    let slots: usize = frames.iter().map(|f| f.slots.len()).sum();
    let escaping: usize = frames.iter().map(|f| f.escaping()).sum();
    let by_kind = Kind::ALL
        .iter()
        .map(|&k| {
            let n: usize = frames
                .iter()
                .flat_map(|f| &f.slots)
                .filter(|s| s.escapes & k as u8 != 0)
                .count();
            format!("{} {n}", k.what())
        })
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        report,
        "stack frames (native/frame.rs): {slots} slots in {} functions with any, {escaping} of them escaping ({by_kind}); {} functions lose sp's offset; sp-relative accesses left in memory to slots that don't escape {}, that do {}, in the caller's frame {}",
        frames.iter().filter(|f| !f.slots.is_empty()).count(),
        frames.iter().filter(|f| f.lost).count(),
        soft.sp_slots[0],
        soft.sp_slots[1],
        soft.sp_slots[2],
    )
    .unwrap();
    {
        let (mut slots, mut fns, mut acc, mut borrowed, mut ptrs, mut objs) = (0, 0, 0, 0, 0, 0);
        for (c, l) in codes.iter().zip(&lends) {
            slots += l.lent.values().map(BTreeSet::len).sum::<usize>();
            objs += l.objects.values().map(Vec::len).sum::<usize>();
            fns += l.lent.len();
            acc += l.accesses(&c.frames);
            borrowed += l
                .borrowed
                .values()
                .map(|m| m.count_ones() as usize)
                .sum::<usize>();
            ptrs += l.pointers;
        }
        writeln!(
            report,
            "lent slots (native/lift-stack-arrays): {slots} escaping slots in {fns} functions lend their address only to borrowed parameters ({borrowed} of {ptrs} pointer parameters borrowed), {acc} sp-relative accesses to them; printed (native/lift-lent-print) as {objs} host locals, {} accesses through a Lent",
            soft.lent_accesses
        )
        .unwrap();
        let typed: usize = lent_types
            .iter()
            .map(|l| l.objects.values().map(BTreeMap::len).sum::<usize>())
            .sum();
        let untyped: usize = lent_types.iter().map(|l| l.untyped).sum();
        let params: usize = lent_types.iter().map(|l| l.params.len()).sum();
        writeln!(
            report,
            "lent locals typed (native/lift-stack-typed-locals): {typed} of {} host locals of their DWARF variable's type, {params} borrowed parameters of one; {untyped} left bytes",
            typed + untyped
        )
        .unwrap();
    }
    match (&fnrefs, &holes.skip_fn_flow) {
        (Some(f), _) => report.push_str(&f.0.report(&f.1, &f.2)),
        (None, why) => writeln!(
            report,
            "function addresses (native/fnref-flow): not followed, as the holes file says: {}",
            why.as_deref().unwrap_or("")
        )
        .unwrap(),
    }
    if fnrefs.is_some() {
        writeln!(
            report,
            "dense IDs (native/fnref-dense, --fn-ids {}): {} functions every address of which the flow proved, IDs 1 to {}: {} ROM words and {} constants in the code hold one{}; {} function words in ROM and code constants left as keys",
            if holes.fn_ids_dense { "dense" } else { "rom: the plan, not printed" },
            dense.ids.len(),
            dense.ids.len(),
            dense.words.len(),
            dense.at.len(),
            if dense.ids.is_empty() {
                String::new()
            } else {
                format!(
                    " ({})",
                    dense
                        .ids
                        .iter()
                        .map(|(k, id)| format!("f_{k:08x} {id}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
            dense.left,
        )
        .unwrap();
        let list: Vec<String> = static_keys
            .iter()
            .map(|(w, k)| {
                let o = rom_data.overlapping(*w, *w + 4).expect("in a static");
                format!("{w:#010x} f_{k:08x} in {}", o.name)
            })
            .collect();
        writeln!(
            report,
            "function words in ROM statics left as keys (native/rom-statics): {}{}{}",
            list.len(),
            if list.is_empty() { "" } else { ": " },
            list.join(", ")
        )
        .unwrap();
    }
    let list: Vec<String> = rom_left
        .iter()
        .map(|(at, lo, hi, w)| {
            let st = codes
                .iter()
                .find_map(|c| c.ctx.disc.rec.accesses.get(at))
                .map_or(0, |x| x.stride);
            format!("{at:#010x} u{} {lo:#010x}..={hi:#010x} by {st}", w * 8)
        })
        .collect();
    writeln!(
        report,
        "computed ROM loads no static holds (native/rom-statics; load_computed_rom counts those printed): {}{}{}",
        list.len(),
        if list.is_empty() { "" } else { ": " },
        list.join(", ")
    )
    .unwrap();
    writeln!(
        report,
        "indirect call arguments (native/indirect-call-args): {} of {} call_fn calls have a complete callee set, {} of them passing all of r0-r3; of the {} complete sets, {} have callees whose summaries read all four between them, {} a four-register callee (a summary hole, a stand-in)",
        soft.indirect_complete,
        soft.indirect,
        soft.indirect_four_complete,
        sets.len(),
        args.union_four,
        args.four_reg_callee,
    )
    .unwrap();
    writeln!(
        report,
        "registers by caller (native/metroid-entry-reads): {} functions take one of r4-r11 as it came, passed by each direct call and tail call{}; {} indirect calls pass them as the holes file says",
        soft.takers.len(),
        soft.takers
            .iter()
            .map(|&(k, m)| {
                let regs: Vec<String> = (4..12)
                    .filter(|r| m & 1 << (r - 4) != 0)
                    .map(|r| format!("r{r}"))
                    .collect();
                format!(" f_{k:08x} {}", regs.join(" "))
            })
            .collect::<Vec<_>>()
            .concat(),
        soft.passes.len(),
    )
    .unwrap();
    writeln!(
        report,
        "alignment from callers (native/lift-aligned-params): {} functions entered knowing low bits of a register 0; {} load rotates dropped by what a block starts knowing{}",
        align_in.len(),
        soft.rotates_by_flow.len(),
        match holes.plant_aligned {
            Some(k) => format!("; --plant-aligned: f_{k:08x} taken to be passed r0-r3 word-aligned"),
            None => String::new(),
        }
    )
    .unwrap();
    writeln!(
        report,
        "registers given back (native/lift-gives): {} functions give back one of r4-r11 they changed{}; {} direct calls take them",
        soft.givers.len(),
        soft.givers
            .iter()
            .map(|&(k, m)| {
                let regs: Vec<String> = (4..12)
                    .filter(|r| m & 1 << (r - 4) != 0)
                    .map(|r| format!("r{r}"))
                    .collect();
                format!(" f_{k:08x} {}", regs.join(" "))
            })
            .collect::<Vec<_>>()
            .concat(),
        soft.gives_taken,
    )
    .unwrap();
    writeln!(
        report,
        "flags given back (native/imperium-stops-302): {} functions give a caller the flags it reads after the call{}",
        flag_gives.len(),
        flag_gives
            .iter()
            .map(|(&k, &m)| {
                let fl: String = Flag::ALL
                    .into_iter()
                    .filter(|fl| m & 1 << fl.index() != 0)
                    .map(|fl| &flag(fl)[..1])
                    .collect();
                format!(" f_{k:08x} {}", fl.to_uppercase())
            })
            .collect::<String>(),
    )
    .unwrap();
    writeln!(
        report,
        "stack locals (native/frame-locals): {} slots in {} functions printed as Rust locals, {} loads and stores to them; {} calls write the locals to the frame first",
        soft.local_slots,
        soft.local_fns,
        soft.locals,
        frames.iter().map(|f| f.flush.len()).sum::<usize>(),
    )
    .unwrap();
    writeln!(
        report,
        "frames gone (native/lift-frame-gone): {} functions keep nothing of their frame in memory and print no sp arithmetic, {} of them still passing sp on (a callee's or a BIOS call's frame, bank_sp); {} more with no slot escaping keep their sp arithmetic to pass sp on as the guest has it, to code that may store a stack address outside the stack (which the native check holds to the guest's) or that runs on their frame (written to memory for it), {} print sp arithmetic for no such reason; {} stack locals left out, written and never read; {} functions return their entry lr{}",
        soft.frameless,
        soft.frameless_pass_sp,
        soft.sp_arith_exact,
        soft.sp_arith_unescaped,
        soft.locals_unread,
        soft.lr_returned.len(),
        soft.lr_returned
            .iter()
            .map(|k| format!(" {k:#010x}"))
            .collect::<String>(),
    )
    .unwrap();
    writeln!(
        report,
        "IRQ rule of exact sp (native/lift-frame-exact-irq-reach): {}; {} functions the IRQ wrappers reach need sp exactly themselves{}",
        if sp_exact.irq { "on" } else { "off" },
        sp_exact.holders.len(),
        sp_exact.holders
            .iter()
            .map(|(k, (why, way))| {
                let way: String = way.iter().map(|w| format!(" from {w:#010x}")).collect();
                format!("\n  {k:#010x}{way}: {why}")
            })
            .collect::<String>(),
    )
    .unwrap();
    if !soft.traps.is_empty() {
        let at: BTreeSet<u32> = soft.traps.iter().copied().collect();
        let at: Vec<String> = at.iter().map(|a| format!("{a:#010x}")).collect();
        writeln!(
            report,
            "compilers' traps (native/lift-undefined-insns): {} `udf`s the compiler ends a path with, known by their encoding alone; each is a panic naming it, not a hard hole (printed where its function has no hard hole, which is a `compile_error!` whole): {}",
            at.len(),
            at.join(" "),
        )
        .unwrap();
    }
    let left: Vec<String> = soft
        .pairs_left
        .iter()
        .map(|a| format!("{a:#010x}"))
        .collect();
    writeln!(
        report,
        "narrowing idioms (native/lift-narrowing-casts): {} printed as casts; {} of the guest's {} shift pairs still printed as two shifts, by their second shift{}{}",
        soft.narrowings.len(),
        left.len(),
        soft.shift_pairs.len(),
        if left.is_empty() { "" } else { ": " },
        left.join(" "),
    )
    .unwrap();
    let chains: Vec<String> = soft
        .mask_chains
        .iter()
        .map(|a| format!("{a:#010x}"))
        .collect();
    writeln!(
        report,
        "mask chains (native/lift-mask-fold): {} links of `&` or `|` with constants folded into the next one's mask; {} chains left, their inner link used once but a `let` (it reads what is written before its use), by the outer link's instruction{}{}",
        soft.masks_folded,
        chains.len(),
        if chains.is_empty() { "" } else { ": " },
        chains.join(" "),
    )
    .unwrap();
    let objs = |st| soft.access.get(&(st, Where::Object)).copied().unwrap_or(0);
    writeln!(
        report,
        "pointers into one global (native/ref-in-object): {} loads and {} stores through a computed address the value sets bound to one typed global; {} computed RAM accesses no one global explains (pointer arithmetic the types don't explain)",
        objs(false),
        objs(true),
        soft.unexplained,
    )
    .unwrap();
    let refs = |st| soft.access.get(&(st, Where::Ref)).copied().unwrap_or(0);
    writeln!(
        report,
        "heap pointers (native/ref-heap): {} loads and {} stores through a Ref<T>, {} types; {} accesses through an object's pointer no type explains (left as bytes; {} sites' objects may be in a static array); the run took {} rounds, {:.1} s{}",
        refs(false),
        refs(true),
        soft.ref_tys.len(),
        soft.ref_unexplained,
        heap.statics.len(),
        heap.rounds,
        heap.secs,
        if heap.unsettled { " and didn't settle: nothing typed" } else { "" },
    )
    .unwrap();
    if holes.fields.is_some() {
        writeln!(
            report,
            "named fields (native/lift-typed-access): {} accesses through a pointer the names files type print as a named field, {} as bytes inside one; {} of them as an element by a variable index (native/lift-index-names); {} values print as an element's or its field's address by name (native/lift-element-address)",
            soft.named_fields, soft.named_inside, soft.named_index, soft.elem_addrs.len(),
        )
        .unwrap();
        writeln!(
            report,
            "bitfields (native/lift-bitfields): {} writes print as set_bits or a struct global's setter, {} loads as a struct global's getter, {} accesses of several fields through their joined accessor, {} accesses holding bitfields name none (left as arithmetic)",
            soft.bitfield_sets, soft.bitfield_global_reads, soft.bitfield_joined, soft.bitfield_arith,
        )
        .unwrap();
    }
    for &at in holes.open_bus.keys() {
        if !soft.open_bus_printed.contains(&at) {
            let h = Hole {
                func: at,
                at,
                kind: HoleKind::HolesFile,
                what: "[[open_bus]]: no load printed there".into(),
            };
            writeln!(report, "  {h}").unwrap();
            hard.push(h);
        }
    }
    if let Some(k) = holes.plant_aligned
        && !all.contains(&k)
    {
        let h = Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: "--plant-aligned: no lifted function has that key".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    if let Some(at) = holes.plant_layout
        && !(holes.layout == globals::Layout::Packed && globals.starts_at(at))
    {
        let h = Hole {
            func: at,
            at,
            kind: HoleKind::HolesFile,
            what: "--plant-layout: not --layout packed, or no global starts there".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    if let Some(at) = holes.plant_div
        && !soft.planted_div
    {
        let h = Hole {
            func: at,
            at,
            kind: HoleKind::HolesFile,
            what: "--plant-div: no call of libgcc's division printed as / or % there".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    if let Some(at) = holes.plant_lent
        && !soft.planted_lent
    {
        let h = Hole {
            func: at,
            at,
            kind: HoleKind::HolesFile,
            what: "--plant-lent: no store through a borrowed parameter there".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    if let Some(at) = holes.plant_slot
        && !soft.planted_slot
    {
        let h = Hole {
            func: at,
            at,
            kind: HoleKind::HolesFile,
            what: "--plant-slot: no store to a stack local there".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    timed("report");
    let mut m = Metrics::default();
    let n = |x: usize| x as u64;
    // The prelude is hand-written, not lifted: its own metric, which may
    // rise with the evidence of why; `lines` (the lifted code, stand-ins
    // included) only goes down.
    let prelude = pre.lines().count();
    let all_lines: usize = files.files.iter().map(|(_, t)| t.lines().count()).sum();
    let const_lines = named.map_or(0, |n| n.const_lines);
    // The text comments ([`Holes::text`]) aren't lifted code either.
    let text_notes: usize = files
        .files
        .iter()
        .map(|(_, t)| {
            t.lines()
                .filter(|l| l.trim_start().starts_with(TEXT_NOTE))
                .count()
        })
        .sum();
    // Nor the register variables' comments ([`local_names`]).
    let local_notes: usize = files
        .files
        .iter()
        .map(|(_, t)| {
            t.lines()
                .filter(|l| l.trim_start().starts_with(local_names::LOCAL_NOTE))
                .count()
        })
        .sum();
    // Nor are the source lines' ([`Holes::lines`]).
    let line_notes: usize = files
        .files
        .iter()
        .map(|(_, t)| t.lines().filter(|l| is_line_note(l)).count())
        .sum();
    m.push(
        "lines",
        n(all_lines
            - files.wiring
            - prelude
            - const_lines
            - type_lines
            - rom_lines
            - io_lines
            - text_notes
            - local_notes
            - line_notes
            - text_lines),
    );
    // The integer casts the lifted functions print (native/lift-cast-types):
    // in the function modules ([`modules::is_module`]).
    let n_casts: usize = files
        .files
        .iter()
        .filter(|(p, _)| modules::is_module(p))
        .map(|(_, t)| casts::count(t))
        .sum();
    m.push("casts", n(n_casts));
    // Only where the names files give DWARF variables or prototypes.
    if holes.dwarf.is_some() {
        m.push("locals_named", n(soft.locals_named));
        m.push("regs_split", n(soft.regs_split));
        m.push("reg_webs_added", n(soft.reg_webs_added));
        m.push("reg_webs_typed", n(soft.reg_webs_typed));
        m.push("locals_noted", n(soft.locals_noted));
        m.push("params_folded", n(soft.params_folded));
    }
    m.push("io_named", soft.io_named);
    m.push("values_named", soft.values_named.get());
    m.push("io_unnamed", soft.io_unnamed);
    m.push("text_notes", n(text_notes));
    m.push("line_notes", n(line_notes));
    m.push("text_statics", n(texts.texts.len()));
    m.push("texts_left", n(texts.left.len()));
    m.push("lines_prelude", n(prelude));
    m.push("lines_types", n(type_lines));
    m.push("rom_statics", n(rom_data.len()));
    m.push("rom_refs", n(soft.rom_refs.len()));
    m.push("functions", n(n_funcs));
    m.push(
        "functions_iwram",
        n(codes[1..].iter().map(|c| c.funcs.len()).sum::<usize>()),
    );
    m.push("functions_lifted", n(n_funcs - soft.standins));
    // Library recognition (docs/native-stage-b.md, "Recognising the agb library") is parked:
    // nothing is recognised yet, and nothing replaced but the stand-ins.
    m.push("functions_recognised", 0);
    m.push("functions_unrecognised", n(n_funcs));
    m.push("functions_replaced", n(soft.standins));
    m.push("standins", n(soft.standins));
    m.push("functions_summary_hole", n(soft.summary_holes));
    m.push(
        "four_register_functions_without_summary_hole",
        n(soft.four_reg_clean),
    );
    m.push("callee_saves_unproven", n(soft.unproven.len()));
    m.push("hard_holes", n(hard.len()));
    // One entry per function (native/lift-one-entry): the entries the
    // lifted functions print beyond their one (an extended entry, an
    // adapter), and the guest pc set outside the prelude's `pc`, which
    // only the crate's `guest-pc` feature turns on.
    m.push("entries_beyond_one", n(entries_extra));
    // Functions that can't exit yet still return `Result<_, Exit>`
    // (native/lift-no-exit-result; barred at 0).
    m.push("functions_result_unneeded", n(result_left));
    m.push(
        "guest_pc_plain",
        n(out
            .iter()
            .map(|(_, t)| t.matches("guest_pc::set(").count())
            .sum()),
    );
    m.push("blocks", n(blocks));
    // Structured code (native/lift-structured): the functions and blocks
    // printed from the structuring plan, and their share in percent (no
    // bars: they should rise); those left in a `match b` (barred).
    let pct = |x: usize, of: usize| (x * 100).checked_div(of).unwrap_or(100) as u64;
    let (fs, fm) = (soft.fns_structured, soft.fns_match);
    let (bs, bm) = (soft.blocks_structured, soft.blocks_match);
    m.push("functions_structured", n(fs));
    m.push("functions_structured_pct", pct(fs, fs + fm));
    m.push("functions_in_match", n(fm));
    m.push("blocks_structured", n(bs));
    m.push("blocks_structured_pct", pct(bs, bs + bm));
    m.push("blocks_in_match", n(bm));
    // Compare trees on one value printed as a `match` (native/lift-switch-
    // match; no bar), the blocks they took in besides their first, and the
    // blocks with two or more such compares left as `if`s (barred).
    m.push("compare_trees_matched", n(soft.compare_trees));
    m.push("compare_tree_blocks", n(soft.compare_tree_blocks));
    m.push("compare_trees_left", n(soft.compare_trees_left));
    // Narrowing idioms (native/lift-narrowing-casts): the guest's shift
    // pairs still printed as two shifts (barred), and the narrowings
    // printed (no bar: they should rise).
    m.push("shift_pairs_left", n(soft.pairs_left.len()));
    m.push("narrowing_casts", n(soft.narrowings.len()));
    // Chains of `&` or `|` with constants (native/lift-mask-fold): the
    // links folded into one mask (no bar), and the chains left, each a
    // link whose inner link is used once but prints as a `let` (barred).
    m.push("masks_folded", soft.masks_folded);
    m.push("mask_chains", n(soft.mask_chains.len()));
    // Loads' rotates by their address's low bits still printed, the
    // address not proven aligned (native/lift-aligned-loads; barred).
    m.push("load_rotates_left", n(soft.rotates_left.len()));
    // Flag writes printed that nothing reads (native/lift-dead-writes):
    // none, but with --keep-dead-writes.
    m.push("dead_flag_writes", soft.dead_flag_writes);
    // `bank_sp` calls printed: one per run of stores at one sp
    // (native/lift-bank-sp-once).
    m.push("bank_sp_calls", soft.bank_sp_calls);
    // Frames gone (native/lift-frame-gone): functions printing sp
    // arithmetic though no slot of their frame escapes, and functions
    // returning a register that holds only their entry lr (both barred).
    m.push("sp_arith_unescaped", n(soft.sp_arith_unescaped));
    // Functions whose frame is in locals alone but keep their sp
    // arithmetic to pass sp on as the guest has it, to code that may
    // store a stack address outside the stack or that runs on their frame
    // (native/lift-frame-exact-narrow).
    m.push("sp_arith_exact", n(soft.sp_arith_exact));
    // The functions the IRQ wrappers reach that need sp exactly
    // themselves, each turning the IRQ rule on (barred, at 0 the rule is
    // off; native/lift-frame-exact-irq-reach).
    m.push("sp_irq_holders", n(sp_exact.holders.len()));
    m.push("lr_returned", n(soft.lr_returned.len()));
    // The `let`s of IR values printed (native/lift-inline-temps): a pure
    // value used once, or a constant, prints inside its use instead.
    m.push("value_lets", soft.value_lets);
    // Of those, the ones named for what they hold (native/lift-let-names).
    m.push("lets_named", n(soft.lets_named));
    // Of those, the ones declared `i32` (native/lift-signed-values).
    m.push("lets_signed", n(soft.lets_signed));
    // Pointer variables declared `Ref<T>` (native/lift-pointer-types; no
    // bar: they should rise), by where the type came from: the names
    // files' (`t::…`) and the heap runs' (proven); and the typed pointers
    // still made at a use, `Ref::<T>::new(…)` (barred).
    m.push("refs_bound_named", n(soft.refs_bound_named));
    m.push("refs_bound_proven", n(soft.refs_bound_proven));
    // Pointer types the lift proves from its parameters' accesses, with
    // no names file's type, scored against the prototypes' DWARF types
    // (native/lift-proven-pointer-types; no bars: a measurement).
    if let Some(t) = &holes.types {
        let p = proven_types::score(t, &soft.proven);
        m.push("proven_types_agree", n(p.agree));
        m.push("proven_types_disagree", n(p.disagree));
        m.push("proven_types_unproven", n(p.unproven));
    }
    // Register locals (native/lift-register-locals): writes of r0-r12's
    // mut locals printed (a value only its block reads is a `let`), and
    // functions whose entry unpacks a register or flag never read as it
    // came (bar 0).
    m.push("reg_local_writes", soft.reg_writes);
    m.push("unpacked_unread", n(soft.unpacked_unread));
    m.push("plain_entry_bodies", n(soft.body_in_plain));
    m.push("regs_call_entries", n(soft.regs_call));
    // Prototype shapes (native/lift-signature-holes): taken (no bar: it
    // should rise) and refused where the summaries prove one wrong.
    m.push("proto_shapes", n(shapes.from_proto.len()));
    m.push("proto_shapes_refused", n(shapes.refused.len()));
    // The `let`s nothing reads, and the sums still printed as
    // `add_with_carry(..).0` (native/lift-plain-arith): none.
    let text = || files.files.iter().map(|(_, t)| t.as_str());
    m.push("unread_lets", text().map(unread::unread_lets).sum());
    m.push("adc_sums", text().map(unread::adc_sums).sum());
    // Results (native/lift-returns-read): shaped functions giving back
    // more than one register, and the calls assigning such a tuple
    // (both barred; C gives back one value or none), the calls in the
    // function modules ([`modules::is_module`]), not the prelude's.
    m.push(
        "results_several",
        n(shapes
            .shaped
            .values()
            .filter(|sh| sh.results.count_ones() > 1)
            .count()),
    );
    m.push(
        "tuple_calls",
        files
            .files
            .iter()
            .filter(|(p, _)| modules::is_module(p))
            .map(|(_, t)| unread::tuple_calls(t))
            .sum(),
    );
    m.push("ref_new_at_use", text().map(ref_binds::at_use).sum());
    m.push("params_rebound", text().map(ref_params::rebound).sum());
    m.push("returns_addr", text().map(ref_results::returns_addr).sum());
    // Lent stack locals (native/lift-stack-typed-locals): those of their
    // DWARF variable's type (no bar: it should rise), and those left
    // bytes (barred).
    m.push(
        "lent_locals_typed",
        n(lent_types
            .iter()
            .map(|l| l.objects.values().map(BTreeMap::len).sum::<usize>())
            .sum()),
    );
    m.push(
        "lent_locals_untyped",
        n(lent_types.iter().map(|l| l.untyped).sum()),
    );
    // libgcc's division (native/lift-libgcc-div): the calls printed as
    // `/` or `%` (no bar: it should rise) and those left as calls (barred).
    m.push("libgcc_divisions", soft.divisions);
    m.push("libgcc_div_calls", soft.div_calls);
    // A field's address in a register, on its base (native/lift-field-base):
    // the accesses printed so (no bar: it should rise), and the `::to(` left.
    m.push("field_bases", soft.field_bases);
    m.push("ref_to_at_use", text().map(ref_binds::to_at_use).sum());
    // Structured loops (native/lift-for-loops): those printed as `for`
    // (no bar: it should rise) and the rest, as `loop` (barred).
    m.push("loops_for", soft.loops_for);
    m.push("loops_not_for", soft.loops_plain);
    // Indexing by a `for`'s variable (native/lift-for-index): the `for`s
    // whose body still multiplies or shifts it (barred), and the pointers
    // stepped beside it printed as the element they are (no bar).
    m.push("for_counter_arith", soft.for_counter_arith);
    m.push("for_stepped_elements", soft.ptrs_stepped);
    // Joins (native/lift-join-shape): the labelled blocks printed, where
    // the flow isn't an `if`, a `match` or a loop's, and the guest blocks
    // whose code printed more than once (both barred).
    m.push("labelled_blocks", soft.labelled_blocks);
    m.push("blocks_printed_again", soft.blocks_printed_again);
    // Arm values (native/lift-arm-values): labelled blocks printed as the
    // return after them or as an `if`'s other arm (no bar: they should
    // rise), and those left, by why (no bar: labelled_blocks is theirs).
    m.push("joins_to_return", soft.joins_to_return);
    m.push("joins_to_else", soft.joins_to_else);
    // A value chosen in each arm printed as the `if`'s or `match`'s
    // (readable/lift-arm-let-values): those printed (no bar: it should
    // rise) and those a check left (barred).
    m.push("arm_values", soft.arm_values.done);
    m.push("arm_values_left", soft.arm_values.left);
    m.push("collapsed_decls", soft.collapse.decls);
    m.push("collapsed_copies", soft.collapse.copies);
    for w in joins::Left::ALL {
        m.push(w.metric(), soft.joins_left.get(&w).copied().unwrap_or(0));
    }
    m.push_accesses(&soft.access);
    m.push("ram_globals", n(globals.0.len()));
    m.push("pointer_unexplained", soft.unexplained);
    m.push(
        "ref_accesses",
        soft.access.get(&(false, Where::Ref)).copied().unwrap_or(0)
            + soft.access.get(&(true, Where::Ref)).copied().unwrap_or(0),
    );
    m.push("ref_types", n(soft.ref_tys.len()));
    m.push("ref_unexplained", soft.ref_unexplained);
    m.push("named_field_accesses", soft.named_fields);
    m.push("named_inside_accesses", soft.named_inside);
    m.push("named_index_accesses", soft.named_index);
    m.push("named_element_addresses", n(soft.elem_addrs.len()));
    // Only a lift with types has it, and its bar: what the types leave.
    if holes.fields.is_some() {
        let unknown = |st| soft.access.get(&(st, Where::Unknown)).copied().unwrap_or(0);
        m.push(
            "computed_unknown_unnamed",
            unknown(false) + unknown(true) - soft.named_unknown,
        );
        m.push("bitfield_arith", soft.bitfield_arith);
        m.push("bitfield_joined", soft.bitfield_joined);
        m.push("bitfield_sets", soft.bitfield_sets);
    }
    m.push("sp_accesses_local_slot", soft.sp_slots[0]);
    m.push("sp_accesses_escaping_slot", soft.sp_slots[1]);
    m.push("sp_accesses_callers_frame", soft.sp_slots[2]);
    m.push("call_fn_calls", n(soft.indirect));
    m.push("call_fn_complete", n(soft.indirect_complete));
    m.push("call_fn_four_complete", n(soft.indirect_four_complete));
    m.push("jumps_by_value", n(soft.dyn_jumps));
    m.push("branches_on_raw_flags", soft.raw_flag_branches);
    m.push("entry_lr_returns", n(soft.lr_returns));
    m.push("entry_lr_returns_call_fn", n(soft.lr_returns_call_fn));
    m.push("closed_tables", n(soft.closed_tables));
    m.push("tables_by_case", n(soft.tables_by_case));
    if let Some(f) = &fnrefs {
        let fn_proven = f.1.keys().filter(|w| f.0.proven(**w)).count();
        m.push("fn_words_proven", n(fn_proven));
        m.push("fn_words_not_proven", n(f.1.len() - fn_proven));
        m.push("fn_ids_dense", n(dense.ids.len()));
        m.push("fn_keys_left", dense.left);
        m.push("rom_static_fn_keys", n(static_keys.len()));
    }
    // Only a lift with names has them (native/lift-data-names-inline):
    // the data constants named, and those inside a named datum left as
    // numbers (barred).
    if let Some(d) = named {
        m.push("data_constants_named", n(d.constants));
        m.push("data_constants_unnamed", n(d.unnamed));
    }
    m.push("gap_targets", n(gaps.len()));
    writeln!(
        report,
        "modules (native/modules.rs): {} files under src/, the largest {} lines{}",
        files.files.len(),
        files
            .files
            .iter()
            .map(|(_, t)| t.lines().count())
            .max()
            .unwrap_or(0),
        if holes.copies > 1 {
            format!(
                " (--copies {}: a synthetic lift, not the program)",
                holes.copies
            )
        } else {
            String::new()
        }
    )
    .unwrap();
    if let Some(n) = named {
        writeln!(report, "{}", n.line()).unwrap();
    }
    if cut_in != 0 {
        writeln!(
            report,
            "a mod's cut (gbaa-lift --replace's [[cut]]): {cut_in} functions printed as the mod has them"
        )
        .unwrap();
    }
    if let Some(l) = typed_line {
        writeln!(report, "{l}").unwrap();
    }
    // The repeated pure regions over every printed function
    // (readable/lift-clone-count, [`clones`]): the top in the report, all
    // of them in clones.txt.
    timed("metrics");
    let clone_list = std::mem::take(&mut soft.clones).finish();
    report.push_str(&clones::report(&clone_list, &holes.fn_names, 20, 6));
    report.push_str(&helpers::report(
        &helper_pats,
        &soft.helpers,
        &holes.fn_names,
    ));
    let clones = clones::list(&clone_list, &holes.fn_names);
    writeln!(
        report,
        "metrics (`name value`; bars: crates/codegen/lift-check.toml):"
    )
    .unwrap();
    report.push_str(&m.lines());
    timed("clones");
    Lifted {
        files: files.files,
        holes: hard,
        report,
        metrics: m,
        cut_texts,
        dense_words: match holes.fn_ids_dense {
            true => dense.words,
            false => BTreeMap::new(),
        },
        touches: soft.touches,
        spans,
        pc_table,
        clones,
    }
}
