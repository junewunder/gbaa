//! The holes file and what a lift gives: [`Holes`] (stand-ins, jump
//! targets, `[[copy]]`s as [`SeenCopy`], names, the planted controls' and
//! old behaviours' flags), [`Hole`] and its kinds, [`Lifted`].

use super::*;

/// What the game's holes file (`holes/<game>.toml`) gives: hand-written
/// stand-ins for functions, and targets for unresolved jumps.
#[derive(Clone, Debug, Default)]
pub struct Holes {
    /// By function key: the Rust that replaces it (a `pub fn f_<key>` of
    /// the lifted signature), and why. The lift reads it with the names
    /// files' names it uses as keys and addresses ([`named::resolve`]).
    pub standins: BTreeMap<u32, (String, String)>,
    /// The stand-ins that read their caller's return address (`lr =
    /// true`): each call sets `Game::lr` to it (the `bl`'s `r14`) first,
    /// as a task switcher's yield stores it for the task's resume.
    pub lr: BTreeSet<u32>,
    /// The stand-ins that say what they pass sp on to (`sp_to = [0x…]`):
    /// they keep no frame, and their code calls only these with sp, as it
    /// came, so they need sp exactly only where these do (`exact_sp`;
    /// native/lift-frame-exact-irq-reach). Any other stand-in needs it.
    pub sp_to: BTreeMap<u32, Vec<u32>>,
    /// By the jump's instruction address: its targets (keys), and why.
    pub jumps: BTreeMap<u32, (Vec<u32>, String)>,
    /// Function starts only data reaches (`[[roots]] keys = [0x…], why =
    /// "…"`): a callback in a ROM struct that discovery's pointer scan
    /// doesn't rank as code (Emerald's tileset init callbacks), as
    /// `gbaa-holes` counts its run's calls through a register to code
    /// discovery lacked. By key (interworking form, in ROM), and why. They
    /// join discovery's first descent ([`discovery::discover_with`]), so
    /// the lift has them as functions where the play build would hand them
    /// to its interpreter, and `FNS` has them: a pointer reaches each,
    /// though the function-address flow may miss how the code makes it.
    pub roots: BTreeMap<u32, String>,
    /// By function key: the indirect calls (their addresses) that reach a
    /// function reading one of r4-r11 as it came, and why (`[[takes]]
    /// entry = 0x…, sites = [0x…], why = "…"`): each passes it the
    /// caller's ([`crate::saves::Passing`]), and its plain entry stops the
    /// program, so a pointer call the file doesn't name can't run it on
    /// zeroes. With no sites (`sites = []`) no pointer call reaches it:
    /// code only jumped into, which gets the jumper's registers.
    pub takes: BTreeMap<u32, (Vec<u32>, String)>,
    /// Code the game copies to RAM itself that discovery's static copies
    /// don't have (by DMA, by its own loop, through a pointer):
    /// `[[copy]] src = 0x…, dst = 0x…, len = 0x…, roots = [0x…], why = "…"`
    /// in the holes file, as `gbaa-holes` prints its run's copies
    /// (`analysis::holes::ram_copies`, native/lift-ram-copies). Each is
    /// discovered at `dst` from `roots` (keys) and lifted as a static copy
    /// is, its functions at their RAM keys. One that overlaps a static copy
    /// or an earlier one, leaves the ROM or its RAM region, or has a root
    /// outside it is a hard hole.
    pub copies_seen: Vec<SeenCopy>,
    /// RAM the game keeps stacks in outside IWRAM (`[[stack]] start =
    /// 0x…, end = 0x…, why = "…"`): a task switcher's stacks (Kirby -
    /// Nightmare's in EWRAM). The lift doesn't use them; the native check
    /// (`route-check --native`) skips them as it skips IWRAM's stack, and
    /// fails unless every `sp` outside IWRAM the play build's interpreter
    /// saw lies in one (`start..=end`, an empty stack's `sp` its end).
    pub stacks: Vec<SeenStack>,
    /// RAM whose bytes the game writes but never reads, so they may hold
    /// anything (`[[garbage]] start = 0x…, end = 0x…, why = "…"`): a
    /// struct's padding that a whole-struct copy carries along with a
    /// stack's leftovers (Emerald's text printers'). The lift doesn't use
    /// them; the native check (`route-check --native`) skips them and
    /// prints that it does. Each lies in EWRAM or IWRAM.
    pub garbage: Vec<SeenGarbage>,
    /// Loads the game makes of unmapped memory (`[[open_bus]] at = 0x…,
    /// why = "…"`, by the load's instruction address): a lookup through a
    /// table entry that isn't a pointer, which the hardware answers with
    /// open bus, the last prefetched opcode. Each prints 0 where the
    /// address is unmapped ([`OPEN_BUS`]: at or above 0x10000000, or past
    /// the BIOS below EWRAM), the plain load elsewhere: the
    /// play build's open bus at `--timing native`, the native check's
    /// reference, whose interpreter keeps it only at the other timings and
    /// whose compiled code never sets it. One that names no load is a hard
    /// hole.
    pub open_bus: BTreeMap<u32, String>,
    /// A check's planted wrong store (`gbaa-lift --plant AT`): the store
    /// of the instruction at this address stores its value plus one, which
    /// the native check must catch.
    pub plant: Option<u32>,
    /// `--plant`'s store in a checked function's reference too
    /// (`gbaa-lift --plant-reference`): a planted wrong lift, which only
    /// the interpreter, the check's second reference, can catch.
    pub plant_reference: bool,
    /// The per-function check runs the interpreter as a second reference
    /// every this many compared runs (`gbaa-lift --interp-every N`; 0,
    /// never; unit `native/fn-check-interp`).
    pub fn_check_interp: u32,
    /// Stage A's old fall into another function (`gbaa-lift
    /// --fall-as-tail-call`): a tail call through its plain entry, which
    /// starts it with r4-r12 and the flags zeroed (after a call that
    /// returns into one too). The fallthrough check's planted
    /// control (`native/lift-fallthrough`): the native check must catch it
    /// on `agb/native-fallthrough` and `agb/native-entry-jump`
    /// (`native/entry-jump-test-program`).
    pub fall_as_tail_call: bool,
    /// Stage A's old dead writes (`gbaa-lift --keep-dead-writes`): every
    /// write of a register or flag printed, read or not, those nothing
    /// reads counted in `dead_flag_writes` (`native/lift-dead-writes`).
    pub keep_dead_writes: bool,
    /// Stage A's old temporaries (`gbaa-lift --keep-temps`): every IR
    /// value its own `let`, constants included, none printed inside its
    /// use (`native/lift-inline-temps`).
    pub keep_temps: bool,
    /// Stage A's old counted loops (`gbaa-lift --no-for-loops`): every
    /// loop a `loop`, none a `for` (`native/lift-for-loops`).
    pub no_for_loops: bool,
    /// Every stack argument in the caller's frame's bytes (`gbaa-lift
    /// --no-stack-params`): no callee takes them as parameters
    /// ([`frame::stack_params`]; readable/lift-stack-args).
    pub no_stack_params: bool,
    /// Every `let` of a value `vN` (`gbaa-lift --no-let-names`), none
    /// named for what it holds ([`value_names`]).
    pub no_let_names: bool,
    /// Every pointer variable `u32` (`gbaa-lift --no-ref-binds`), none
    /// declared the `Ref<T>` its accesses make ([`ref_binds`]).
    pub no_ref_binds: bool,
    /// Register locals stay whole, one local for all their values
    /// (`--no-reg-split`; readable/register-split).
    pub no_reg_split: bool,
    /// Stage A's old IRQs (`gbaa-lift --irq-at-waits`): `Game::cpsr` as
    /// bookkeeping only, so an IRQ due at a wait inside a critical section
    /// runs there, where the hardware holds it until the I bit clears. The
    /// IRQ-hold check's planted control (`native/lift-irq-hold`): the
    /// native check must catch it on `agb/native-irq-hold`.
    pub irq_at_waits: bool,
    /// The old `IME` (`gbaa-lift --ime-at-waits`): a store that sets `IME`
    /// again with an IRQ pending leaves it to the next wait, where the
    /// hardware takes it at once. The IME-release check's planted control
    /// (`native/ime-release`): the native check must catch it on
    /// `agb/native-ime-release`.
    pub ime_at_waits: bool,
    /// Stage A's old call of a function that takes r4-r11 from its
    /// callers (`gbaa-lift --takes-zeroed`): each call that passes them
    /// (a direct call, a `[[takes]]` site) passes zeroes instead, as the
    /// plain entry did, and r12 too ([`Summary::ip`]). The taker check's planted control
    /// (`native/taker-test-program`): the native check must catch it on
    /// `agb/native-takes`.
    pub takes_zeroed: bool,
    /// The old lift of a RAM copy the code patches
    /// (`gbaa-lift --patches-ignored`): no run sees the patches
    /// ([`crate::patches`]), so each copy runs as its ROM bytes. The
    /// planted control of native/lift-patched-iwram-loops: the native
    /// check must catch it on `agb/native-patched-loop`.
    pub patches_ignored: bool,
    /// Stage A's old call of a function that gives r4-r11 back to its
    /// callers (`gbaa-lift --gives-kept`): the caller keeps its own, as
    /// every call did. The planted control of `native/lift-gives`: the
    /// native check must catch it on `agb/native-gives`.
    pub gives_kept: bool,
    /// Each function's prototype as far as its registers, by key: its
    /// parameters and results (bit `n` for rN), from the names files
    /// (`crate::saves::proto_regs`; unit `native/lift-signature-holes`).
    /// A function with one takes its shape from it, unless the summaries
    /// prove it wrong ([`shape`]). Empty with `gbaa-lift
    /// --no-prototype-shapes`: the summaries' shapes alone.
    pub protos: BTreeMap<u32, (u8, u8)>,
    /// The parameters every form of a function's prototype passes, by
    /// key, where the names files give it a form passing fewer than the
    /// rest (`forms`: pret's `GetMonData2` beside `GetMonData3`, r0 and
    /// r1): a register passed on to it there proves no read
    /// ([`shape::Forms`]; readable/lift-proto-two-forms).
    pub proto_forms: shape::Forms,
    /// The wrong-prototype control (`gbaa-lift --plant-proto=KEY`): the
    /// function's prototype, taken unchecked, returns nothing. The native
    /// check must catch it where a caller uses the value.
    pub plant_proto: Option<u32>,
    /// The prototypes a protos file gives (`gbaa-lift --protos`,
    /// [`protos`]; native/lift-proto-overrides), by key, with why: in
    /// [`Holes::protos`] over the names files', and a refusal of one is
    /// a hard hole naming the read.
    pub proto_overrides: BTreeMap<u32, String>,
    /// Those of them taken unchecked (`gbaa-lift --plant-protos=FILE`):
    /// a planted wrong override the native check must catch.
    pub plant_protos: BTreeSet<u32>,
    /// The stand-ins written in their prototype's shape (`[[standin]]
    /// proto = true`): their callers take it ([`shape::Node::standin_shaped`]).
    /// Not under the per-function check, whose wrapper keeps four
    /// registers and enters the stand-in in its shape.
    pub standin_protos: BTreeSet<u32>,
    /// The stack-locals check's planted control (`gbaa-lift --plant-slot
    /// AT`, `native/frame-locals`): the store of the instruction at this
    /// address, which must be to a slot printed as a Rust local, stores
    /// its value plus one. The native check skips the guest stack, so it
    /// must catch this where the slot's value reaches a global.
    pub plant_slot: Option<u32>,
    /// The lent-locals check's planted control (`gbaa-lift --plant-lent
    /// AT`, `native/lift-lent-print`): the store of the instruction at
    /// this address, which must be through a borrowed parameter (a
    /// `Lent`), stores its value plus one; the native check must catch it.
    pub plant_lent: Option<u32>,
    /// The division check's planted control (`gbaa-lift --plant-div=AT`,
    /// `native/lift-libgcc-div`): the call of libgcc's division at this
    /// address (its last instruction: a Thumb `bl`'s second half), which
    /// must print as `/` or `%` ([`FnPrinter::division`]),
    /// gives its value plus one; the native check must catch it.
    pub plant_div: Option<u32>,
    /// The caller-alignment check's planted control (`gbaa-lift
    /// --plant-aligned=KEY`, `native/lift-aligned-params`): the function
    /// at KEY is taken to be passed r0-r3 word-aligned whatever its
    /// callers pass, so a load through one drops its rotate; a guest-pc
    /// build's `ld32`/`ld16` must stop the program where one isn't.
    pub plant_aligned: Option<u32>,
    /// Shadow every stack local in the frame's bytes (`gbaa-lift
    /// --shadow-locals`): a local starts as its bytes, every store to it
    /// writes them too, and every load reads them and prints a line to
    /// stderr (`shadow local:`) where they differ from the local, which
    /// is where something the escape analysis didn't see wrote the frame.
    pub shadow_locals: bool,
    /// The synthetic large lift (`gbaa-lift --copies N`, [`modules`]): the
    /// functions' modules N times over under different names. 0 or 1: once.
    pub copies: usize,
    /// Data names and sizes (0: not known) by guest address, from the
    /// game's names files (`gbaa-lift --names DIR`): a RAM global that
    /// starts at one is named so, else `d_<address>`, and spans a sized
    /// datum an access reaches ([`globals`]).
    pub names: BTreeMap<u32, (String, u32)>,
    /// Function names by key, from the same files: each lifted function's
    /// entry is printed so, and a constant address in a named datum as
    /// its name ([`named`]; unit `native/lift-fn-names`). Not with
    /// `--copies`, whose copies would repeat them.
    pub fn_names: BTreeMap<u32, String>,
    /// Each function's source file by key, from the same files (`src`,
    /// `src/script_pokemon_util.c`): the function goes in that file's
    /// module ([`modules`]; unit `native/lift-modules-by-source`).
    pub fn_srcs: BTreeMap<u32, String>,
    /// The same files' types (`codegen::types`), when they give any: the
    /// report counts the constant RAM accesses that land on a named field
    /// of a typed global ([`typed_fields`]; unit
    /// `native/mirror-katam-names`).
    pub types: Option<std::sync::Arc<crate::types::Types>>,
    /// The same files' types where a field or global takes a family of
    /// their named values (`[values]`): a constant stored to or compared
    /// with one prints as its name (unit `native/lift-value-names`).
    pub values: Option<std::sync::Arc<crate::types::Types>>,
    /// The same files' types, prototypes and DWARF variables: accesses
    /// through a pointer they type print as its named fields ([`fields`];
    /// unit `native/lift-typed-access`). `None`: the files give no types,
    /// or `--no-field-types`.
    pub fields: Option<std::sync::Arc<fields::Maps>>,
    /// The same files' map, where it has a text table (its `[text]`, or
    /// the game's own, `crate::text::Table`): a constant pointing at text,
    /// or at a table of pointers to it, gets a `// text: …` comment above
    /// the statement that uses it, as the mod view's notes
    /// ([`crate::lower::word_note`]; unit `native/lift-text`). Comments
    /// only: `lines` leaves them out, `text_notes` counts them.
    pub text: Option<std::sync::Arc<crate::names::SourceMap>>,
    /// The same files' map, where it has `[locals]` or prototypes: a
    /// function's register locals and parameters take its variables'
    /// names where liveness agrees, else a comment
    /// ([`local_names`]; unit `native/lift-local-names`). `None` with
    /// `--no-local-names`.
    pub dwarf: Option<std::sync::Arc<crate::names::SourceMap>>,
    /// The same files' line table, where they have one: each row that
    /// starts a source line, as `file:line` by its instruction's address
    /// ([`line_starts`]). Its `// c/switch/main.c:42` comment prints above
    /// the statement that instruction starts, as the mod view's `[lines]`
    /// notes (unit `native/lift-line-comments`). Comments only: `lines`
    /// leaves them out, `line_notes` counts them.
    pub lines: BTreeMap<u32, String>,
    /// Literals the text module prints in place of the decoded ones, by
    /// static name (`gbaa-lift --text-edit FILE`; [`text_statics`]): an
    /// editor's edit, made by the lifter, for a mod's check.
    pub text_edits: BTreeMap<String, String>,
    /// A mod's cut functions (unit `native/lift-mod-cut`, [`cut`]): by
    /// key, the Rust that takes the place of the function's whole printed
    /// text (its entries, as `gbaa-lift --cut` cut them), after the names
    /// pass. Unlike a stand-in it keeps the lifted signature, so its
    /// callers are printed as for the lift. From a replace file's
    /// `[[cut]] entry = 0x…, name = "…", file = "src/….rs"`, whose files
    /// `gbaa-lift` reads into here.
    pub cuts: BTreeMap<u32, String>,
    /// The replace file's cut files, by key, relative to it.
    pub cut_files: BTreeMap<u32, String>,
    /// The ROM a replace file's cuts were cut from (`[mod] rom_sha1`).
    pub cut_rom: Option<String>,
    /// The functions whose printed text [`Lifted::cut_texts`] keeps
    /// (`gbaa-lift --cut`).
    pub cut_want: BTreeSet<u32>,
    /// Record each RAM access the lift resolves ([`Lifted::touches`];
    /// `gbaa-lift --find FIELD`, [`find_field`]).
    pub find_touches: bool,
    /// Build the functions and stop: [`Lifted::spans`] and nothing else
    /// (`gbaa-lift --find FIELD --route`, which needs no print).
    pub spans_only: bool,
    /// Where `Ram`'s globals are (`gbaa-lift --layout`): the guest's
    /// offsets, or the play layout's order ([`globals::Layout`]).
    pub layout: Layout,
    /// Function pointers as dense IDs (`gbaa-lift --fn-ids dense`, unit
    /// `native/fnref-dense`): each function whose every address the flow
    /// proved is its index in `DENSE` from 1 ([`dense_ids`]); else (`rom`,
    /// the default and the native check's) every function's ID is its key.
    pub fn_ids_dense: bool,
    /// Why the function addresses aren't followed (`skip_fn_flow = "…"`
    /// in the holes file): [`fnref::follow`] only feeds the report and
    /// stage B's metrics, and on a game it doesn't settle in a session
    /// (Metroid: 68 s a round, rounds growing). `None`: followed.
    pub skip_fn_flow: Option<String>,
    /// The program's allocators, by key (`allocators = [0x…]` in the
    /// holes file; unit `native/fnref-heap-sites`): functions that return
    /// a pointer to memory nothing else points to yet (`malloc`, a
    /// wrapper that zeroes it). The function flow gives each direct call
    /// of one an object of its own ([`fnref::heap_env`]: unless
    /// `GBAA_FNREF_HEAP=0`, when the list isn't looked at).
    pub allocators: BTreeSet<u32>,
    /// Find the hard holes only (`gbaa-lift --holes-only`; the hole
    /// report's lift, native/holes-match-lift): no heap pointers, no
    /// modules, and unless [`Holes::holes_flow`], no function-address
    /// flow. The heap changes no hole. The flow's complete callee sets
    /// can: the second summaries take each such indirect call as calling
    /// exactly those, so a summary hole may rest on one (one each in
    /// Minish Cap and Kirby & the Amazing Mirror, of the corpus). Without
    /// it this is the lift's [`Lifted::holes`] but those, in seconds to a
    /// few minutes; [`Lifted::files`] is empty and the report one line.
    pub holes_only: bool,
    /// The per-function check (`gbaa-lift --fn-check KEY`, unit
    /// `native/fn-check-any`): the functions checked, by key. Each keeps
    /// its replacement (its stand-in; with none, the lift itself, which a
    /// `--plant` in it makes wrong) and gets the lift printed again as the
    /// reference, `ref_f_<key>`; its `f_<key>` runs the check's driver
    /// (`native/fn_check.rs`, the crate's `fn_check.rs`), whose `main`
    /// runs the program headless under the checks.
    pub fn_check: BTreeMap<u32, FnCheck>,
    /// The budgets the holes file records for its stand-ins (`check = {…}`),
    /// which `--fn-check` uses for a function it names.
    pub checks: BTreeMap<u32, FnCheck>,
    /// With [`Holes::holes_only`], follow the function addresses too
    /// (`--flow`): the whole lift's holes exactly, at the flow's cost (up
    /// to about 20 minutes a game).
    pub holes_flow: bool,
    /// The helpers file's `[[helper]]`s (`gbaa-lift --helpers FILE`;
    /// [`helpers`], native/lift-helper-match): each region alike the one
    /// at its `like` site prints as a call of it.
    pub helpers: Vec<helpers::Spec>,
    /// Make every helper's body wrong (`gbaa-lift --plant-helper`), which
    /// the native check must catch.
    pub plant_helper: bool,
    /// The helpers whose own body is checked (`gbaa-lift --fn-check-helper
    /// NAME`, native/fn-check-helper), each with its seed and budget: at
    /// each call the region (`ref_h_<name>`) and the helpers file's body
    /// run from the same state ([`helpers::module`]), in the per-function
    /// check's build. One with no body of its own is a hard hole.
    pub fn_check_helpers: BTreeMap<String, FnCheck>,
    /// The bar past which a repeated region prints as a generated helper
    /// (readable/lift-helper-auto; [`helpers::generate`]): `gbaa-lift`
    /// reads it from lift-check.toml's `[generated_helpers]`. None makes
    /// none.
    pub generated_helpers: Option<helpers::Bar>,
}

/// A checked function's budget (`[[standin]] check = { seed = …, runs =
/// …, digest = "…" }` in the holes file, or `gbaa-lift --fn-check`'s
/// defaults): the seed of its variants, the runs to compare, and the
/// digest of the reference's ends that seed and budget gave, if recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FnCheck {
    pub seed: u64,
    pub runs: u32,
    pub digest: Option<u64>,
}

impl Default for FnCheck {
    fn default() -> FnCheck {
        FnCheck {
            seed: 1,
            runs: 2000,
            digest: None,
        }
    }
}

impl Holes {
    /// Parse a holes file: `[[standin]] entry = 0x…, why = "…", code =
    /// '''…'''` (and `lr = true` for [`Holes::lr`], `proto = true` for
    /// [`Holes::standin_protos`], `sp_to = [0x…]` for
    /// [`Holes::sp_to`], `check = { seed, runs,
    /// digest }` for [`Holes::checks`]), `[[jump]] at = 0x…, targets = [0x…], why = "…"`,
    /// `[[takes]]` ([`Holes::takes`]), `[[roots]]` ([`Holes::roots`]), `[[copy]]` ([`Holes::copies_seen`]),
    /// `[[stack]]` ([`Holes::stacks`]), `[[garbage]]` ([`Holes::garbage`]), `[[open_bus]] at = 0x…, why = "…"`
    /// ([`Holes::open_bus`]), and at the top, `skip_fn_flow =
    /// "why"` and `allocators = [0x…]` ([`Holes::allocators`]).
    pub fn parse(text: &str) -> Result<Holes, String> {
        let t: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
        let mut h = Holes::default();
        let int = |v: &toml::Value, what: &str| -> Result<u32, String> {
            v.as_integer()
                .map(|i| i as u32)
                .ok_or(format!("{what}: not an integer"))
        };
        let str_of = |e: &toml::Table, k: &str| -> Result<String, String> {
            e.get(k)
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or(format!("missing {k}"))
        };
        for (k, v) in &t {
            if k == "skip_fn_flow" {
                let why = v.as_str().ok_or("skip_fn_flow: not a string (why)")?;
                h.skip_fn_flow = Some(why.to_string());
                continue;
            }
            if k == "mod" {
                let m = v.as_table().ok_or("mod: not a table")?;
                if let Some(r) = m.get("rom_sha1") {
                    let r = r.as_str().ok_or("mod: rom_sha1: not a string")?;
                    h.cut_rom = Some(r.to_string());
                }
                continue;
            }
            if k == "allocators" {
                let list = v.as_array().ok_or("allocators: not a list of keys")?;
                for e in list {
                    h.allocators.insert(int(e, "allocators")?);
                }
                continue;
            }
            let list = v.as_array().ok_or(format!("{k}: not a list of tables"))?;
            for e in list {
                let e = e.as_table().ok_or(format!("{k}: not a table"))?;
                match k.as_str() {
                    "standin" => {
                        let entry = int(e.get("entry").ok_or("standin: missing entry")?, "entry")?;
                        h.standins
                            .insert(entry, (str_of(e, "code")?, str_of(e, "why")?));
                        if let Some(c) = e.get("check") {
                            let c = c.as_table().ok_or("standin: check: not a table")?;
                            let d = FnCheck::default();
                            let num = |k: &str| -> Result<Option<i64>, String> {
                                c.get(k)
                                    .map(|v| {
                                        v.as_integer()
                                            .ok_or(format!("standin: check: {k}: not an integer"))
                                    })
                                    .transpose()
                            };
                            let digest = match c.get("digest") {
                                None => None,
                                Some(v) => Some(
                                    v.as_str()
                                        .and_then(|t| u64::from_str_radix(t, 16).ok())
                                        .ok_or("standin: check: digest: not a hex string")?,
                                ),
                            };
                            h.checks.insert(
                                entry,
                                FnCheck {
                                    seed: num("seed")?.map_or(d.seed, |v| v as u64),
                                    runs: num("runs")?.map_or(d.runs, |v| v as u32),
                                    digest,
                                },
                            );
                        }
                        if let Some(v) = e.get("sp_to") {
                            let ks = v
                                .as_array()
                                .ok_or("standin: sp_to: not a list of keys")?
                                .iter()
                                .map(|v| int(v, "sp_to"))
                                .collect::<Result<Vec<_>, _>>()?;
                            h.sp_to.insert(entry, ks);
                        }
                        match e.get("lr") {
                            None => {}
                            Some(v) => match v.as_bool() {
                                Some(true) => {
                                    h.lr.insert(entry);
                                }
                                Some(false) => {}
                                None => return Err("standin: lr: not a bool".into()),
                            },
                        }
                        match e.get("proto") {
                            None => {}
                            Some(v) => match v.as_bool() {
                                Some(true) => {
                                    h.standin_protos.insert(entry);
                                }
                                Some(false) => {}
                                None => return Err("standin: proto: not a bool".into()),
                            },
                        }
                    }
                    "cut" => {
                        let entry = int(e.get("entry").ok_or("cut: missing entry")?, "entry")?;
                        h.cut_files.insert(entry, str_of(e, "file")?);
                    }
                    "jump" => {
                        let at = int(e.get("at").ok_or("jump: missing at")?, "at")?;
                        let targets = e
                            .get("targets")
                            .and_then(|v| v.as_array())
                            .ok_or("jump: missing targets")?
                            .iter()
                            .map(|v| int(v, "targets"))
                            .collect::<Result<Vec<_>, _>>()?;
                        h.jumps.insert(at, (targets, str_of(e, "why")?));
                    }
                    "takes" => {
                        let entry = int(e.get("entry").ok_or("takes: missing entry")?, "entry")?;
                        let sites = e
                            .get("sites")
                            .and_then(|v| v.as_array())
                            .ok_or("takes: missing sites")?
                            .iter()
                            .map(|v| int(v, "sites"))
                            .collect::<Result<Vec<_>, _>>()?;
                        if h.takes.insert(entry, (sites, str_of(e, "why")?)).is_some() {
                            return Err(format!("takes: {entry:#010x} twice"));
                        }
                    }
                    "copy" => {
                        let field = |f: &str| -> Result<u32, String> {
                            int(e.get(f).ok_or(format!("copy: missing {f}"))?, f)
                        };
                        let roots = e
                            .get("roots")
                            .and_then(|v| v.as_array())
                            .ok_or("copy: missing roots")?
                            .iter()
                            .map(|v| int(v, "roots"))
                            .collect::<Result<Vec<_>, _>>()?;
                        h.copies_seen.push(SeenCopy {
                            src: field("src")?,
                            dst: field("dst")?,
                            len: field("len")?,
                            roots,
                            why: str_of(e, "why")?,
                        });
                    }
                    "roots" => {
                        let why = str_of(e, "why")?;
                        let keys = e
                            .get("keys")
                            .and_then(|v| v.as_array())
                            .ok_or("roots: missing keys")?;
                        for v in keys {
                            let k = int(v, "keys")?;
                            if !(0x0800_0000..0x0A00_0000).contains(&(k & !1)) {
                                return Err(format!("roots: {k:#010x} is outside the ROM"));
                            }
                            if h.roots.insert(k, why.clone()).is_some() {
                                return Err(format!("roots: {k:#010x} twice"));
                            }
                        }
                    }
                    "open_bus" => {
                        let at = int(e.get("at").ok_or("open_bus: missing at")?, "at")?;
                        if h.open_bus.insert(at, str_of(e, "why")?).is_some() {
                            return Err(format!("open_bus: {at:#010x} twice"));
                        }
                    }
                    "stack" | "garbage" => {
                        let field = |f: &str| -> Result<u32, String> {
                            int(e.get(f).ok_or(format!("{k}: missing {f}"))?, f)
                        };
                        let (start, end) = (field("start")?, field("end")?);
                        if start >= end {
                            return Err(format!("{k}: {start:#010x} not below {end:#010x}"));
                        }
                        let why = str_of(e, "why")?;
                        if k == "stack" {
                            h.stacks.push(SeenStack { start, end, why });
                            continue;
                        }
                        let in_ram = |lo: u32, hi: u32| start >= lo && end <= hi;
                        if !in_ram(0x0200_0000, 0x0204_0000) && !in_ram(0x0300_0000, 0x0300_8000) {
                            return Err(format!(
                                "garbage: {start:#010x}..{end:#010x} isn't inside EWRAM or IWRAM"
                            ));
                        }
                        h.garbage.push(SeenGarbage { start, end, why });
                    }
                    _ => return Err(format!("unknown table {k}")),
                }
            }
        }
        Ok(h)
    }
}

/// One `[[copy]]` of the holes file ([`Holes::copies_seen`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenCopy {
    pub src: u32,
    pub dst: u32,
    pub len: u32,
    pub roots: Vec<u32>,
    pub why: String,
}

/// One `[[stack]]` of the holes file ([`Holes::stacks`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenStack {
    pub start: u32,
    pub end: u32,
    pub why: String,
}

/// One `[[garbage]]` of the holes file ([`Holes::garbage`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenGarbage {
    pub start: u32,
    pub end: u32,
    pub why: String,
}

/// A hard hole: the function, the instruction, its kind, and what it is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hole {
    pub func: u32,
    pub at: u32,
    pub kind: HoleKind,
    pub what: String,
}

/// What kind of hard hole: the lift's count by kind, which the hole
/// report (`gbaa-holes`, native/holes-match-lift) prints as its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HoleKind {
    /// An indirect jump Recovery left unresolved and the holes file
    /// gives no targets for.
    Jump,
    /// A jump to ROM where discovery (and the gap decoding) found no code.
    NoCode,
    /// An undefined instruction that isn't a compiler's trap.
    Undefined,
    /// `msr`, `mrs`, a user-bank transfer, an exception return or a stack
    /// switch outside the reset and the IRQ wrappers.
    Cpu,
    /// A BIOS call the library doesn't have.
    Bios,
    /// A function whose summary has a hard hole
    /// (`analysis::holes::SUMMARY_HARD`), once.
    Summary,
    /// A call to a function that takes r4-r11 from its callers that
    /// can't pass them.
    Takes,
    /// The holes file names something that isn't there (a stand-in, a
    /// `[[takes]]`, a `[[copy]]`), or a check's plant missed.
    HolesFile,
}

impl HoleKind {
    pub const ALL: [HoleKind; 8] = [
        HoleKind::Jump,
        HoleKind::NoCode,
        HoleKind::Undefined,
        HoleKind::Cpu,
        HoleKind::Bios,
        HoleKind::Summary,
        HoleKind::Takes,
        HoleKind::HolesFile,
    ];

    /// The kind's short name: a column of the hole report's table.
    pub fn name(self) -> &'static str {
        match self {
            HoleKind::Jump => "jumps",
            HoleKind::NoCode => "no code",
            HoleKind::Undefined => "undefined",
            HoleKind::Cpu => "CPU state",
            HoleKind::Bios => "BIOS",
            HoleKind::Summary => "summaries",
            HoleKind::Takes => "r4-r11 not passed",
            HoleKind::HolesFile => "holes file",
        }
    }
}

/// `holes`' count of each kind, in [`HoleKind::ALL`]'s order.
pub fn holes_by_kind(holes: &[Hole]) -> [usize; 8] {
    let mut n = [0; 8];
    for h in holes {
        n[HoleKind::ALL.iter().position(|&k| k == h.kind).unwrap()] += 1;
    }
    n
}

impl std::fmt::Display for Hole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "hard hole in f_{:08x} at {:#010x}: {}",
            self.func, self.at, self.what
        )
    }
}

/// A lifted program.
pub struct Lifted {
    /// The crate's sources: `(path under src/, text)`, `main.rs` first
    /// ([`modules`]).
    pub files: Vec<(String, String)>,
    /// The hard holes no stand-in covers: the crate won't build.
    pub holes: Vec<Hole>,
    /// What was lifted, and the soft holes counted: ends with
    /// [`Lifted::metrics`]' lines.
    pub report: String,
    /// The counts the bars hold ([`metrics`]).
    pub metrics: Metrics,
    /// By key, the printed text (as the crate has it, names and all) of
    /// the functions of [`Holes::cut_want`] and [`Holes::cuts`], as lifted:
    /// before a cut takes its place.
    pub cut_texts: BTreeMap<u32, String>,
    /// At `--fn-ids dense`, the ROM words the crate's copy of the ROM
    /// holds as IDs: by address, the ID ([`dense_ids`]).
    pub dense_words: BTreeMap<u32, u32>,
    /// With [`Holes::find_touches`], each load and store of a printed
    /// function whose RAM place the lift knows ([`find_field`]).
    pub touches: Vec<find_field::Touch>,
    /// With [`Holes::find_touches`], each block of each function built
    /// (RAM copies' at their RAM addresses): `(first instruction, end,
    /// function key)`, for [`find_route`] to name the function a pc is in.
    pub spans: Vec<(u32, u32, u32)>,
    /// Where each block's `pc` was taken out of the modules
    /// ([`pc_marks`]): the crate's `pcs.txt`.
    pub pc_table: String,
    /// Every repeated pure region, `clones.txt` ([`clones::list`]; the
    /// report has the top of it).
    pub clones: String,
}
