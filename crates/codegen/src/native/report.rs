//! The lift's report: [`Soft`], the counts each printed function adds to,
//! and the texts on what caused each hole and which prototypes agree.

use super::*;

/// A region printed as a helper's call ([`FnPrinter::helper_at`]): the
/// pattern's index, the inputs, the site's first instruction, and
/// whether an earlier call's value (its one input) stands for it.
pub(super) type HelperCall = (usize, Vec<ValueId>, u32, bool);

/// The helpers' patterns by their texts ([`helpers::Pattern`]): exact,
/// and masked (a near miss's).
#[derive(Default)]
pub(super) struct HelperTexts {
    pub(super) exact: BTreeMap<String, usize>,
    pub(super) masked: BTreeMap<String, Vec<usize>>,
}

#[derive(Default)]
pub(super) struct Soft {
    /// Each resolved RAM access, with [`Holes::find_touches`].
    pub(super) touches: Vec<find_field::Touch>,
    /// The printed functions' pure regions (readable/lift-clone-count).
    pub(super) clones: clones::Count,
    /// The helpers' calls, near misses and matches left ([`helpers`]).
    pub(super) helpers: helpers::Tally,
    /// Each printed function's entries ([`one_entry`]).
    pub(super) entries: BTreeMap<u32, Entries>,
    /// Loads (false) and stores (true) by where their address is.
    pub(super) access: BTreeMap<(bool, Where), u64>,
    /// The sp-relative ones left in memory: to slots that don't escape
    /// (none should be: they are locals), to slots that do, and to the
    /// caller's frame.
    pub(super) sp_slots: [u64; 3],
    /// Loads and stores printed as a stack local's.
    pub(super) locals: u64,
    /// Computed RAM accesses no one global explains (native/ref-in-object).
    pub(super) unexplained: u64,
    /// Accesses through a heap object's pointer no type explains
    /// (native/ref-heap).
    pub(super) ref_unexplained: u64,
    /// Typed accesses through a field's address printed on its object's
    /// start: a register holding it ([`field_base`]), or a constant.
    pub(super) field_bases: u64,
    /// The heap's types the printed accesses use.
    pub(super) ref_tys: BTreeSet<usize>,
    /// Accesses printed through a pointer the names files type
    /// (native/lift-typed-access): as a named field, and as bytes inside
    /// one (`.field::<uN>(off)`).
    pub(super) named_fields: u64,
    pub(super) named_inside: u64,
    /// Of those, the ones printed as an element by a variable index
    /// (native/lift-index-names).
    pub(super) named_index: u64,
    /// Bitfield writes printed as `set_bits` (native/lift-bitfields), or
    /// as a struct global's setter (native/lift-global-bitfields).
    pub(super) bitfield_sets: u64,
    /// Loads of a struct global's bitfield printed as its getter
    /// (native/lift-global-bitfields).
    pub(super) bitfield_global_reads: u64,
    /// Accesses holding bitfields through a typed pointer that name none.
    pub(super) bitfield_arith: u64,
    /// Accesses holding several fields, bitfields among them, printed
    /// through an accessor named for them all ([`fields::joined_pointer`]).
    pub(super) bitfield_joined: u64,
    /// Those accessors.
    pub(super) joined: fields::Joined,
    /// Those of them the value sets don't bound (`computed_unknown`).
    pub(super) named_unknown: u64,
    /// Stack locals, and the functions with any.
    pub(super) local_slots: usize,
    pub(super) local_fns: usize,
    /// Functions with nothing of their frame in memory
    /// ([`Frame::in_locals`]; native/lift-frame-gone), which print no sp
    /// arithmetic; those of them whose printed code still passes sp on
    /// (to a callee, a BIOS call, `bank_sp`); the functions that print sp
    /// arithmetic though no slot of theirs escapes (barred); and those
    /// that return a register holding only their entry lr (barred).
    pub(super) frameless: usize,
    pub(super) frameless_pass_sp: usize,
    pub(super) sp_arith_unescaped: usize,
    /// Functions no slot of whose frame escapes that print sp arithmetic
    /// to pass sp on exactly ([`exact_sp`]).
    pub(super) sp_arith_exact: usize,
    pub(super) lr_returned: Vec<u32>,
    /// Stack locals left out: written, never read (a callee-saved
    /// register's or lr's save whose restore nothing reads).
    pub(super) locals_unread: usize,
    /// The `--plant-slot` store printed.
    pub(super) planted_slot: bool,
    /// The `--plant-lent` store printed.
    pub(super) planted_lent: bool,
    /// The `--plant-div` division printed.
    pub(super) planted_div: bool,
    /// Calls of libgcc's division (by their names-file symbol,
    /// [`division_of`]) printed as `/` or `%`, and those left as calls
    /// (native/lift-libgcc-div).
    pub(super) divisions: u64,
    pub(super) div_calls: u64,
    /// The loads and stores printed through a borrowed parameter, a
    /// `Lent`'s (native/lift-lent-print).
    pub(super) lent_accesses: usize,
    /// The holes file's `[[open_bus]]` loads printed.
    pub(super) open_bus_printed: BTreeSet<u32>,
    /// Conditions resting on a raw flag ([`cond::raw`]).
    pub(super) raw_flag_branches: u64,
    /// Lifted functions whose summary has a hole, or that have none.
    pub(super) summary_holes: usize,
    /// Lifted functions taking and returning all of r0-r3 whose summary
    /// has no hole (stage A printed every function so).
    pub(super) four_reg_clean: usize,
    /// Lifted functions with a clean summary whose parameters rest on a
    /// callee's run that stopped at a hole ([`Shapes::callee_hole`]).
    pub(super) callee_holes: usize,
    pub(super) indirect: usize,
    /// Those with a complete callee set, and of them those passing all
    /// of r0-r3 still.
    pub(super) indirect_complete: usize,
    pub(super) indirect_four_complete: usize,
    /// The holes file's `[[takes]]` printed: (the indirect call, the
    /// function it passes r4-r11 to).
    pub(super) passes: BTreeSet<(u32, u32)>,
    /// The functions that take one of r4-r11 from their callers.
    pub(super) takers: Vec<(u32, u8)>,
    /// The functions that give one of r4-r11 back to their callers
    /// ([`Summary::gives`]), and the calls printed that take them.
    pub(super) givers: Vec<(u32, u8)>,
    pub(super) gives_taken: usize,
    pub(super) dyn_jumps: usize,
    /// Jumps by value to the entry lr printed as a plain return, and those
    /// still through `call_fn`, the entry lr not proven `RET`
    /// ([`lr_entries`]).
    pub(super) lr_returns: usize,
    pub(super) lr_returns_call_fn: usize,
    /// Indirect jumps through a closed table ([`closed_jump`]), printed
    /// with no return and no `call_fn` arm; and those of them matched on
    /// their cases' indices ([`FnPrinter::table_cases`]).
    pub(super) closed_tables: usize,
    pub(super) tables_by_case: usize,
    /// Falls and jumps into another function's entry, printed through its
    /// extended entry.
    pub(super) falls: usize,
    pub(super) standins: usize,
    /// The compilers' traps planned as a stop of the game, by address
    /// (printed so unless the function has a hard hole).
    pub(super) traps: Vec<u32>,
    /// Functions whose callee-saves the summaries don't prove, and why.
    pub(super) unproven: Vec<(u32, String)>,
    /// Functions printed from the structuring plan ([`crate::plan`]), and
    /// the rest (a whole `loop { match b }`); blocks printed as structured
    /// code, and those left as a match's arms (a v1 function's, or an
    /// irreducible region's).
    pub(super) fns_structured: usize,
    pub(super) fns_match: usize,
    pub(super) blocks_structured: usize,
    pub(super) blocks_match: usize,
    /// The guest's shift pairs in printed blocks, by their second
    /// shift's address ([`narrow::guest_pairs`]), and of them those whose
    /// second shift still printed as one (not as a narrowing, nor folded
    /// to a constant or left unused); every narrowing printed, by
    /// (function, block, inst).
    pub(super) shift_pairs: BTreeSet<u32>,
    pub(super) pairs_left: BTreeSet<u32>,
    /// The word loads from a ROM static that holds ROM data pointers, by
    /// address: each may load a pointer into ROM (a `RomRef` in the
    /// design, a guest address here; native/rom-statics).
    pub(super) rom_refs: BTreeSet<u32>,
    /// Named views needed by indexed ROM reads, by guest address.
    pub(super) rom_tables: BTreeMap<u32, rom_data::RomObj>,
    pub(super) narrowings: BTreeSet<(u32, u32, usize)>,
    /// Chains of `&` (or of `|`) with constants printed as one mask
    /// (native/lift-mask-fold): the links folded away, and the chains
    /// left, by the guest address of their outer link's instruction: its
    /// inner link is used once but a `let` (it reads what is written
    /// before its use). A link used again isn't a chain: it stays a value
    /// of its own.
    pub(super) masks_folded: u64,
    pub(super) mask_chains: BTreeSet<u32>,
    /// Values printed as an element's (or its field's) address by name
    /// (native/lift-element-address): (function, block, inst).
    pub(super) elem_addrs: BTreeSet<(u32, u32, usize)>,
    /// A load's rotate by its address's low bits still printed
    /// ([`aligned`]).
    pub(super) rotates_left: BTreeSet<(u32, u32, usize)>,
    /// Of the rotates dropped, those only the registers' facts at the
    /// block's start prove (its callers', earlier blocks'; native/lift-aligned-params).
    pub(super) rotates_by_flow: BTreeSet<(u32, u32, usize)>,
    /// Flag writes printed, and of them those nothing reads
    /// ([`FnPrinter::dead_writes`]: none but with `--keep-dead-writes`).
    pub(super) flag_writes: u64,
    pub(super) dead_flag_writes: u64,
    /// Compare trees printed as a `match` ([`switch`]), the blocks they
    /// took in besides their first, and the blocks with two or more
    /// compares of one value against a constant left as `if`s.
    pub(super) compare_trees: usize,
    pub(super) compare_tree_blocks: usize,
    pub(super) compare_trees_left: usize,
    /// `bank_sp` calls printed (before a store, a wait, a halt), and the
    /// stores' left out as the bank already held sp
    /// ([`FnPrinter::redundant_banks`]), and those left out of frameless
    /// functions ([`FnPrinter::needs_bank`]).
    pub(super) bank_sp_calls: u64,
    pub(super) banks_left_out: u64,
    pub(super) banks_frameless: u64,
    /// I/O registers the printed accesses name (`native/lift-io-names`),
    /// declared in `main.rs`; constant-address I/O accesses printed by a
    /// register's name, and those no register holds (left as numbers).
    pub(super) io_regs: BTreeSet<&'static str>,
    pub(super) io_named: u64,
    pub(super) io_unnamed: u64,
    /// The named values (`[values]`; native/lift-value-names) a store or
    /// compare prints, declared in `main.rs` with their values; and how
    /// many constants printed as one (`value_names`).
    pub(super) value_names: std::cell::RefCell<BTreeMap<String, u32>>,
    pub(super) values_named: std::cell::Cell<u64>,
    /// The `let`s of IR values printed (`value_lets`), and the values
    /// printed inside their use instead ([`FnPrinter::inline`]).
    pub(super) value_lets: u64,
    pub(super) inlined: u64,
    /// Writes of r0-r12's locals printed (`reg_local_writes`), and the
    /// register values printed as `let`s of their own instead
    /// ([`live::block_local`]; native/lift-register-locals).
    pub(super) reg_writes: u64,
    pub(super) reg_lets: u64,
    /// Functions whose entry unpacks a register or flag their code never
    /// reads as it came (`unpacked_unread`; bar 0), and the registers and
    /// flags unpacked in all.
    pub(super) unpacked_unread: usize,
    pub(super) unpacked: u64,
    /// Functions whose body is in their plain entry, its parameters
    /// arguments by name ([`FnPrinter::entries`]).
    pub(super) body_in_plain: usize,
    /// DWARF variables and parameters whose register local or argument
    /// took the variable's name, and the variables left a comment
    /// ([`local_names`]).
    pub(super) locals_named: usize,
    /// Register locals split into their webs (readable/register-split).
    pub(super) regs_split: usize,
    /// Locals those splits added.
    pub(super) reg_webs_added: usize,
    /// Webs of them named for the type of the `Ref` they hold.
    pub(super) reg_webs_typed: usize,
    pub(super) locals_noted: usize,
    /// Parameters that took their copy's name ([`param_copies`]).
    pub(super) params_folded: usize,
    /// The `let vN` values named for what they hold ([`value_names`]).
    pub(super) lets_named: usize,
    /// The `let`s declared `i32` ([`signed`]).
    pub(super) lets_signed: usize,
    /// Pointer variables declared `Ref<T>` ([`ref_binds`]), by where
    /// their type came from: the names files', a heap run's.
    pub(super) refs_bound_named: usize,
    pub(super) refs_bound_proven: usize,
    /// Each function's accesses through its parameters
    /// ([`proven_types`]), where the names files give types.
    pub(super) proven: BTreeMap<u32, proven_types::Facts>,
    /// And those whose plain entry still packs its arguments into
    /// [`Regs::call`] for `x_` (barred): what they take as they came is
    /// more than those (a flag, r4-r12, an lr not proven `RET`).
    pub(super) regs_call: usize,
    /// The structured loops printed as `for` ([`FnPrinter::find_fors`])
    /// and as `loop`.
    pub(super) loops_for: u64,
    pub(super) loops_plain: u64,
    /// The `for`s whose body still multiplies or shifts the variable
    /// (barred), and the pointers stepped beside one printed as the
    /// element they are (no bar; native/lift-for-index).
    pub(super) for_counter_arith: u64,
    pub(super) ptrs_stepped: u64,
    /// Labelled blocks printed (a `break` leaves each), and the times a
    /// guest block's code printed again where it had printed already
    /// (unit `native/lift-join-shape`).
    pub(super) labelled_blocks: u64,
    pub(super) blocks_printed_again: u64,
    /// Labelled blocks printed without one: their breaks the return the
    /// code after them is, or their code an `if`'s other arm; those left,
    /// by why (native/lift-arm-values).
    pub(super) joins_to_return: u64,
    pub(super) joins_to_else: u64,
    pub(super) joins_left: BTreeMap<joins::Left, u64>,
    /// `if`s and `match`es printed as their arms' value, and those a
    /// check left (readable/lift-arm-let-values).
    pub(super) arm_values: arm_values::Count,
    /// Declarations moved to their first write and copies folded
    /// (readable/collapse-assign).
    pub(super) collapse: collapse::Count,
}

impl Soft {
    /// Fold one batch in print order. Destructure exhaustively so a new
    /// metric must also say how to combine its counts.
    pub(super) fn merge(&mut self, batch: Soft) {
        macro_rules! merge {
            (add: $($n:ident),*; extend: $($e:ident),*; flag: $($b:ident),*; custom: $($x:ident),*) => {
                let Soft {
                    $($n,)* $($e,)* $($b,)* $($x,)*
                } = batch;
                $(self.$n += $n;)*
                $(self.$e.extend($e);)*
                $(self.$b |= $b;)*
            };
        }
        merge! {
            add:
            locals, unexplained, ref_unexplained, field_bases, named_fields, named_inside,
            named_index, bitfield_sets, bitfield_global_reads, bitfield_arith, bitfield_joined,
            named_unknown, local_slots, local_fns, frameless, frameless_pass_sp,
            sp_arith_unescaped, sp_arith_exact, locals_unread, divisions, div_calls,
            lent_accesses, raw_flag_branches, summary_holes, four_reg_clean, callee_holes,
            indirect, indirect_complete, indirect_four_complete, gives_taken, dyn_jumps,
            lr_returns, lr_returns_call_fn, closed_tables, tables_by_case, falls, standins,
            fns_structured, fns_match, blocks_structured, blocks_match, masks_folded,
            flag_writes, dead_flag_writes, compare_trees, compare_tree_blocks,
            compare_trees_left, bank_sp_calls, banks_left_out, banks_frameless, io_named,
            io_unnamed, value_lets, inlined, reg_writes, reg_lets, unpacked_unread, unpacked,
            body_in_plain, locals_named, regs_split, reg_webs_added, reg_webs_typed,
            locals_noted, params_folded, lets_named, lets_signed, refs_bound_named,
            refs_bound_proven, regs_call, loops_for, loops_plain, for_counter_arith,
            ptrs_stepped, labelled_blocks, blocks_printed_again, joins_to_return, joins_to_else;
            extend:
            touches, entries, ref_tys, lr_returned, open_bus_printed, passes, takers, givers,
            traps, unproven, shift_pairs, pairs_left, rom_refs, rom_tables, narrowings,
            mask_chains, elem_addrs, rotates_left, rotates_by_flow, io_regs, proven;
            flag:
            planted_slot, planted_lent, planted_div;
            custom:
            clones, helpers, access, sp_slots, joined, value_names, values_named,
            joins_left, arm_values, collapse
        }
        self.clones.merge(clones);
        for (name, sites) in helpers.calls {
            self.helpers.calls.entry(name).or_default().extend(sites);
        }
        for (name, sites) in helpers.near {
            self.helpers.near.entry(name).or_default().extend(sites);
        }
        for (name, sites) in helpers.left {
            self.helpers.left.entry(name).or_default().extend(sites);
        }
        for (k, n) in access {
            *self.access.entry(k).or_default() += n;
        }
        for (k, n) in joins_left {
            *self.joins_left.entry(k).or_default() += n;
        }
        for (slot, n) in self.sp_slots.iter_mut().zip(sp_slots) {
            *slot += n;
        }
        self.joined.extend(joined);
        self.value_names.get_mut().extend(value_names.into_inner());
        *self.values_named.get_mut() += values_named.get();
        self.arm_values.done += arm_values.done;
        self.arm_values.left += arm_values.left;
        self.collapse.decls += collapse.decls;
        self.collapse.copies += collapse.copies;
    }
}

/// The report's table of why functions keep four registers without a
/// prototype (native/lift-signature-holes; `shapes` the summaries' alone):
/// each summary hole's kind (its
/// text with addresses and registers left out), by the functions that
/// have one of that kind, and those whose parameters rest on a callee's
/// hole or that a stand-in replaces.
pub(super) fn hole_causes(codes: &[Code], shapes: &Shapes, holes: &Holes) -> String {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut holey = 0;
    for c in codes {
        for f in &c.funcs {
            if holes.standins.contains_key(&f.entry) {
                continue;
            }
            let Some(s) = c.sums.get(f.entry) else {
                continue;
            };
            if s.holes.is_empty() {
                continue;
            }
            holey += 1;
            let mine: BTreeSet<String> = s.holes.iter().map(|h| hole_kind(h)).collect();
            for k in mine {
                *kinds.entry(k).or_default() += 1;
            }
        }
    }
    let mut t = format!(
        "summary holes by kind (a function counted once per kind it has): {holey} functions with one, {} whose parameters rest on a callee's, {} stand-ins\n",
        shapes.callee_hole.len(),
        holes.standins.len()
    );
    let mut v: Vec<(&String, &usize)> = kinds.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (k, n) in v {
        writeln!(t, "  {n:>6}  {k}").unwrap();
    }
    t
}

/// A summary hole's text with addresses, register numbers and the
/// counts after them left out: its kind.
fn hole_kind(h: &str) -> String {
    let mut out = String::new();
    let mut it = h.chars().peekable();
    while let Some(ch) = it.next() {
        if ch == '0' && it.peek() == Some(&'x') {
            it.next();
            while it.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                it.next();
            }
            out.push('…');
        } else if ch == 'r' && it.peek().is_some_and(|c| c.is_ascii_digit()) {
            while it.peek().is_some_and(|c| c.is_ascii_digit()) {
                it.next();
            }
            out.push_str("rN");
        } else if ch.is_ascii_digit() {
            while it.peek().is_some_and(|c| c.is_ascii_digit()) {
                it.next();
            }
            out.push('N');
        } else {
            out.push(ch);
        }
    }
    // Lists of registers or functions after a colon: one kind.
    match out.find(": rN") {
        Some(i) => out[..i + 4].to_string(),
        None => out,
    }
}

/// The summaries' shapes against the prototypes, where both speak: what
/// a game with no prototypes gets (native/lift-signature-holes).
pub(super) fn proto_agreement(alone: &BTreeMap<u32, Shape>, holes: &Holes) -> String {
    let (mut none, mut same, mut fewer, mut more, mut results) = (0, 0, 0, 0, 0);
    for (k, &(params, res)) in &holes.protos {
        let Some(sh) = alone.get(k) else {
            none += 1;
            continue;
        };
        if sh.params == params && sh.results == res {
            same += 1;
            continue;
        }
        if sh.params & !params != 0 {
            more += 1;
        } else if sh.params != params {
            fewer += 1;
        }
        if sh.results != res {
            results += 1;
        }
    }
    format!(
        "the summaries' shapes against the prototypes ({} with one): {none} no shape (a hole, a callee's, a stand-in); {same} the same; {fewer} fewer parameters (one the function never reads), {more} more; {results} other results (a register callers read or that is kept, against the prototype's value)\n",
        holes.protos.len()
    )
}
