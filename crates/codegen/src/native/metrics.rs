//! The lift's metrics and their bars (`native/lift-bars`;
//! `docs/native-stage-b.md`, "How every piece is checked").
//!
//! Every stage-B unit is checked by `just lift-check` staying green with a
//! metric moving: the lifter counts what it printed ([`Metrics`], `name
//! value` lines in `report.txt`), and `gbaa-lift --bars FILE` fails the
//! lift when any metric is over its bar ([`check`]). The bars are maxima,
//! one table per program in `crates/codegen/lift-check.toml`, and only
//! lowered. One exception: `lines_prelude` counts the prelude
//! (`native/prelude.rs`, hand-written runtime code in every lifted crate),
//! which may rise when a unit adds to it, its evidence saying how many
//! lines and why; `lines` counts everything else the lift writes but the
//! modules' wiring (`super::modules`), and only goes down.
//!
//! Memory accesses are split by how their address is known and by region,
//! so that a bar on one family means something:
//! - `const`: the address is a constant within its block (a literal, a
//!   pool word, arithmetic on them), by the region it is in, a byte
//!   access; one in RAM that is printed as a typed global's field
//!   (`super::globals`) is `ram_global` instead, which has no bar (it
//!   should rise), and `ram_globals` counts the globals;
//! - `sp`: sp-relative (the value-set analysis says it is the function's
//!   entry sp plus a constant);
//! - `computed`: anything else, by region where the value-set analysis
//!   bounds it to one, else `computed_unknown`; one in RAM the value sets
//!   bound to one typed global (`super::globals::Obj`) is `ram_object`
//!   instead (no bar: it should rise), and `pointer_unexplained` counts
//!   the computed RAM accesses that aren't (native/ref-in-object: they
//!   reach several globals, or one at a width not its element's). One
//!   the value sets don't bound but the heap's run types
//!   (`super::heap`, native/ref-heap) is a field through a `Ref<T>`,
//!   counted in `ref_accesses` (no bar: it should rise) with `ref_types`
//!   the types; `ref_unexplained` counts those through an object's
//!   pointer the types don't explain (left as bytes, in
//!   `computed_unknown` too).
//!   A load the value sets bound to ROM that reads one of ROM's typed
//!   statics (`super::rom_data`, native/rom-data-statics) indexes it:
//!   `load_rom_static` (no bar: it should rise), with `rom_statics` the
//!   statics, whose one-line declarations `lines` leaves out, as it does
//!   `lines_types` (data, not code). The rest stay `load_computed_rom`
//!   (the report lists them). Of the loads from a word static, `rom_refs`
//!   counts those whose static holds a pointer into ROM data (the soft
//!   hole of a `RomRef`, native/rom-statics; barred).
//!   One through a pointer the names files type (`super::fields`,
//!   native/lift-typed-access) prints as a named field over the same
//!   byte access, so it keeps its count here too: `named_field_accesses`
//!   (no bar: it should rise) and, where it lands inside a field,
//!   `named_inside_accesses`; of either, `named_index_accesses` (no
//!   bar) print as an element by a variable index (`.idx(i)`, `.add(i)`;
//!   native/lift-index-names). `named_element_addresses` (no bar) counts
//!   the values, not accesses, printed as an element's or its field's
//!   address by name (`.idx(i).addr()`, native/lift-element-address);
//!   `for_stepped_elements` (no bar) the pointers a `for` steps beside its
//!   variable printed as the element they are, and `for_counter_arith`
//!   (barred) the `for`s whose body still multiplies or shifts the
//!   variable (native/lift-for-index). A lift with types also has
//!   `computed_unknown_unnamed`, barred: the `computed_unknown` accesses
//!   no type names. Of those through a typed pointer that hold bitfields
//!   (`super::bitfields`, native/lift-bitfields): `bitfield_sets` print
//!   as `set_bits` (no bar), `bitfield_joined` through the accessor of
//!   the several fields they hold, `bitfield_arith` name none (left as
//!   bytes and masks); both barred.
//!
//! The sp-relative ones are split again by whether the stack slot they
//! reach escapes (`super::frame`): `sp_accesses_local_slot` and
//! `sp_accesses_escaping_slot` (one the frame's run didn't place counts as
//! escaping).
//!
//! Branch conditions (`super::cond`, native/lift-branch-conditions):
//! `branches_on_raw_flags` counts each block's distinct conditions (an
//! `if` over a guard) that rest on a flag with no closed form (one from
//! another block, a selected one, a multiply's carry, an add with carry
//! in, a shift by a register): barred. The rest print as comparisons and
//! bit tests over the operands.
//!
//! Mask chains (`native/lift-mask-fold`): a chain of `&` with constants
//! (or of `|`) whose links are each used once prints as one mask;
//! `masks_folded` (no bar) counts the links folded away, and
//! `mask_chains` (barred) the chains left, a link used once that still
//! printed as a `let` (the report lists them by address). A link used
//! again is a value of its own, not a chain.
//!
//! Joins (`native/lift-join-shape`): `labelled_blocks` counts the
//! labelled blocks printed (a `break` leaves each: a join that isn't an
//! `if`, a `match` or a loop's), and `blocks_printed_again` the times a
//! guest block's code printed where it had already: both barred, the
//! second at 0 on the C programs. Of the labelled blocks the plan has
//! (native/lift-arm-values, `super::joins`), `joins_to_return` print
//! each break as the return the code after them only is and
//! `joins_to_else` their code after an `if` as its other arm (no bars:
//! they should rise); `joins_left_*` count those still printed, by where
//! the first break left is (`in_if`, `in_match`, `in_loop`,
//! `in_labelled`, `other`, `marked`: no bars, `labelled_blocks` is their
//! sum's). `arm_values` counts the `if`s and `match`es whose arms each
//! end writing one name printed as that write of their value
//! (readable/lift-arm-let-values, `super::arm_values`; no bar), and
//! `arm_values_left` those a check left as they were (barred).
//! `collapsed_decls` and `collapsed_copies` count the declarations moved
//! to their first write and the copies folded into what they copy
//! (readable/collapse-assign, `super::collapse`; no bars).
//!
//! Casts (`super::casts`, native/lift-cast-types): `casts`, the integer
//! casts (` as u8` to ` as i64`, and each `prim::sext(`: native/lift-signed-values)
//! the function modules print (barred).
//! A value printed at a width is compared, narrowed and shifted in it.
//!
//! Function words (`super::fnref`): the words of ROM outside code that hold
//! a function's key, `fn_words_not_proven` those the flow didn't prove
//! (barred), `fn_words_proven` the rest (no bar: it should rise).
//! Dense IDs (`native/fnref-dense`): `fn_ids_dense`, the functions every
//! address of which the flow proved, which `--fn-ids dense` numbers from
//! 1 (no bar: it should rise), and `fn_keys_left`, the function words in
//! ROM and the code's constants such a build leaves as keys (barred; 0 on
//! the C programs): counted whatever the build's IDs; of those,
//! `rom_static_fn_keys` the words the flow read that a ROM static holds
//! (native/rom-statics; barred, 0 on the C programs).
//!
//! Returns (`native/lift-pop-return`): the jumps by value the summaries
//! proved a jump to the function's entry lr (`pop {pc}`, `pop {r0}; bx
//! r0`), printed as a plain return where the entry lr is proven `RET`,
//! `entry_lr_returns` (no bar: it should rise), and those still through
//! `call_fn`, `entry_lr_returns_call_fn` (barred, at 0).
//!
//! Register locals (`native/lift-register-locals`): `reg_local_writes`,
//! the writes of r0-r12's `mut` locals printed (barred; a value only its
//! own block reads is a `let` instead, so what is left goes on into
//! another block), and `unpacked_unread`, the functions whose entry takes
//! a register or flag that its printed code reads nowhere, judged on the
//! text apart from the liveness that chose them (barred, at 0).
//! `plain_entry_bodies`, the functions whose body is in their plain entry
//! with their parameters as named arguments (no bar: it should rise), and
//! `regs_call_entries`, those whose plain entry still packs them into
//! `Regs::call` for the extended one (barred). `closed_tables`, the jumps
//! by value through a table Recovery bounded, printed with neither a
//! return nor a `call_fn` arm (no bar: it should rise), so that the
//! r0-r3 such an arm would pass aren't live at entry; `tables_by_case`,
//! those of them matched on their index with each case's values
//! (readable/jump-table-cases; no bar: it should rise), not on the code
//! address the entry holds.
//!
//! Results (native/lift-returns-read): `results_several`, the shaped
//! functions giving back more than one of r0-r3, and `tuple_calls`, the
//! statements assigning a call's results to a tuple of two or more
//! (`(r1, r2) = f(g, …)`, read from the function modules' text, not the
//! prelude's): both barred, as C gives
//! back one value or none.
//!
//! Frames gone (`native/lift-frame-gone`): `sp_arith_unescaped`, the
//! functions printing sp arithmetic though no slot of their frame
//! escapes, nor do they pass sp on to code needing it exactly or write
//! their locals to the frame for a callee ([`super::frame::Frame::flush`]) (barred, at
//! 0: a frame nothing of which is in memory prints none,
//! [`super::frame::Frame::in_locals`]), and `lr_returned`, the
//! functions returning a register that holds only their entry lr (barred,
//! at 0: [`crate::saves::Summary::lr_left`]). `sp_irq_holders`
//! (`native/lift-frame-exact-irq-reach`): the functions the IRQ wrappers
//! reach, passing sp on, that need sp exactly themselves, each of which
//! turns `exact_sp`'s IRQ rule on (barred; at 0 the rule is off). The
//! report names each, why, and the way from a wrapper.
//!
//! Text (`native/lift-text`): `text_notes`, the `// text: …` comments
//! giving the text a constant points at, where the names files have a text
//! table (no bar: it should rise; `lines` leaves them out). Editable text
//! (`native/lift-text-editable`): `text_statics`, the strings in the
//! crate's `src/text.rs` (no bar; that module isn't in `lines`), and
//! `texts_left`, those the code leads to that stay in the ROM.
//!
//! Source lines (`native/lift-line-comments`): `line_notes`, the
//! `// file:line` comments above the statement each source line's first
//! instruction starts, where the names files have a line table (no bar:
//! it should rise; `lines` leaves them out); not one with no statement
//! under it, which goes (readable/lift-empty-source-comments).
//!
//! Names (`native/lift-local-names`): `locals_named`, the DWARF register
//! variables and prototype parameters whose local or argument took the
//! name, and the stack variables whose frame local did
//! (readable/stack-slot-locals) (no bar: it should rise), and `locals_noted`, the variables left a
//! `// dwarf rN: name` comment instead (barred; `lines` leaves them out).
//! Both only where the names files give `[locals]` or prototypes.
//! Register splits (`readable/register-split`, [`super::reg_split`]):
//! `regs_split`, the register locals printed as a local per web where
//! that names a web; `reg_webs_added`, the locals those splits added;
//! `reg_webs_typed`, webs named for the `Ref` type they hold (no bars:
//! measures).
//! `lets_named` (`native/lift-let-names`): the values printed as their
//! own `let` that took a name from what they hold, not `vN` (no bar: it
//! should rise; [`super::value_names`]); `lets_signed`
//! (`native/lift-signed-values`), the `let`s declared `i32` where that
//! saves casts, and the register locals and parameters
//! (`readable/lift-signed-registers`) (no bar; [`super::signed`]).
//! Pointer variables (`native/lift-pointer-types`, [`super::ref_binds`]):
//! `refs_bound_named` and `refs_bound_proven`, the parameters and `let`s
//! declared the `Ref<T>` their accesses make of them, by where `T` came
//! from (the names files', a heap run's; no bars: they should rise), and
//! `ref_new_at_use`, the `Ref::<T>::new(…)` and `Ref::<T>::to(…)` still
//! printed at a use (barred). `params_rebound`
//! (`native/lift-pointer-signatures`, [`super::ref_params`]): the `u32`
//! parameters still bound again in their body (`let n: Ref<T> =
//! Ref::new(n);`), not typed in the signature (barred, at 0 on the C
//! programs). `returns_addr` (`readable/lift-pointer-returns`,
//! [`super::ref_results`]): the `return p.addr();` lines left, a named
//! `Ref<T>` returned as its word (barred).
//! Lent locals (`native/lift-stack-typed-locals`, [`super::lent_types`]):
//! `lent_locals_typed`, the stack objects lent to callees printed as
//! their DWARF variable's type, `Local<t::Ctx, N>`, their accesses and
//! their borrowers' its fields (no bar: it should rise), and
//! `lent_locals_untyped`, those left bytes (barred).
//! Proven pointer types (`native/lift-proven-pointer-types`,
//! [`super::proven_types`]): `proven_types_agree`, `_disagree` and
//! `_unproven`, the prototypes' struct and union pointer parameters whose
//! accesses the lift proves with no names file's type are all fields of
//! DWARF's type, aren't, or are none (no bars: a measurement; only where
//! the names files give types).
//! Field bases (`native/lift-field-base`,
//! [`super::field_base`]): `field_bases`, the typed accesses through a
//! register holding a field's address printed on its base's register (no
//! bar), and `ref_to_at_use`, the `Ref::<T>::to(…)` left (barred).
//! libgcc's division (`native/lift-libgcc-div`): `libgcc_divisions`, the
//! direct calls of agbcc's `__divsi3`, `__udivsi3`, `__modsi3` and
//! `__umodsi3` or GCC's `__aeabi_idiv`, `__aeabi_uidiv`, `__aeabi_idivmod`
//! and `__aeabi_uidivmod` (by the names file's symbol) printed as `/` or
//! `%` (no bar: it should rise), and `libgcc_div_calls`, those left as
//! calls, another of the routine's results live after them (barred).
//!
//! I/O registers (`native/lift-io-names`): `io_named`, the constant-address
//! I/O loads and stores printed by a register's name (`st16(g, REG_IME,
//! …)`, [`crate::io_regs::base`]; no bar: it should rise), and
//! `io_unnamed`, those at an address no register holds, left as numbers
//! (barred, at 0 on the C programs and Metroid). The registers' constants
//! in `main.rs` are data, not in `lines`.
//!
//! Value names (`native/lift-value-names`): `values_named`, the constants
//! a store to or compare with a field or global that takes a family of
//! the names files' `[values]` prints by its name (`g.ram.gPen.state =
//! PEN_RIGHT as u8`; no bar: it should rise), and those a call passes to
//! a parameter that takes one, alone or as a sum's constant
//! (`fill_rect(g, r13, 0x0u32, ROW_BAR, …)`; `native/lift-value-args`).
//! Their constants in `main.rs` are data, not in `lines`.
//!
//! Data names (`native/lift-data-names-inline`, [`super::named`]): in a
//! lift with names, `data_constants_named`, the constant addresses inside
//! a named datum printed by its name (no bar: it should rise), and
//! `data_constants_unnamed`, those left as numbers (barred, at 0 on the C
//! programs).
//!
//! Entries (`native/lift-one-entry`): `entries_beyond_one` counts the
//! entries the lifted functions print beyond the one each needs (an
//! extended entry `x_` something falls, jumps or calls into, or a named
//! function's body (`native/named.rs`); an adapter
//! `a_` for `FNS`); `guest_pc_plain` the blocks that set the guest pc in
//! a plain build, outside the prelude's `pc` and its `guest-pc` feature
//! (barred at 0).
//!
//! Results (`native/lift-no-exit-result`): `functions_result_unneeded`,
//! the lifted functions still returning `Result<_, Exit>` that the printed
//! text shows can't exit, themselves or through a callee (barred at 0;
//! stand-ins and checked functions keep theirs and aren't counted).

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The regions accesses are counted by, in report order.
pub const REGIONS: [&str; 6] = ["ram", "io", "rom", "display", "sram", "other"];

/// The region of address `a`, an index into [`REGIONS`]: EWRAM and IWRAM;
/// I/O; the cartridge ROM (every wait-state mirror); palette, VRAM and
/// OAM; cartridge SRAM; the rest (BIOS, unmapped).
pub fn region(a: u32) -> usize {
    match a >> 24 {
        0x02 | 0x03 => 0,
        0x04 => 1,
        0x08..=0x0D => 2,
        0x05..=0x07 => 3,
        0x0E | 0x0F => 4,
        _ => 5,
    }
}

/// The one region every address in `lo..=hi` is in, if there is one.
pub fn region_of(lo: u32, hi: u32) -> Option<usize> {
    let r = region(lo);
    ((lo >> 24)..=(hi >> 24))
        .all(|t| region(t << 24) == r)
        .then_some(r)
}

/// Where an access's address is known to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Where {
    /// A constant in this region.
    Const(usize),
    /// A constant in RAM, printed as a typed global's field
    /// (`super::globals`): not a byte access.
    Global,
    /// Computed, into one typed global (`super::globals::Obj`): not a
    /// byte access.
    Object,
    /// Computed, a field of a heap object's type through its `Ref<T>`
    /// (`super::heap`): not a byte access.
    Ref,
    /// Computed, into one of ROM's typed statics
    /// (`super::rom_data`): not a byte access.
    RomStatic,
    /// sp-relative.
    Sp,
    /// Computed, bounded to this region.
    Computed(usize),
    /// Computed, anywhere.
    Unknown,
}

/// The lift's metrics, in report order. Names are TOML bare keys, so a
/// bar is one `name = value` line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metrics(pub Vec<(String, u64)>);

impl Metrics {
    pub fn push(&mut self, name: impl Into<String>, v: u64) {
        self.0.push((name.into(), v));
    }

    pub fn get(&self, name: &str) -> Option<u64> {
        self.0.iter().find(|(n, _)| n == name).map(|&(_, v)| v)
    }

    /// The accesses, every family and region, zeros too, so the names
    /// don't depend on the program.
    pub fn push_accesses(&mut self, counts: &BTreeMap<(bool, Where), u64>) {
        for (store, dir) in [(false, "load"), (true, "store")] {
            let n = |w| counts.get(&(store, w)).copied().unwrap_or(0);
            for (r, name) in REGIONS.iter().enumerate() {
                self.push(format!("{dir}_const_{name}"), n(Where::Const(r)));
            }
            self.push(format!("{dir}_ram_global"), n(Where::Global));
            self.push(format!("{dir}_ram_object"), n(Where::Object));
            if !store {
                self.push("load_rom_static", n(Where::RomStatic));
            }
            self.push(format!("{dir}_sp"), n(Where::Sp));
            for (r, name) in REGIONS.iter().enumerate() {
                self.push(format!("{dir}_computed_{name}"), n(Where::Computed(r)));
            }
            self.push(format!("{dir}_computed_unknown"), n(Where::Unknown));
        }
    }

    /// The `name value` lines.
    pub fn lines(&self) -> String {
        let mut s = String::new();
        for (n, v) in &self.0 {
            writeln!(s, "{n} {v}").unwrap();
        }
        s
    }

    /// The metrics as TOML, `name = value` in report order: what
    /// `gbaa-lift` writes beside `report.txt` as `metrics.toml`.
    pub fn to_toml(&self) -> String {
        let mut s = String::from("# Written by gbaa-lift: the lift's metrics, as in report.txt.\n");
        for (n, v) in &self.0 {
            writeln!(s, "{n} = {v}").unwrap();
        }
        s
    }

    /// Read [`Metrics::to_toml`]'s text back, in its order. A table isn't
    /// a metric: `[run]` is the built program's run (`crate::first_stop`).
    pub fn from_toml(text: &str) -> Result<Metrics, String> {
        let d: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
        d.iter()
            .filter(|(_, v)| !v.is_table())
            .map(|(k, v)| {
                v.as_integer()
                    .and_then(|i| u64::try_from(i).ok())
                    .map(|i| (k.to_string(), i))
                    .ok_or(format!("{k}: not a whole number"))
            })
            .collect::<Result<_, _>>()
            .map(Metrics)
    }
}

/// Lower bars in a bars file's `text`, keeping its comments and order:
/// each (program, metric, value) sets `[program.<program>.bars]`'s
/// `metric` to `value`. Only lowers: a value at or over its bar, or a bar
/// that isn't there, is an error (raising a bar is a hand edit with a
/// reason). The new text and a line per bar changed.
pub fn lower_bars(
    text: &str,
    lower: &[(String, String, u64)],
) -> Result<(String, Vec<String>), String> {
    let mut d: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    let mut changed = Vec::new();
    for (p, m, x) in lower {
        let at = format!("program.{p}.bars.{m}");
        let v = d
            .get_mut("program")
            .and_then(|t| t.get_mut(p.as_str()))
            .and_then(|t| t.get_mut("bars"))
            .and_then(|t| t.get_mut(m.as_str()))
            .and_then(|v| v.as_value_mut())
            .ok_or(format!("{at}: no such bar"))?;
        let bar = v
            .as_integer()
            .and_then(|i| u64::try_from(i).ok())
            .ok_or(format!("{at}: not a whole number"))?;
        if *x >= bar {
            return Err(format!(
                "{at}: {x} isn't under its bar of {bar}; bars are only lowered"
            ));
        }
        let decor = v.decor().clone();
        *v = toml_edit::Value::from(*x as i64);
        *v.decor_mut() = decor;
        changed.push(format!("{p}: {m} {bar} -> {x}"));
    }
    Ok((d.to_string(), changed))
}

/// The metrics with no bar: they are meant to rise.
pub const UNBARRED: &[&str] = &[
    "proto_shapes",
    "lent_locals_typed",
    "functions_recognised",
    "ram_globals",
    "load_ram_global",
    "store_ram_global",
    "fn_words_proven",
    "fn_ids_dense",
    "call_fn_complete",
    "load_ram_object",
    "load_rom_static",
    "rom_statics",
    "store_ram_object",
    "ref_accesses",
    "lines_types",
    "named_field_accesses",
    "named_inside_accesses",
    "named_index_accesses",
    "named_element_addresses",
    "bitfield_sets",
    "data_constants_named",
    "ref_types",
    "functions_structured",
    "functions_structured_pct",
    "blocks_structured",
    "blocks_structured_pct",
    "entry_lr_returns",
    "compare_trees_matched",
    "compare_tree_blocks",
    "loops_for",
    "for_stepped_elements",
    "narrowing_casts",
    "masks_folded",
    "plain_entry_bodies",
    "closed_tables",
    "tables_by_case",
    "text_notes",
    "line_notes",
    "text_statics",
    "io_named",
    "values_named",
    "locals_named",
    "params_folded",
    "regs_split",
    "reg_webs_added",
    "reg_webs_typed",
    "lets_named",
    "lets_signed",
    "refs_bound_named",
    "refs_bound_proven",
    "proven_types_agree",
    "proven_types_disagree",
    "proven_types_unproven",
    "field_bases",
    "libgcc_divisions",
    "joins_to_return",
    "joins_to_else",
    "arm_values",
    "collapsed_decls",
    "collapsed_copies",
    "joins_left_in_if",
    "joins_left_in_match",
    "joins_left_in_loop",
    "joins_left_in_labelled",
    "joins_left_other",
    "joins_left_marked",
];

/// The bars of `program` in a bars file: `[program.<name>.bars]`, each
/// `metric = maximum`.
pub fn bars(text: &str, program: &str) -> Result<BTreeMap<String, u64>, String> {
    let t: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    let b = t
        .get("program")
        .and_then(|p| p.get(program))
        .ok_or(format!("no [program.{program}] table"))?
        .get("bars")
        .and_then(|b| b.as_table())
        .ok_or(format!("no [program.{program}.bars] table"))?;
    b.iter()
        .map(|(k, v)| {
            v.as_integer()
                .and_then(|i| u64::try_from(i).ok())
                .map(|i| (k.clone(), i))
                .ok_or(format!("bar {k}: not a whole number"))
        })
        .collect()
}

/// What [`check`] found: every failure, and the bars that could come down.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Metrics over their bars, bars naming no metric, metrics with no bar.
    pub failures: Vec<String>,
    /// Metrics under their bars: (name, value, bar).
    pub lowerable: Vec<(String, u64, u64)>,
}

/// Check `m` against `bars`: each metric at most its bar. A bar naming no
/// metric fails (a typo would hold nothing), and so does a metric with no
/// bar outside [`UNBARRED`] (a new metric starts with its bar).
pub fn check(m: &Metrics, bars: &BTreeMap<String, u64>) -> Verdict {
    let mut v = Verdict::default();
    for (n, x) in &m.0 {
        match bars.get(n) {
            Some(&b) if *x > b => v.failures.push(format!("{n} is {x}, over its bar of {b}")),
            Some(&b) if *x < b => v.lowerable.push((n.clone(), *x, b)),
            Some(_) => {}
            None if UNBARRED.contains(&n.as_str()) => {}
            None => v
                .failures
                .push(format!("{n} is {x} and has no bar (add `{n} = {x}`)")),
        }
    }
    for n in bars.keys() {
        if m.get(n).is_none() {
            v.failures
                .push(format!("the bar {n} names no metric the lift measures"));
        }
        if UNBARRED.contains(&n.as_str()) {
            v.failures
                .push(format!("{n} is meant to rise, so it has no bar"));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_by_address() {
        assert_eq!(REGIONS[region(0x0300_7f00)], "ram");
        assert_eq!(REGIONS[region(0x0400_0130)], "io");
        assert_eq!(REGIONS[region(0x0900_0000)], "rom");
        assert_eq!(REGIONS[region(0x0600_0000)], "display");
        assert_eq!(REGIONS[region(0x0E00_0000)], "sram");
        assert_eq!(REGIONS[region(0x0000_0100)], "other");
        assert_eq!(region_of(0x0200_0000, 0x0300_7fff), Some(0));
        assert_eq!(region_of(0x0300_0000, 0x0400_0000), None);
        // The rest isn't one span: 0 to 0x10 crosses everything.
        assert_eq!(region_of(0x0000_0000, 0x1000_0000), None);
    }

    #[test]
    fn a_bar_under_its_metric_fails_naming_both() {
        let mut m = Metrics::default();
        m.push("lines", 100);
        m.push("load_sp", 7);
        m.push("functions_recognised", 3);
        let text = "[program.p.bars]\nlines = 100\nload_sp = 6\n";
        let v = check(&m, &bars(text, "p").unwrap());
        assert_eq!(v.failures, vec!["load_sp is 7, over its bar of 6"]);
        let v = check(
            &m,
            &bars("[program.p.bars]\nlines = 120\nload_sp = 7\n", "p").unwrap(),
        );
        assert!(v.failures.is_empty());
        assert_eq!(v.lowerable, vec![("lines".to_string(), 100, 120)]);
    }

    #[test]
    fn metrics_toml_reads_back_in_order() {
        let mut m = Metrics::default();
        m.push("lines", 100);
        m.push("blocks", 7);
        m.push("functions", 3);
        assert_eq!(Metrics::from_toml(&m.to_toml()).unwrap(), m);
        let run = format!("{}[run]\nframes = 2\n", m.to_toml());
        assert_eq!(Metrics::from_toml(&run).unwrap(), m);
    }

    #[test]
    fn lowering_bars_keeps_the_file() {
        let text = "# The bars.\n\n[program.p]\nrom = \"p.gba\"\n\n[program.p.bars]\n\
                    lines = 120 # a note\nload_sp = 7\n\n# q's.\n[program.q.bars]\nlines = 50\n";
        let low = |p: &str, m: &str, x| (p.to_string(), m.to_string(), x);
        let (t, changed) =
            lower_bars(text, &[low("p", "lines", 100), low("q", "lines", 40)]).unwrap();
        assert_eq!(
            t,
            text.replace("lines = 120 #", "lines = 100 #")
                .replace("lines = 50", "lines = 40")
        );
        assert_eq!(changed, vec!["p: lines 120 -> 100", "q: lines 50 -> 40"]);
        assert_eq!(bars(&t, "p").unwrap()["lines"], 100);
        // Never raised, never equal, never a bar that isn't there.
        assert!(lower_bars(text, &[low("p", "load_sp", 8)]).is_err());
        assert!(lower_bars(text, &[low("p", "load_sp", 7)]).is_err());
        assert!(lower_bars(text, &[low("p", "blocks", 1)]).is_err());
        assert!(lower_bars(text, &[low("r", "lines", 1)]).is_err());
    }

    #[test]
    fn missing_and_unknown_bars_fail() {
        let mut m = Metrics::default();
        m.push("lines", 1);
        let v = check(&m, &bars("[program.p.bars]\nlnies = 1\n", "p").unwrap());
        assert_eq!(v.failures.len(), 2, "{:?}", v.failures);
        assert!(bars("[program.q.bars]\n", "p").is_err());
        assert!(bars("[program.p.bars]\nlines = -1\n", "p").is_err());
    }
}
