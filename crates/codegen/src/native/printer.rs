// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! [`FnPrinter`], one function's Rust: `print` (signature, locals, the
//! block loop), then the passes over its text (`finish` on). Its other
//! methods are in the modules `native.rs`'s map lists.

use super::*;

pub(super) struct FnPrinter<'a, 'b> {
    pub(super) ctx: &'a Ctx<'a>,
    pub(super) f: &'a Func,
    pub(super) all: &'a BTreeSet<u32>,
    /// This context's summaries.
    pub(super) sums: &'a Summaries,
    /// Every context's functions that take r4-r11 from their callers.
    pub(super) takers: &'a BTreeSet<u32>,
    /// What each of them takes ([`Summary::passed`]): a call into
    /// another context's passes it so ([`FnPrinter::passed`]).
    pub(super) passed_by: &'a BTreeMap<u32, u8>,
    /// Every context's functions: what each may change of r4-r11
    /// ([`Summary::changes`]) and gives back ([`Summary::gives`]).
    pub(super) gives_by: &'a BTreeMap<u32, (u16, u8)>,
    /// The flags each callee gives back ([`flag_gives`]).
    pub(super) flag_gives: &'a BTreeMap<u32, u8>,
    /// The program's context saves and restores ([`longjmp`]).
    pub(super) jumps: &'a longjmp::Jumps,
    /// Every shaped function's parameters and results.
    pub(super) shapes: &'a BTreeMap<u32, Shape>,
    /// This one's, `None` for the four-register form.
    pub(super) me: Option<Shape>,
    pub(super) holes: &'a Holes,
    pub(super) found: Vec<Hole>,
    pub(super) soft: &'b mut Soft,
    pub(super) labels: BTreeMap<u32, usize>,
    /// Printing structured ([`FnPrinter::plan`]): the nodes in a region,
    /// by label; the region whose blocks are being printed; and the planned
    /// edges of the exit being printed, which its jumps to its own blocks
    /// take ([`FnPrinter::goto`]). `None` in v1 form.
    pub(super) in_region: Vec<bool>,
    /// The next block printed starts at this inst: the rest of a block
    /// whose compare run a `match` arm printed ([`FnPrinter::switch_bodies`]).
    pub(super) rest_from: usize,
    /// The guest blocks whose code printed so far, to count one printed
    /// again ([`Soft::blocks_printed_again`]).
    pub(super) printed: BTreeSet<u32>,
    /// Joins (unit `native/lift-join-shape`): the labelled block whose
    /// code follows where the node being printed ends, if falling off its
    /// end goes there; whether the exit being printed ends its block's
    /// code (its last, or a `match` arm), so an edge inlined there falls
    /// there too; and the loops printing, innermost last, each with the
    /// labelled block falling out of it goes to, which a `break` to that
    /// block takes the loop's label for.
    pub(super) fall: Option<usize>,
    pub(super) tail_edge: bool,
    pub(super) loops: Vec<regions::Loop>,
    pub(super) join_depth: usize,
    /// Straight-line regions attached to incoming edges, by merge node.
    pub(super) suffixes: BTreeMap<usize, String>,
    /// The labelled block whose body's last node is the one printing
    /// (`direct`), and so whose every way of falling off its body is that
    /// block's; and, while that block's last exit prints, the label its
    /// `match`'s or jump table's one arm that falls off marks
    /// ([`fall_mark`]), where the code after the labelled block goes.
    pub(super) direct: Option<usize>,
    pub(super) block_direct: Option<usize>,
    pub(super) mark: Option<usize>,
    /// An open `match`'s mark and its arms before the rest that fall off.
    pub(super) open_mark: Option<(usize, usize)>,
    /// It has a context restore ([`longjmp`]): its `ldm` keeps the
    /// buffer in `ctx_buf`, and a return after it is a `restore`.
    pub(super) restoring: bool,
    /// The insts whose guards print nothing while a block's uses are
    /// counted: a compare tree's tests ([`FnPrinter::operands`]).
    /// Empty but then.
    pub(super) unguard: Vec<bool>,
    /// The exits whose printed code doesn't read their target value
    /// ([`FnPrinter::blind_exits`]), by inst, while a block's uses are
    /// counted, with what each reads instead: a jump table's index
    /// ([`FnPrinter::table_cases`]), else nothing. Empty but then.
    pub(super) blind: Vec<Option<Vec<ValueId>>>,
    /// The loads a block may leave out where nothing uses their value
    /// ([`FnPrinter::quiet_loads`]), by inst, while its uses are counted.
    /// Empty but then.
    pub(super) quiet: Vec<bool>,
    /// And the value its `match` reads, used once more ([`FnPrinter::uses`]).
    pub(super) scrutinee: Option<ValueId>,
    pub(super) region: Option<usize>,
    pub(super) outs: Option<Vec<plan::Out>>,
    pub(super) edges: Option<Vec<plan::Edge>>,
    /// The function's stack frame.
    pub(super) frame: Option<&'a Frame>,
    /// What RAM each function and block may store to, and the IRQ
    /// handlers ([`writes`]).
    pub(super) ram_writes: &'a writes::RamWrites,
    /// Its slots printed as Rust locals ([`Frame::locals`]), its lent
    /// objects among them.
    pub(super) locals: Vec<Local>,
    /// Its context's lends ([`frame::lend`]; native/lift-lent-print): its
    /// borrowed parameters print as `pN: Lent<'_>`, their accesses as the
    /// `Lent`'s, and what it lends or passes on to a borrowed parameter
    /// as a `Lent`.
    pub(super) lends: &'a frame::lend::Lends,
    /// The callees taking their stack arguments as parameters, over
    /// every context ([`frame::stack_params`]; readable/lift-stack-args).
    pub(super) stack_params: &'a frame::StackParams,
    /// Its context's lent objects and borrowed parameters of a C type
    /// ([`lent_types`]; native/lift-stack-typed-locals): such an object
    /// is a `Local<T, N>`, such a parameter a `Lent<'_, T>`, and their
    /// accesses its fields.
    pub(super) lent_types: &'a lent_types::LentTypes,
    /// The exit being printed, by inst index: which call's lends
    /// [`FnPrinter::call`] passes.
    pub(super) exit_i: Option<usize>,
    /// The block being printed.
    pub(super) cur: u32,
    /// The helpers' patterns ([`helpers`]), and their texts' and masked
    /// texts' index in it.
    pub(super) helpers: &'a [helpers::Pattern],
    pub(super) helper_texts: &'a HelperTexts,
    /// The regions printed as a helper's call, by (block, root inst):
    /// the pattern's index, the inputs and the site's first instruction
    /// ([`FnPrinter::helper_sites`]).
    /// A root whose value an earlier call gave is that call's value (its
    /// one input), marked `true`.
    pub(super) helper_at: BTreeMap<(u32, usize), HelperCall>,
    /// RAM's typed globals.
    pub(super) globals: &'a Globals,
    /// ROM's objects read at computed addresses, as typed statics.
    pub(super) rom_data: &'a RomData,
    /// What each `call_fn` call with a complete callee set passes and
    /// takes back ([`call_fn_args`]), by its address.
    pub(super) args: &'a Args,
    /// The constants printed as a dense function's ID, by block and inst
    /// ([`Dense::at`]; empty but at `--fn-ids dense`).
    pub(super) dense: &'a BTreeMap<(u32, u32), u32>,
    /// By key, each dense function's ID (empty but at `--fn-ids dense`).
    pub(super) ids: &'a BTreeMap<u32, u32>,
    /// The heap's types and the accesses through them.
    pub(super) heap: &'a heap::Heap,
    /// Whether it is the reset or an IRQ wrapper, whose `msr` and `mrs`
    /// are printed ([`PsrFns`]); elsewhere they are hard holes.
    pub(super) psr: Option<PsrPlace>,
    /// The registers each block starts with a known constant in
    /// ([`narrow::starts`]).
    pub(super) starts: narrow::Starts,
    /// Its registers' known-zero bits at entry, its callers'
    /// ([`aligned_entries`]), and each block's ([`FnPrinter::zero_starts`]).
    pub(super) align_in: aligned::Regs,
    pub(super) zstarts: BTreeMap<u32, aligned::Regs>,
    /// The loads whose rotate is dropped, their address proven aligned
    /// ([`aligned`]), by block and inst: printed with no `& !3`, so a
    /// guest-pc build's `ld32` checks it.
    pub(super) aligned_loads: BTreeSet<(u32, usize)>,
    /// Its entry lr is [`RET`] on every way in ([`lr_entries`]): a jump by
    /// value to the entry lr is a plain return.
    pub(super) lr_ret: bool,
    /// The writes of registers and flags nothing printed reads, by block
    /// ([`FnPrinter::dead_writes`]): left out.
    pub(super) dead: BTreeMap<u32, Vec<bool>>,
    /// What is live at each block's start, as `dead` has it.
    pub(super) live_in: BTreeMap<u32, live::Live>,
    /// The calls of libgcc's division printed as `/` or `%` ([`DivSites`]).
    pub(super) divs: DivSites,
    /// The facts `rN == rM + k` at each block's start ([`field_base`]):
    /// a field's address in a register printed on its base's. Empty in a
    /// function printed in the `match` form for a save or restore, or with
    /// patched block versions.
    pub(super) field_in: FieldFacts,
    /// The writes of r0-r12 only their own block reads, by block
    /// ([`FnPrinter::dead_writes`]): each prints as a `let`.
    pub(super) local: BTreeMap<u32, Vec<Option<live::Local>>>,
    /// What each of r0-r12 holds as the block printing now let it
    /// (`native/lift-register-locals`): a name or a constant its reads
    /// print instead of the register's local.
    pub(super) bound: [Option<String>; 13],
    /// The loops printed as `for`, by label ([`FnPrinter::find_fors`]),
    /// and the write of each one's step, left out: its block and inst.
    pub(super) fors: BTreeMap<usize, counted::For>,
    pub(super) steps: BTreeMap<u32, usize>,
    /// The `for`s whose start tests their range ([`bounds::Test::Top`]),
    /// by label: the label falling out of the loop goes to, which the
    /// start's exit breaks to, so a `for` that runs out goes there too.
    pub(super) top_fors: BTreeMap<usize, usize>,
    /// The pointers a `for` steps beside its variable that print as the
    /// element they are ([`counted::Stepped`]; native/lift-for-index):
    /// the candidates the typed flow takes; their steps, left out, by
    /// block; and their reads, by block and inst: the element, the
    /// register's name and the index's Rust.
    pub(super) ptr_cands: Vec<counted::Stepped>,
    pub(super) ptr_steps: BTreeMap<u32, Vec<usize>>,
    pub(super) ptr_reads: BTreeMap<(u32, usize), (fields::Indexed, String, String)>,
    /// Each such read's register and round ([`FnPrinter::stepped_base`]).
    pub(super) ptr_rounds: BTreeMap<(u32, usize), (usize, Vec<u32>)>,
    /// The `for`s whose variable's first value a stepped pointer's index
    /// takes, kept before the loop as `rN_first`, by label.
    pub(super) first_lets: BTreeSet<usize>,
    /// Whether the code printed last may end in a `for`: unlike a `loop`,
    /// it has type `()`, so at the function's end `unreachable!()` follows.
    pub(super) tail_for: bool,
    /// The stores and waits whose `bank_sp` the bank already holds, by block
    /// ([`FnPrinter::redundant_banks`]): printed without it.
    pub(super) banked: BTreeMap<u32, Vec<bool>>,
    /// The accesses whose address the names files type, by block and
    /// inst, and where in its object it is ([`FnPrinter::field_types`]).
    pub(super) field_at: BTreeMap<(u32, usize), fields::At>,
    /// Those of them whose address is a typed pointer plus a scaled index
    /// (native/lift-index-names), by block and inst.
    pub(super) field_idx: BTreeMap<(u32, usize), fields::Indexed>,
    /// The values that are an element's address (or a field's in it) by
    /// a typed pointer plus a scaled index, printed by name where
    /// [`fields::address_indexed`] names one
    /// (native/lift-element-address), by block and inst.
    pub(super) elem_addr: BTreeMap<(u32, usize), fields::Indexed>,
    /// The current block's values printed inside their use, by value:
    /// their expressions ([`FnPrinter::inline`]; `None`, a `let`).
    pub(super) inl: Vec<Option<String>>,
    /// The current block's values that are a plain `x & c` or `x | c`
    /// with a constant `c` (native/lift-mask-fold), by value: the op, the
    /// value `x` it masks once a chain of inlined links is folded, and the
    /// mask ([`FnPrinter::mask_link`]).
    pub(super) links: Vec<Option<(BinOp, ValueId, u32)>>,
    /// How many times something printed uses each of the current block's
    /// values ([`FnPrinter::uses`]).
    pub(super) uses_now: Vec<u32>,
    /// Nothing of its frame is in memory ([`FnPrinter::is_frameless`]):
    /// set as the function starts printing.
    pub(super) frameless: bool,
    /// It passes sp on to code needing the guest's exactly ([`exact_sp`]):
    /// its sp arithmetic stays.
    pub(super) sp_exact: bool,
    /// The current block's loads of a field or global that takes a family
    /// of named values (`[values]`; native/lift-value-names), and the other
    /// values its compares test that have one
    /// ([`FnPrinter::compare_values`]), by inst: the names by value, which
    /// a compare of the value with one prints.
    pub(super) load_values: BTreeMap<usize, BTreeMap<u32, String>>,
    /// The current block's last write, by inst, of each argument register
    /// its call (its exit's) passes to a parameter that takes a family of
    /// named values: the names by value, which a sum's constant there
    /// prints as (`j.wrapping_add(MON_DATA_MOVE1)`; native/lift-value-args).
    pub(super) arg_sums: BTreeMap<usize, BTreeMap<u32, String>>,
    /// The current block's writes of a constant to a register whose value
    /// goes where a family of named values is known, by inst: the family
    /// ([`FnPrinter::named_writes`]).
    pub(super) named_writes: BTreeMap<usize, BTreeMap<u32, String>>,
    /// [`FnPrinter::family_in`] of a block's register, as
    /// [`FnPrinter::write_family`] asks it.
    pub(super) reg_fams: BTreeMap<(u32, u8), Fam>,
    /// Each block's ways in: the block and exit each comes from
    /// ([`FnPrinter::family_in`]). Made the first time it is asked.
    pub(super) ways_in: Option<BTreeMap<u32, Vec<(u32, ExitInfo)>>>,
}

/// Where an `msr` or `mrs` the lifter prints is: the hole report's
/// `CpuWhere::Boot` and `CpuWhere::Wrapper`, known without a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PsrPlace {
    /// The reset, the ROM's entry: its mode switches set each mode's sp,
    /// the program's start.
    Boot,
    /// An IRQ handler the code installs (a constant stored to the BIOS's
    /// IRQ vector): its PSR saves and its switch to system mode and back
    /// around the call.
    Wrapper,
}

/// The functions whose `msr` and `mrs` the lifter prints (the
/// `native/lift-psr-boot-irq` unit; `docs/research/native-holes.md`, "What
/// the Stage-A lifter should know"): the reset at the ROM's entry, and the
/// IRQ handlers the code installs, ROM or RAM (discovery's
/// `irq_handlers`). Their `msr cpsr` is the prelude's `msr_cpsr`, which
/// banks sp by mode as the hardware does and runs the IRQs a cleared I bit
/// releases; `mrs cpsr` is `mrs_cpsr` (the flags from the locals); the
/// SPSR is `Game::spsr`, which the prelude's IRQ entry sets. Anywhere else
/// they stay hard holes: a critical section's or a mode switch elsewhere
/// needs a stand-in.
pub(super) struct PsrFns {
    pub(super) wrappers: BTreeSet<u32>,
}

/// The reset's key: ARM code at the ROM's start.
pub(super) const RESET: u32 = 0x0800_0000;

impl PsrFns {
    pub(super) fn of(disc: &Discovery, overlays: &[discovery::Overlay]) -> PsrFns {
        let mut wrappers = disc.irq_handlers.clone();
        for o in overlays {
            wrappers.extend(&o.disc.irq_handlers);
        }
        PsrFns { wrappers }
    }

    pub(super) fn place(&self, k: u32) -> Option<PsrPlace> {
        if self.wrappers.contains(&k) {
            Some(PsrPlace::Wrapper)
        } else if k == RESET {
            Some(PsrPlace::Boot)
        } else {
            None
        }
    }
}

impl FnPrinter<'_, '_> {
    /// The registers each block starts with a constant in, over the
    /// edges between its blocks its exits print ([`FnPrinter::jumps`]).
    fn starts(&self) -> narrow::Starts {
        let edges: Vec<narrow::Edge> = block_edges(self.ctx, self.holes, self.sums, self.f)
            .into_iter()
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
            .collect();
        let f = self.f;
        narrow::starts(f.entry, &edges, |k| &f.blocks[&k].block.insts)
    }

    /// The registers' known-zero bits each block starts with
    /// ([`aligned::starts`]), from its entry's (its callers',
    /// [`aligned_entries`]) over the edges [`FnPrinter::starts`] takes.
    fn zero_starts(&self) -> BTreeMap<u32, aligned::Regs> {
        let f = self.f;
        let none = BTreeMap::new();
        let known: BTreeMap<u32, Vec<Option<u32>>> = f
            .blocks
            .iter()
            .map(|(&k, b)| {
                (
                    k,
                    narrow::values(&b.block.insts, self.starts.get(&k).unwrap_or(&none)),
                )
            })
            .collect();
        let edges = block_edges(self.ctx, self.holes, self.sums, f);
        aligned::starts(
            f.entry,
            self.align_in,
            &edges,
            &unwind_lands(self.jumps, f),
            |k| (&f.blocks[&k].block.insts, &known[&k]),
        )
    }

    pub(super) fn hole(&mut self, at: u32, kind: HoleKind, what: impl Into<String>) {
        self.found.push(Hole {
            func: self.f.entry,
            at,
            kind,
            what: what.into(),
        });
    }

    pub(super) fn print(&mut self, sum: Option<&Summary>) -> String {
        let f = self.f;
        self.starts = self.starts();
        self.zstarts = self.zero_starts();
        self.frameless = self.is_frameless();
        let mut s = String::new();
        match sum {
            Some(sum) if sum.holes.is_empty() => {
                if self.me.is_none() {
                    self.soft.four_reg_clean += 1;
                }
            }
            _ => self.soft.summary_holes += 1,
        }
        // The summary, as a comment: what a four-register function reads
        // and defines (a shaped one's signature says it).
        if let Some(sum) = sum {
            let regs = |m: u16| {
                (0..4)
                    .filter(|r| m & 1 << r != 0)
                    .map(|r| format!("r{r}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if self.me.is_none() {
                writeln!(
                    s,
                    "/// Reads {{{}}}; returns {{{}}}{}.",
                    regs(sum.params as u16),
                    regs(sum.results),
                    if sum.returns { "" } else { "; never returns" }
                )
                .unwrap();
            } else if !sum.returns {
                s.push_str("/// Never returns.\n");
            }
            // Callers keep r4-r11 and sp in their own locals, so a callee
            // can't change them; only a function that returns sp changed,
            // or reads r4-r11 a callee changed or as they came
            // (`analysis::holes::SUMMARY_HARD`), is lifted wrongly.
            if let Some(h) = sum
                .holes
                .iter()
                .find(|h| analysis::holes::summary_hard(&analysis::holes::summary_kind(h)))
            {
                self.hole(f.entry, HoleKind::Summary, format!("summary: {h}"));
            } else if sum.returns && !sum.keeps {
                self.soft.unproven.push((
                    f.entry,
                    sum.holes.iter().next().cloned().unwrap_or_default(),
                ));
            }
        }
        // A stack switch (a task switcher's): sp is the frame's own
        // natively, so the frames the guest left on the stack it leaves
        // would be lost. A stand-in runs such code on host coroutines
        // (the prelude's `task_resume`, `task_yield`, `task_exit`).
        // A context restore (`longjmp`'s `ldm`) is one too, named: its
        // return goes into the frame of its save's caller (`setjmp`'s),
        // whose r4-r11 and sp are that function's locals natively. One a
        // save matches is lifted ([`longjmp`]): no hole; one with no save
        // to match is a hole, named. So is an sp loaded from a saved block
        // that a jump to the frame that saved it follows ([`longjmp`]'s
        // unwinds).
        for &at in self.frame.map(|fr| &fr.switches).into_iter().flatten() {
            if self.jumps.restores.contains_key(&at) || self.jumps.sp_loads.contains(&at) {
                continue;
            }
            let restore = f
                .blocks
                .values()
                .flat_map(|b| &b.insns)
                .any(|(a, i)| *a == at && crate::saves::context_restore(i));
            self.hole(
                at,
                HoleKind::Cpu,
                if restore {
                    "CPU state: a context restore (longjmp: a return into its save's caller's frame, \
                     whose r4-r11 and sp are that function's locals)"
                } else {
                    "CPU state: a stack switch (sp set to a value not made from the frame's)"
                },
            );
        }
        // sp set to a constant (a fresh stack, the SDK's `SoftReset`) is
        // the guest's bytes from there on, as lifted; only a return could
        // reach the frames left behind.
        if sum.is_none_or(|s| s.returns) {
            for &at in self.frame.map(|fr| &fr.fresh).into_iter().flatten() {
                self.hole(
                    at,
                    HoleKind::Cpu,
                    "CPU state: a stack switch (sp set to a constant in a function that returns)",
                );
            }
        }
        // The plain entry, for calls, and the extended one, for a fall or
        // jump from another function, which passes its registers and flags.
        // They print once the body has: whether the body can go in `f_`,
        // and what `x_` unpacks, depend on what it reads as it came
        // ([`FnPrinter::entries`]).
        let ty = ret_ty(self.me);
        let head = s.len();
        s.push_str(&self.declare_locals());
        self.restoring = self.jumps.restores_in(f);
        if self.restoring {
            s.push_str("    let mut ctx_buf: u32 = 0;\n");
        }
        let catch = self.jumps.catch(f.entry).is_some();
        // The entry first: label 0.
        let mut order: Vec<u32> = vec![f.entry];
        order.extend(f.blocks.keys().copied().filter(|&k| k != f.entry));
        self.labels = order.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        // A resume point ([`longjmp`]): its restores' targets.
        let resume: Vec<u32> = if catch {
            Vec::new()
        } else {
            self.jumps
                .resumes
                .get(&f.entry)
                .into_iter()
                .flatten()
                .copied()
                .collect()
        };
        let catch = catch || !resume.is_empty();
        // libgcc's division calls printed as `/` or `%` read r0 and r1
        // alone ([`FnPrinter::division`]): those whose other results are
        // live after them stay calls, and read all they pass, until none
        // changes.
        self.divs = self.div_candidates();
        loop {
            (self.dead, self.live_in, self.local) = self.dead_writes();
            let before = self.divs.len();
            let live_in = std::mem::take(&mut self.live_in);
            self.divs = std::mem::take(&mut self.divs)
                .into_iter()
                .filter_map(|(at, (k, ret, div, _))| {
                    let (w, rem) = self.div_pick(k, ret, div, &live_in)?;
                    Some((at, (k, ret, div, Some((w, rem)))))
                })
                .collect();
            self.live_in = live_in;
            if self.divs.len() == before {
                break;
            }
        }
        self.field_in = if catch || self.restoring || !f.variants.is_empty() {
            FieldFacts {
                off: true,
                ..FieldFacts::default()
            }
        } else {
            self.field_bases()
        };
        (self.field_at, self.field_idx, self.elem_addr, _) = self.field_types();
        self.proven_facts();
        self.banked = self.redundant_banks();
        // A catch point prints in the `match` form: a restore goes on at
        // its save's return site's label ([`longjmp`]).
        let plan = if catch { None } else { self.plan(&order) };
        if let Some(p) = plan {
            if !self.holes.no_for_loops {
                self.find_fors(&p.tree, None);
                self.stepped_ptrs();
            }
            self.soft.fns_structured += 1;
            self.soft.blocks_match += p.region_blocks;
            self.soft.blocks_structured += order.len() - p.region_blocks;
            if p.regions > 0 {
                s.push_str("    let mut b = 0usize;\n");
            }
            // A jump that falls through prints nothing on its line.
            let mut body = self.seq(&p.tree);
            assert!(
                !body.contains(['\u{1}', '\u{2}']),
                "{:#010x}: a fall mark left in the printed code",
                f.entry
            );
            if self.tail_for {
                body.push_str("    unreachable!()\n");
            }
            for l in body.lines().filter(|l| !l.trim().is_empty()) {
                writeln!(s, "{l}").unwrap();
            }
            s.push_str("}\n\n");
            return self.finish(s, head, sum, &ty);
        }
        self.soft.fns_match += 1;
        self.soft.blocks_match += order.len();
        if catch {
            let mut arms = String::new();
            for k in &order {
                let label = self.labels[k];
                arms.push_str(&self.arm(label));
            }
            let body = if resume.is_empty() {
                s.push_str(&catch_form(&arms, &ty));
                fill_ctx_regs(&s[head..])
            } else {
                // Each target: its label, or the jump into its function.
                let to: Vec<(u32, String)> = resume
                    .iter()
                    .map(|&k| match self.labels.get(&k) {
                        Some(l) => (k, format!("b = {l}")),
                        None => (k, format!("{{ {} }}", self.fall_into(k))),
                    })
                    .collect();
                s.push_str(&resume_form(&arms, &ty, &to));
                fill_resume_regs(&s[head..])
            };
            s.truncate(head);
            s.push_str(&body);
        } else {
            if f.blocks.len() == 1 {
                s.push_str("    let b = 0usize;\n    loop {\n        match b {\n");
            } else {
                s.push_str("    let mut b = 0usize;\n    loop {\n        match b {\n");
            }
            for k in &order {
                let label = self.labels[k];
                s.push_str(&self.arm(label));
            }
            s.push_str("            _ => unreachable!(),\n        }\n    }\n}\n\n");
        }
        self.finish(s, head, sum, &ty)
    }

    /// Both the structured and dispatch-loop bodies have the same late
    /// edits. Keep their order here, including the entry tracking shared
    /// by the plain and extended versions of the function.
    fn finish(&mut self, mut s: String, head: usize, sum: Option<&Summary>, ty: &str) -> String {
        self.frame_gone(&mut s, head, sum);
        let e = self.entries(&s[head..], ty);
        s.insert_str(head, &e);
        let doubt = self.name_locals(&mut s, head, e.len());
        self.fold_param_copies(&mut s, head);
        self.name_values(&mut s, head, doubt);
        self.bind_refs(&mut s, head);
        self.sign_values(&mut s, head);
        self.drop_sums(&mut s, head);
        self.arm_values(&mut s, head);
        self.collapse(&mut s, head);
        if !self.holes.keep_temps {
            self.edit_kept(&mut s, head, temps::apply);
        }
        self.edit_kept(&mut s, head, stack_cursor::apply);
        s
    }

    /// Each `if` and `match` whose arms all end writing one name printed
    /// as that write of its value ([`arm_values`]): over every other
    /// pass's text (theirs match `x = v;` lines) but [`Self::collapse`]'s.
    /// `GBAA_ARM_VALUES=off` leaves them, to measure against.
    fn arm_values(&mut self, s: &mut String, head: usize) {
        if std::env::var_os("GBAA_ARM_VALUES").is_some_and(|v| v == "off") {
            return;
        }
        let t = arm_values::apply(&s[head..], &mut self.soft.arm_values);
        s.truncate(head);
        s.push_str(&t);
    }

    /// Whether a store that may reach I/O, a wait or a halt banks sp first
    /// (`bank_sp`): not in a frameless function (native/lift-lent-frameless).
    /// It keeps nothing in memory for a handler to overwrite, and no IRQ
    /// handler that runs there reads the bank: one that does (an IRQ
    /// wrapper's switch to system mode) would make each function where it
    /// may run need sp exactly ([`exact_sp`]), which a frameless one doesn't.
    pub(super) fn needs_bank(&self) -> bool {
        !self.frameless
    }

    /// Whether nothing of the function's frame is in memory
    /// ([`Frame::in_locals`]; native/lift-frame-gone): its sp arithmetic
    /// isn't printed, so its callees run on its entry sp. Not where it
    /// passes sp on to code needing the guest's exactly ([`exact_sp`]),
    /// in the reset or an IRQ wrapper (their `msr` banks sp), nor with
    /// `--shadow-locals` (the shadow keeps the frame's bytes).
    fn is_frameless(&self) -> bool {
        !self.sp_exact
            && self.psr.is_none()
            && !self.holes.shadow_locals
            && self.frame.is_some_and(|f| f.in_locals(&self.locals))
    }

    /// After the body printed (`s` from `head`, the locals' declarations
    /// first; native/lift-frame-gone): leaves out each word local that is
    /// written and never read (lr's or a callee-saved register's save,
    /// whose restore nothing reads), its declaration too, unless the
    /// frame's bytes may be read for it (`--shadow-locals`, a call that
    /// writes the locals to the frame); and the writes of lr (a call's
    /// return address) where nothing reads it; and counts what the metrics bar:
    /// sp arithmetic printed though no slot escapes, an entry lr returned.
    fn frame_gone(&mut self, s: &mut String, head: usize, sum: Option<&Summary>) {
        let shadowed = self.holes.shadow_locals || self.frame.is_some_and(|f| !f.flush.is_empty());
        // `name = value;`, alone or under a guard, or (a local's) its
        // declaration: the lines of `body` that go with `names`.
        let without = |body: &str, names: &[String]| -> String {
            let gone = |line: &str| {
                let t = line.trim();
                let t = t
                    .strip_prefix("if ")
                    .and_then(|t| t.split_once(" { "))
                    .and_then(|(_, t)| t.strip_suffix(" }"))
                    .unwrap_or(t);
                names.iter().any(|n| {
                    t.strip_prefix(n.as_str())
                        .and_then(|t| t.strip_prefix(" = "))
                        .is_some_and(|v| v.ends_with(';') && !v[..v.len() - 1].contains(';'))
                        || t.strip_prefix("let mut ")
                            .and_then(|t| t.strip_prefix(n.as_str()))
                            .is_some_and(|t| t == ": u32 = 0;")
                })
            };
            body.split_inclusive('\n').filter(|l| !gone(l)).collect()
        };
        // The word locals nothing reads, then lr (its writes before calls)
        // if nothing reads it once its save is gone.
        let mut body = s[head..].to_string();
        let before = body.len();
        let mut locals_gone = 0;
        if !shadowed {
            let unread: Vec<String> = self
                .locals
                .iter()
                .filter(|l| l.word)
                .map(Local::name)
                .filter(|n| !reads_name(&body, n))
                .collect();
            locals_gone = unread.len();
            body = without(&body, &unread);
        }
        if !reads_name(&body, "r14") {
            body = without(&body, &["r14".to_string()]);
        }
        // A value let for a write gone, nothing reads now: a register's (a
        // save, `mov r3, r8; push {r3}`; lr's, `mov lr, r9`) goes; a
        // load's (an `ldm` into locals nothing reads) stays a bus access,
        // as the printer leaves any load nothing reads.
        if body.len() != before {
            let dead: Vec<usize> = unread::unread_at(&body);
            let mut at = 0;
            let mut kept = String::with_capacity(body.len());
            for l in body.split_inclusive('\n') {
                let name = at + l.find("let ").map_or(0, |p| p + 4);
                at += l.len();
                let parts = l
                    .trim()
                    .strip_prefix("let ")
                    .and_then(|t| t.split_once(": u32 = "))
                    .and_then(|(v, e)| Some((v, e.strip_suffix(';')?)))
                    .filter(|(v, _)| plain_value(v) && dead.binary_search(&name).is_ok());
                let Some((_, e)) = parts else {
                    kept.push_str(l);
                    continue;
                };
                let reg = e
                    .strip_prefix('r')
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
                let load = ["ld8(", "ld16(", "ld32("].iter().any(|f| e.starts_with(f));
                if load {
                    let ind = &l[..l.len() - l.trim_start().len()];
                    writeln!(kept, "{ind}{e};").unwrap();
                } else if !reg {
                    kept.push_str(l);
                }
            }
            body = kept;
        }
        s.truncate(head);
        s.push_str(&body);
        self.soft.locals_unread += locals_gone;
        self.soft.local_slots -= locals_gone;
        if locals_gone > 0 && locals_gone == self.locals.len() {
            self.soft.local_fns -= 1;
        }
        let body = &s[head..];
        let arith = body.lines().any(|l| l.contains("r13 = r13."));
        if self.frameless {
            self.soft.frameless += 1;
            self.soft.frameless_pass_sp += usize::from(reads_name(body, "r13"));
        } else if self.frame.is_some_and(|f| !f.lost && f.escaping() == 0) && arith {
            // Writing its locals to the frame for a callee ([`Frame::flush`])
            // is a reason too: the callee runs on that sp.
            if self.sp_exact || self.frame.is_some_and(|f| !f.flush.is_empty()) {
                self.soft.sp_arith_exact += 1;
            } else {
                self.soft.sp_arith_unescaped += 1;
            }
        }
        let lr = sum.filter(|s| s.returns).map_or(0, |s| s.lr_left);
        if lr & self.returned() != 0 {
            self.soft.lr_returned.push(self.f.entry);
        }
    }

    /// The `let vN` values of the function's text from `head` named for
    /// what they hold ([`value_names`]): last, over every other pass's
    /// text.
    fn name_values(&mut self, s: &mut String, head: usize, doubt: BTreeSet<u8>) {
        if self.holes.no_let_names {
            return;
        }
        let map = self.holes.dwarf.as_deref().or(self.holes.text.as_deref());
        // Where a call returns: its r0-r3 and r12 are the callee's.
        let returns = self
            .f
            .blocks
            .values()
            .flat_map(|gb| exits(self.ctx, gb))
            .filter_map(|x| match x.plan {
                Plan::Call { ret, .. }
                | Plan::CallVia { ret, .. }
                | Plan::Dynamic { ret: Some(ret), .. }
                | Plan::Swi { next: ret } => Some(ret & !1),
                _ => None,
            })
            .collect();
        let ctx = value_names::Ctx {
            map,
            values: self.holes.values.as_deref(),
            entry: self.f.entry,
            returns,
            doubt,
        };
        let (text, n) = value_names::name(&s[head..], &ctx);
        if n > 0 {
            s.replace_range(head.., &text);
            self.soft.lets_named += n;
        }
    }

    /// The names the function's C declares only as integers (its DWARF
    /// locals'), as the lift prints them ([`ref_binds::bind_in`]).
    fn c_ints(&self) -> BTreeSet<String> {
        let Some(map) = self.holes.dwarf.as_deref().or(self.holes.text.as_deref()) else {
            return BTreeSet::new();
        };
        let Some(locals) = map.locals.get(&self.f.entry) else {
            return BTreeSet::new();
        };
        let (mut ints, mut other) = (BTreeSet::new(), BTreeSet::new());
        for l in locals {
            let Some(id) = map.lift_local_ident(&l.name) else {
                continue;
            };
            match l.ty.as_deref().is_some_and(ref_binds::c_integer) {
                true => ints.insert(id),
                false => other.insert(id),
            };
        }
        ints.retain(|n| !other.contains(n));
        ints
    }

    /// The function's pointer variables declared as the `Ref<T>` their
    /// accesses make of them ([`ref_binds`]): last, after the names.
    fn bind_refs(&mut self, s: &mut String, head: usize) {
        if self.holes.no_ref_binds {
            return;
        }
        // Its entries as printed stay ([`one_entry`] finds them so), but
        // for the end its two copies share (`no_x` and `keep_x`: the
        // register locals' `let`, which a register local typed changes):
        // a parameter's binding goes after them.
        let k = self.f.entry;
        let all = self.soft.entries.get(&k).map(Entries::all);
        let at = all
            .as_ref()
            .and_then(|e| s[head..].find(e.as_str()).map(|i| (i, i + e.len())));
        let after = at.map_or(0, |a| a.1);
        let shared = self.soft.entries.get(&k).map_or(0, |e| {
            let (a, b) = (e.keep_x.as_bytes(), e.no_x.as_bytes());
            a.iter()
                .rev()
                .zip(b.iter().rev())
                .take_while(|(x, y)| x == y)
                .count()
        });
        let keep = at.map(|(a, b)| {
            let mid = b - shared.min(b - a);
            ref_binds::Keep {
                frozen: (a, mid),
                track: (mid, b),
            }
        });
        let ints = self.c_ints();
        let types = self.holes.fields.as_deref().map(|m| &m.types);
        let size = |t: &str| types?.printed_size(t);
        let (text, n, moved) = ref_binds::bind_in(&s[head..], after, keep, &ints, &size);
        if n == ref_binds::Bound::default() {
            return;
        }
        // The entries as they are now: each copy's own start, then the
        // common end as bound.
        let mut new_all = all.clone();
        if let (Some(e), Some(keep), Some((a, b))) = (self.soft.entries.get_mut(&k), keep, moved) {
            let end = &text[a..b];
            let old = keep.track.1 - keep.track.0;
            let mut ne = Entries {
                adapter: e.adapter.clone(),
                keep_x: format!("{}{end}", &e.keep_x[..e.keep_x.len() - old]),
                no_x: format!("{}{end}", &e.no_x[..e.no_x.len() - old]),
                taker: e.taker,
            };
            if !text.contains(&ne.all()) {
                return;
            }
            new_all = Some(ne.all());
            std::mem::swap(e, &mut ne);
        }
        let kept = new_all.is_none_or(|e| at.is_none() || text.contains(&e));
        if kept {
            s.replace_range(head.., &text);
            self.soft.refs_bound_named += n.named;
            self.soft.refs_bound_proven += n.proven;
        }
    }

    /// The function's values that save casts as `i32` declared so
    /// ([`signed`]): last, after the `Ref` bindings. Of the entries' text
    /// (both copies, [`Entries`]) only the end they share may change (the
    /// register locals' tuple, as [`Self::bind_refs`] keeps it), and the
    /// marks of signed loads, which every text loses here
    /// ([`signed::unmark`]).
    fn sign_values(&mut self, s: &mut String, head: usize) {
        let k = self.f.entry;
        let (keep, shared) = self.entries_keep(&s[head..]);
        // A mark in the shared end: the entries stay as they are.
        let keep =
            keep.map(
                |kp| match s[head + kp.track.0..head + kp.track.1].contains(signed::MARK) {
                    true => ref_binds::Keep {
                        frozen: (kp.frozen.0, kp.track.1),
                        track: (kp.track.1, kp.track.1),
                    },
                    false => kp,
                },
            );
        let signed = signed::sign_in(&s[head..], keep);
        // Its marked loads are plain ones wherever this pass leaves them.
        if s[head..].contains(signed::MARK) {
            let plain = signed::unmark(&s[head..]);
            s.replace_range(head.., &plain);
            if let Some(e) = self.soft.entries.get_mut(&k) {
                for t in [&mut e.adapter, &mut e.keep_x, &mut e.no_x] {
                    *t = signed::unmark(t);
                }
            }
        }
        let Some((text, n, track)) = signed else {
            return;
        };
        if n == 0 {
            return;
        }
        // The entries as they are now: each copy's own start, then the
        // common end as signed.
        let mut new_all = None;
        if let (Some(e), Some(kp), Some((a, b))) = (self.soft.entries.get(&k), keep, track) {
            let old = (kp.track.1 - kp.track.0).min(shared);
            let end = &text[a..b];
            let ne = Entries {
                adapter: e.adapter.clone(),
                keep_x: format!("{}{end}", &e.keep_x[..e.keep_x.len() - old]),
                no_x: format!("{}{end}", &e.no_x[..e.no_x.len() - old]),
                taker: e.taker,
            };
            if !text.contains(&ne.all()) {
                return;
            }
            new_all = Some(ne);
        }
        let kept = match &new_all {
            Some(_) => true,
            None => self.soft.entries.get(&k).is_none_or(|e| {
                let all = e.all();
                !s[head..].contains(&all) || text.contains(&all)
            }),
        };
        if kept {
            if let (Some(ne), Some(e)) = (new_all, self.soft.entries.get_mut(&k)) {
                *e = ne;
            }
            s.replace_range(head.., &text);
            self.soft.lets_signed += n;
        }
    }

    /// Where the function's entries are in `text` (one function's printed
    /// text, [`Entries::all`]): their bytes but the end the two copies
    /// share frozen, that end tracked; and the shared end's length.
    fn entries_keep(&self, text: &str) -> (Option<ref_binds::Keep>, usize) {
        let k = self.f.entry;
        let all = self.soft.entries.get(&k).map(Entries::all);
        let at = all
            .as_ref()
            .and_then(|e| text.find(e.as_str()).map(|i| (i, i + e.len())));
        let shared = self.soft.entries.get(&k).map_or(0, |e| {
            let (a, b) = (e.keep_x.as_bytes(), e.no_x.as_bytes());
            a.iter()
                .rev()
                .zip(b.iter().rev())
                .take_while(|(x, y)| x == y)
                .count()
        });
        let keep = at.map(|(a, b)| {
            let mid = b - shared.min(b - a);
            ref_binds::Keep {
                frozen: (a, mid),
                track: (mid, b),
            }
        });
        (keep, shared)
    }

    /// The function's `let`s of a pure sum nothing reads left out
    /// ([`unread::drop_unread`]; readable/lift-unread-addr-sums): a
    /// typed access took the read its `p.addr() + k` was for; and its
    /// locals nothing reads, only written pure values
    /// (readable/lift-unread-entry-copies: an entry's register a body
    /// copies a borrowed pointer's address into). Last, as the names and
    /// `Ref` bindings make those sums. Of the entries' text (both copies,
    /// [`Entries`]) only the end they share changes, as
    /// [`Self::sign_values`] keeps it. `GBAA_UNREAD_COPIES=off` leaves
    /// the locals, to measure against.
    fn drop_sums(&mut self, s: &mut String, head: usize) {
        let copies = std::env::var_os("GBAA_UNREAD_COPIES").is_none_or(|v| v != "off");
        self.edit_kept(s, head, |t, frozen| {
            let (text, n, end) = unread::drop_unread(t, frozen, copies);
            (n > 0).then_some((text, end))
        });
    }

    /// The function's declarations moved to their first write and its
    /// copies folded into what they copy ([`collapse`];
    /// readable/collapse-assign): last, over every other pass's text, as
    /// [`Self::arm_values`] makes writes of a whole `if`. Of the entries
    /// only the end they share changes, as [`Self::drop_sums`] keeps it.
    /// `GBAA_COLLAPSE=off` leaves them, to measure against.
    fn collapse(&mut self, s: &mut String, head: usize) {
        if std::env::var_os("GBAA_COLLAPSE").is_some_and(|v| v == "off") {
            return;
        }
        let mut n = collapse::Count::default();
        let replaced = self.edit_kept(s, head, |t, frozen| {
            let (text, c, end) = collapse::apply(t, frozen);
            n = c;
            (c != collapse::Count::default()).then_some((text, end))
        });
        // Counted only when the text reached the lift.
        if replaced {
            self.soft.collapse.decls += n.decls;
            self.soft.collapse.copies += n.copies;
        }
    }

    /// The function's text from `head` as `edit` gives it (`None`: as it
    /// is), the entries' text but the end both copies share
    /// ([`Entries`]) frozen and that end tracked: the new text and where
    /// the end is now. Kept only where the entries still read as they did;
    /// true when it was (the text replaced).
    fn edit_kept(
        &mut self,
        s: &mut String,
        head: usize,
        edit: impl FnOnce(&str, Option<unread::Frozen>) -> Option<(String, Option<usize>)>,
    ) -> bool {
        let k = self.f.entry;
        let (keep, shared) = self.entries_keep(&s[head..]);
        let frozen = keep.map(|kp| unread::Frozen {
            frozen: kp.frozen,
            end: kp.track.1,
        });
        let Some((text, end)) = edit(&s[head..], frozen) else {
            return false;
        };
        // The entries as they are now: each copy's own start, then the
        // common end as left.
        let mut new_e = None;
        if let (Some(e), Some(kp), Some(end)) = (self.soft.entries.get(&k), keep, end) {
            let old = (kp.track.1 - kp.track.0).min(shared);
            let tail = &text[kp.track.0..end];
            let ne = Entries {
                adapter: e.adapter.clone(),
                keep_x: format!("{}{tail}", &e.keep_x[..e.keep_x.len() - old]),
                no_x: format!("{}{tail}", &e.no_x[..e.no_x.len() - old]),
                taker: e.taker,
            };
            if !text.contains(&ne.all()) {
                return false;
            }
            new_e = Some(ne);
        }
        let kept = new_e.is_some()
            || self.soft.entries.get(&k).is_none_or(|e| {
                let all = e.all();
                !s[head..].contains(&all) || text.contains(&all)
            });
        if kept {
            if let (Some(ne), Some(e)) = (new_e, self.soft.entries.get_mut(&k)) {
                *e = ne;
            }
            s.replace_range(head.., &text);
        }
        kept
    }

    /// The function's register locals and parameters by their DWARF
    /// names, where liveness agrees, else a comment where each variable's
    /// range starts ([`local_names`]): over `s` from `head`, whose
    /// entries (`e_len` bytes, the adapter's first, which keeps its
    /// registers) the printer keeps too ([`Entries`]). Gives the
    /// registers whose reads may hold another value than their DWARF
    /// variable's ([`local_names::Split::doubt`]).
    fn name_locals(&mut self, s: &mut String, head: usize, e_len: usize) -> BTreeSet<u8> {
        let Some(names) = self.holes.dwarf.clone() else {
            return BTreeSet::new();
        };
        let k = self.f.entry;
        let Some(e) = self.soft.entries.get(&k) else {
            return BTreeSet::new();
        };
        let start = head + e.adapter.len();
        if !s[head..].starts_with(&e.adapter) {
            return BTreeSet::new();
        }
        let mut words = local_names::words_of(&s[start..]);
        words.extend(local_names::words_of(&e.no_x));
        let facts = local_names::Facts {
            f: self.f,
            dead: &self.dead,
            local: &self.local,
            live_in: &self.live_in,
        };
        // A register's webs apart where that names them
        // ([`reg_split`], [`local_names::split`]; readable/register-split).
        let split = if self.holes.no_reg_split {
            local_names::Split::default()
        } else {
            let body_at = head + e_len;
            let entry_words = rust_words(&e.no_x);
            let cands: Vec<String> = (0..13)
                .map(|r| format!("r{r}"))
                .filter(|r| entry_words.contains(r.as_str()))
                .collect();
            reg_split::webs(&s[body_at..], &cands)
                .map(|ws| local_names::split(&names, &facts, &ws, &s[body_at..], &words))
                .unwrap_or_default()
        };
        let mut e_len = e_len;
        if !split.regs.is_empty() {
            let body_at = head + e_len;
            let body = reg_split::apply(&s[body_at..], split.edits.clone());
            let decls: String = split
                .decls
                .iter()
                .map(|n| format!("    let mut {n}: u32 = 0;\n"))
                .collect();
            s.truncate(body_at);
            s.push_str(&decls);
            s.push_str(&body);
            let entries = local_names::rename(&s[start..body_at], &split.entry_renames);
            s.replace_range(start..body_at, &entries);
            e_len = start + entries.len() - head;
            if let Some(e) = self.soft.entries.get_mut(&k) {
                e.keep_x = local_names::rename(&e.keep_x, &split.entry_renames);
                e.no_x = local_names::rename(&e.no_x, &split.entry_renames);
            }
            self.soft.locals_named += split.named;
            self.soft.regs_split += split.regs.len();
            self.soft.reg_webs_added += split.added;
            self.soft.reg_webs_typed += split.typed;
        }
        let Some(e) = self.soft.entries.get(&k) else {
            return split.doubt;
        };
        if !split.regs.is_empty() {
            words = local_names::words_of(&s[start..]);
            words.extend(local_names::words_of(&e.no_x));
        }
        let written = written_words(&s[head + e_len..]);
        let mut n = local_names::plan(&names, &facts, &words, &written, &split.regs);
        // Its frame locals by their variables' names too
        // (readable/stack-slot-locals).
        if let Some(base) = self
            .f
            .blocks
            .get(&k)
            .and_then(|b| crate::dwarf::prologue_sp(&b.block.insts))
        {
            // A local of bytes: not a word, nor a lent object of a type.
            let ls: Vec<(String, i32, i32, bool)> = self
                .locals
                .iter()
                .map(|l| {
                    let bytes = !l.word && self.typed_local(l).is_none();
                    (l.name(), l.lo, l.lo + l.len as i32, bytes)
                })
                .collect();
            let taken: BTreeSet<String> = n.renames.values().cloned().collect();
            let fr = local_names::frame_names(&names, k, base, &ls, &words, &taken);
            n.named += fr.len();
            n.renames.extend(fr);
        }
        if n.renames.is_empty() && n.notes.is_empty() {
            return split.doubt;
        }
        // A `for` variable's first value, kept beside it
        // ([`FnPrinter::first_lets`]), takes its name too.
        let mut renames = n.renames.clone();
        for (r, name) in &n.renames {
            if r.strip_prefix('r').is_some_and(|d| d.parse::<u8>().is_ok()) {
                renames.insert(format!("{r}_first"), format!("{name}_first"));
            }
        }
        let renamed = local_names::rename(&s[start..], &renames);
        let (text, noted) = local_names::insert_notes(&renamed, &n.notes);
        s.replace_range(start.., &text);
        if let Some(e) = self.soft.entries.get_mut(&k) {
            e.keep_x = local_names::rename(&e.keep_x, &n.renames);
            e.no_x = local_names::rename(&e.no_x, &n.renames);
        }
        self.soft.locals_named += n.named;
        self.soft.locals_noted += noted;
        split.doubt
    }

    /// A parameter its body only copies into the prototype's name for it
    /// takes that name ([`param_copies`]; readable/c-params): over `s`
    /// from `head` and the entries' copies alike ([`Entries`]).
    /// On by default since both games' lifts built and routed with it
    /// (readable/c-params-on); `GBAA_PARAM_COPIES=off` leaves it out (an A/B).
    fn fold_param_copies(&mut self, s: &mut String, head: usize) {
        if std::env::var_os("GBAA_PARAM_COPIES").is_some_and(|v| v == "off") {
            return;
        }
        let Some(names) = self.holes.dwarf.clone() else {
            return;
        };
        let k = self.f.entry;
        let Some(e) = self.soft.entries.get(&k) else {
            return;
        };
        let start = head + e.adapter.len();
        if !s[head..].starts_with(&e.all()) {
            return;
        }
        // A name Rust can't take (`type`) or the printer's own stays rN.
        let protos =
            local_names::proto_names(&names, k).map(|n| n.filter(|id| param_copies::takes(id)));
        let folds = param_copies::plan(&s[start..], &protos);
        let signed = local_names::proto_signed(&names, k);
        let folds = param_copies::keep_signs(&s[start..], folds, &signed, |t| {
            signed::sign_in(t, None).map_or_else(|| casts::count(t), |s| casts::count(&s.0))
        });
        if folds.is_empty() {
            return;
        }
        let keep_x = param_copies::apply(&e.keep_x, &folds, false);
        let no_x = param_copies::apply(&e.no_x, &folds, false);
        let text = param_copies::apply(&s[start..], &folds, true);
        if !text.starts_with(&keep_x) {
            return;
        }
        s.replace_range(start.., &text);
        if let Some(e) = self.soft.entries.get_mut(&k) {
            e.keep_x = keep_x;
            e.no_x = no_x;
        }
        self.soft.params_folded += folds.len();
    }

    /// Block `label`'s code as an arm of a `match b`. The block's guest
    /// address is kept for a stop to name (`pc`, `runtime::guest_pc`), on
    /// the arm's own line.
    fn arm(&mut self, label: usize) -> String {
        let k = self.key_of(label);
        format!(
            "            {label} => {{ pc({k:#010x});\n{}            }}\n",
            self.block_at(k)
        )
    }

    pub(super) fn key_of(&self, label: usize) -> u32 {
        *self
            .labels
            .iter()
            .find(|&(_, &l)| l == label)
            .expect("a label of the function's")
            .0
    }

    /// Block `k`'s code.
    pub(super) fn block_at(&mut self, k: u32) -> String {
        self.printing(k);
        let gb = &self.f.blocks[&k];
        let xs = exits(self.ctx, gb);
        self.cur = k;
        self.block(&gb.block.insts, &xs, gb.block.thumb)
    }

    /// Block `k`'s code printing: counted if it printed already.
    pub(super) fn printing(&mut self, k: u32) {
        if !self.printed.insert(k) {
            self.soft.blocks_printed_again += 1;
        }
    }
}
