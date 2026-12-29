//! DWARF names for a lifted function's register locals and parameters
//! (unit `native/lift-local-names`), only where liveness agrees, from the names files' `[locals]`
//! and prototypes.
//!
//! - A register's local `rN` takes a variable's name when the variable
//!   is in rN wherever the function touches rN: every read and write of
//!   rN (but a `push`'s save of the caller's value and a `pop`'s restore)
//!   is in that variable's ranges and in no other variable's of rN, every
//!   block rN is live into starts in them, the value rN comes in with is
//!   read only by a `push` (but a parameter's, in r0-r3), and every
//!   value written to the local fits the
//!   variable's C type ([`crate::dwarf::fits`]: agbcc keeps a variable in
//!   one register for its whole scope, so a register it reuses there for
//!   a temporary shows only in its type).
//! - A parameter register the prototype names takes that name where its
//!   local is never written: it is the argument throughout. A plain
//!   entry's `aN` argument (a body behind `Regs::call`) takes it too.
//! - A register reused for unrelated values is first split into its
//!   webs ([`super::reg_split`], unit `readable/register-split`), each
//!   named by [`split`] where that names a web the whole register's name
//!   doesn't fit or the whole has none; [`plan`] leaves those registers.
//!   A web that holds none of the variable's values ([`strays`]: the
//!   caller's value, a dead write, a statement's temporary, a value only
//!   copied into another variable's register) keeps the register's name
//!   even where the rest take the variable's (unit
//!   `readable/names-in-range`: agbcc's ranges are the whole scope, so a
//!   range can't tell them apart, and a wrong name is worse than none).
//! - Any other variable in a register the function touches gets a
//!   comment where its range starts, after its block's `pc`:
//!   `// dwarf r0: fixedPersonality`. Comments, so `lines` leaves them out
//!   ([`LOCAL_NOTE`]); the metrics count names (`locals_named`) and
//!   comments (`locals_noted`).
//!
//! A name is an identifier change over the function's text, never inside
//! a string or a comment, and only to a word the function's text doesn't
//! already have (so nothing it calls or reads is shadowed). The adapter
//! `a_<key>` keeps its registers.

use crate::func::Func;
use crate::names::{Home, SourceMap};
use analysis::ir::Op;
use std::collections::{BTreeMap, BTreeSet};

/// The start of a register variable's comment: lines starting so are
/// left out of `lines`.
pub const LOCAL_NOTE: &str = "// dwarf ";

/// What one function's text takes from DWARF ([`plan`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Naming {
    /// Words of the printed text and their names.
    pub renames: BTreeMap<String, String>,
    /// Comments by block key: printed after the block's `pc`.
    pub notes: BTreeMap<u32, Vec<String>>,
    /// Variables and parameters named.
    pub named: usize,
}

/// What liveness says of one function, as the printer has it
/// ([`super::FnPrinter::dead_writes`]).
pub struct Facts<'a> {
    pub f: &'a Func,
    /// Writes left out, by block and inst.
    pub dead: &'a BTreeMap<u32, Vec<bool>>,
    /// Writes printed as `let`s of their own, by block and inst.
    pub local: &'a BTreeMap<u32, Vec<Option<super::live::Local>>>,
    /// What is live at each block's start.
    pub live_in: &'a BTreeMap<u32, super::live::Live>,
}

/// One register's accesses in a function: the guest address of each read
/// and write that is the variable's (not a save or restore), whether rN
/// is live into a block (its start address), and the values printed
/// writes put in its local, each fitting a type or not.
#[derive(Default)]
struct Uses {
    at: Vec<u32>,
    /// The block key of each of `at`.
    at_block: Vec<u32>,
    live_into: Vec<(u32, bool)>,
    /// The block key of each of `live_into`.
    live_keys: Vec<u32>,
    /// The value rN has at entry may be read but by a `push`: something
    /// in the entry block reads it before writing rN, or nothing there
    /// writes rN (it goes on into another block).
    entry_read: bool,
    /// (block key, inst) of each write printed to the local.
    writes: Vec<(u32, usize)>,
}

fn uses(facts: &Facts, r: usize) -> Uses {
    let mut u = Uses::default();
    let bit = super::live::reg(r);
    for (&k, gb) in &facts.f.blocks {
        let insts = &gb.block.insts;
        if facts.live_in.get(&k).is_some_and(|l| l & bit != 0) {
            u.live_into.push((k & !1, k == facts.f.entry));
            u.live_keys.push(k);
        }
        // An `ldm`'s or `stm`'s accesses (a `push`, a `pop`).
        let mut multiple = vec![false; insts.len()];
        let mut m = false;
        for (i, inst) in insts.iter().enumerate() {
            match inst.op {
                Op::Insn(_) => m = false,
                Op::Timing(analysis::ir::Timing::Block(_)) => m = true,
                _ => {}
            }
            multiple[i] = m;
        }
        // Reads only a `push` stores: the caller's value saved.
        let mut stored = vec![false; insts.len()];
        let mut used = vec![false; insts.len()];
        for (i, inst) in insts.iter().enumerate() {
            for o in inst.op.operands().into_iter().chain(inst.guard) {
                match inst.op {
                    Op::Store { value, addr, .. } if multiple[i] && o == value && o != addr => {
                        stored[o.index()] = true
                    }
                    _ => used[o.index()] = true,
                }
            }
        }
        if k == facts.f.entry {
            u.entry_read = true;
            for (i, inst) in insts.iter().enumerate() {
                match inst.op {
                    Op::GetReg(q) if q.index() == r && (used[i] || !stored[i]) => break,
                    Op::SetReg(q, _) if q.index() == r && inst.guard.is_none() => {
                        u.entry_read = false;
                        break;
                    }
                    _ => {}
                }
            }
        }
        let mut cur = k & !1;
        for (i, inst) in insts.iter().enumerate() {
            match inst.op {
                Op::Insn(a) => cur = a,
                Op::GetReg(q) if q.index() == r && (used[i] || !stored[i]) => {
                    u.at.push(cur);
                    u.at_block.push(k);
                }
                Op::SetReg(q, v) if q.index() == r => {
                    // A `pop`'s restore of the caller's value.
                    let restore =
                        multiple[v.index()] && matches!(insts[v.index()].op, Op::Load { .. });
                    if !restore {
                        u.at.push(cur);
                        u.at_block.push(k);
                    }
                    let dead = facts.dead.get(&k).and_then(|d| d.get(i).copied());
                    let local = facts.local.get(&k).and_then(|l| l.get(i)).cloned();
                    if dead != Some(true) && local.flatten().is_none() && !restore {
                        u.writes.push((k, i));
                    }
                }
                _ => {}
            }
        }
    }
    u
}

impl Uses {
    /// The accesses in blocks `pcs` only: one web's
    /// ([`super::reg_split`]), which holds the entry's value or not.
    fn within(&self, pcs: &BTreeSet<u32>, entry: bool) -> Uses {
        let at = |v: &[u32], keys: &[u32]| -> Vec<u32> {
            v.iter()
                .zip(keys)
                .filter(|(_, k)| pcs.contains(k))
                .map(|(&a, _)| a)
                .collect()
        };
        let keep = |k: &u32| pcs.contains(k);
        Uses {
            at: at(&self.at, &self.at_block),
            at_block: self.at_block.iter().copied().filter(keep).collect(),
            live_into: self
                .live_into
                .iter()
                .zip(&self.live_keys)
                .filter(|(_, k)| pcs.contains(k))
                .map(|(&l, _)| l)
                .collect(),
            live_keys: self.live_keys.iter().copied().filter(keep).collect(),
            entry_read: entry && self.entry_read,
            writes: self
                .writes
                .iter()
                .copied()
                .filter(|(k, _)| pcs.contains(k))
                .collect(),
        }
    }
}

/// DWARF names for a function's frame locals (`lN`, [`super::frame::Local`];
/// readable/stack-slot-locals): a local takes a variable's name when the
/// names files home it at the local's first byte (`slot = s`, from sp
/// after the prologue, `base` bytes from the entry sp) in no more bytes
/// than the local has (agbcc spills a `u8` as a word), and every variable
/// they home in the local's bytes is that one (C scopes sharing a slot
/// leave it `lN`). A local printed as bytes (`[u8; N]`, a lent object
/// of no type) adds `_bytes` to a scalar's name so indexing it reads
/// as picking bytes of that scalar. `locals`: each local's name, bytes
/// `lo..hi` from the entry sp, and whether it prints as bytes. As
/// [`plan`]'s, a name is only one the function's `words`
/// don't have, nor `taken` (other renames' names).
pub fn frame_names(
    names: &SourceMap,
    entry: u32,
    base: i32,
    locals: &[(String, i32, i32, bool)],
    words: &BTreeSet<String>,
    taken: &BTreeSet<String>,
) -> BTreeMap<String, String> {
    let vars = names.locals.get(&entry).map_or(&[][..], Vec::as_slice);
    let t = &names.typed;
    // Each variable's name, bytes, and whether it is an aggregate.
    let homes: Vec<(&str, i32, i32, bool)> = vars
        .iter()
        .filter_map(|v| {
            let Home::Slot(k) = v.home else { return None };
            let ty = t.of_c(v.ty.as_deref()?)?;
            let n = t.size(&ty) as i32;
            let agg = matches!(ty, crate::types::Ty::Array(..) | crate::types::Ty::Named(_));
            (n > 0).then_some((v.name.as_str(), base + k, base + k + n, agg))
        })
        .collect();
    let mut out = BTreeMap::new();
    let mut used: BTreeSet<String> = taken.clone();
    for (l, lo, hi, bytes) in locals {
        if !words.contains(l) {
            continue;
        }
        let over: Vec<&(&str, i32, i32, bool)> =
            homes.iter().filter(|h| h.1 < *hi && *lo < h.2).collect();
        let Some(&&(name, a, z, agg)) = over.first() else {
            continue;
        };
        if a != *lo || z > *hi || over.iter().any(|h| h.0 != name) {
            continue;
        }
        let Some(id) = names.lift_local_ident(name) else {
            continue;
        };
        let id = if *bytes && !agg {
            format!("{id}_bytes")
        } else {
            id
        };
        if words.contains(&id)
            || used.contains(&id)
            || printers(&id)
            || syn::parse_str::<syn::Ident>(&id).is_err()
        {
            continue;
        }
        used.insert(id.clone());
        out.insert(l.clone(), id);
    }
    out
}

/// Whether `w` is one of the printer's own names: `r4`, `v12`, `l8`,
/// `a0`, `f_08000101` and the like, `g` and `sp`.
pub(crate) fn printers(w: &str) -> bool {
    let b = w.as_bytes();
    let digits = |r: &[u8]| !r.is_empty() && r.iter().all(u8::is_ascii_digit);
    let hex = |r: &[u8]| !r.is_empty() && r.iter().all(u8::is_ascii_hexdigit);
    match b {
        [b'f' | b'x' | b'a', b'_', rest @ ..] => hex(rest),
        [b'r' | b'v' | b'l' | b'a' | b'b', rest @ ..] => digits(rest),
        _ => ["g", "sp"].contains(&w),
    }
}

/// The words of a function's printed text that a name must not be: all
/// but a comment's and those of a one-line entry that only calls another (`x_` calling
/// the body in `f_` with `s: Regs`), which is a function of its own and
/// has no register local or argument to rename.
pub fn words_of(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for l in text.lines() {
        // A comment's words name nothing.
        if l.trim_start().starts_with("//") {
            continue;
        }
        let own = |w: &str| {
            let b = w.as_bytes();
            matches!(b, [b'r' | b'a', d @ ..] if !d.is_empty() && d.iter().all(u8::is_ascii_digit))
        };
        let one_line = l.starts_with("pub fn ") && l.trim_end().ends_with('}');
        if !one_line || super::rust_identifiers(l).any(own) {
            out.extend(super::rust_identifiers(l));
        }
    }
    out.into_iter().map(str::to_owned).collect()
}

/// The names for function `f`'s text. `words`: every word of its printed
/// text (entries included); `written`: the words it assigns; `skip`: the
/// registers [`split`] named web by web, left as they are.
pub fn plan(
    names: &SourceMap,
    facts: &Facts,
    words: &BTreeSet<String>,
    written: &BTreeSet<String>,
    skip: &BTreeSet<u8>,
) -> Naming {
    let f = facts.f;
    let mut out = Naming::default();
    let locals = names.locals.get(&f.entry).map_or(&[][..], Vec::as_slice);
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let ok = |id: &str, taken: &BTreeSet<String>| {
        !words.contains(id)
            && !taken.contains(id)
            && !printers(id)
            && syn::parse_str::<syn::Ident>(id).is_ok()
    };
    // The C names: the prototype's are the readable form's identifiers.
    let proto = names.typed.proto_of(f.entry);
    let proto_names = proto_names(names, f.entry);
    let proto_name = |r: usize| proto_names[r].clone();
    // A borrowed parameter (`pN: Lent<'_>`, native/lift-lent-print) takes
    // its prototype name; the register copy beside it (`let rN =
    // pN.addr()`) keeps its own, and a variable DWARF homes elsewhere
    // under that name (agbcc's `mov r6, r0`) is the Lent, no note.
    let mut lent_named: BTreeSet<String> = BTreeSet::new();
    let mut lent_regs: BTreeSet<usize> = BTreeSet::new();
    for r in 0..4 {
        let lent = format!("p{r}");
        if !words.contains(&lent) {
            continue;
        }
        lent_regs.insert(r);
        if let Some(id) = proto_name(r)
            && ok(&id, &taken)
        {
            out.renames.insert(lent, id.clone());
            taken.insert(id.clone());
            lent_named.insert(id);
            out.named += 1;
        }
    }
    let mut noted: BTreeSet<(usize, u8)> = BTreeSet::new();
    for r in 0..13u8 {
        let reg = format!("r{r}");
        let vars: Vec<usize> = (0..locals.len())
            .filter(|&n| locals[n].home == Home::Reg(r))
            .collect();
        if vars.is_empty() {
            continue;
        }
        let u = uses(facts, usize::from(r));
        if u.at.is_empty() && u.live_into.is_empty() {
            // The function never touches rN: nothing to name.
            continue;
        }
        let holds = |n: usize, a: u32| locals[n].from <= a && a < locals[n].to;
        let chosen = var_of(f, locals, &vars, r, &u)
            .filter(|_| words.contains(&reg) && !skip.contains(&r))
            .and_then(|name| names.lift_local_ident(name))
            .filter(|id| ok(id, &taken));
        if skip.contains(&r) {
            continue;
        }
        match chosen {
            Some(id) => {
                taken.insert(id.clone());
                out.renames.insert(reg, id);
                out.named += 1;
            }
            None => {
                // A comment where each variable's range starts.
                for &n in &vars {
                    let l = &locals[n];
                    let lent = names
                        .lift_local_ident(&l.name)
                        .is_some_and(|id| lent_named.contains(&id));
                    if lent || !u.at.iter().any(|&a| holds(n, a)) || !noted.insert((n, r)) {
                        continue;
                    }
                    let Some(k) = block_at(f, l.from, l.to) else {
                        continue;
                    };
                    out.notes
                        .entry(k)
                        .or_default()
                        .push(format!("{LOCAL_NOTE}r{r}: {}", l.name));
                }
            }
        }
    }
    // Parameters by the prototype: a register local never written, and
    // a plain entry's `aN`.
    if proto.is_some() {
        for r in (0..4).filter(|r| !lent_regs.contains(r)) {
            let Some(id) = proto_name(r) else {
                continue;
            };
            let reg = format!("r{r}");
            let arg = format!("a{r}");
            let mut any = false;
            if !out.renames.contains_key(&reg)
                && words.contains(&reg)
                && !written.contains(&reg)
                && ok(&id, &taken)
            {
                out.renames.insert(reg, id.clone());
                any = true;
            }
            // Its own name, or the one rN took, may name aN too.
            if words.contains(&arg) && (any || ok(&id, &taken)) {
                out.renames.insert(arg, id.clone());
                any = true;
            }
            if any {
                taken.insert(id);
                out.named += 1;
            }
        }
    }
    out
}

/// The prototype's name of each argument register r0-r3 of function
/// `entry`, as an identifier ([`SourceMap::lift_local_ident`]): none for a
/// register the prototype passes nothing in.
pub fn proto_names(names: &SourceMap, entry: u32) -> [Option<String>; 4] {
    let raw = names
        .functions
        .get(&entry)
        .and_then(|i| crate::dwarf::proto_params(i.proto.as_deref()?, &i.name))
        .map(|(_, ps)| ps)
        .unwrap_or_default();
    let proto = names.typed.proto_of(entry);
    std::array::from_fn(|r| {
        let (_, _) = proto?.args.get(r)?.as_ref()?;
        names.lift_local_ident(raw.get(r)?.0.as_deref()?)
    })
}

/// Whether the prototype declares each argument register r0-r3 of
/// function `entry` a signed integer (`s32`, `s16`, `int`, …).
pub fn proto_signed(names: &SourceMap, entry: u32) -> [bool; 4] {
    let raw = names
        .functions
        .get(&entry)
        .and_then(|i| crate::dwarf::proto_params(i.proto.as_deref()?, &i.name))
        .map(|(_, ps)| ps)
        .unwrap_or_default();
    std::array::from_fn(|r| {
        raw.get(r)
            .and_then(|p| names.typed.of_c(&p.1))
            .is_some_and(|t| t.signed())
    })
}

/// What naming a function's register locals web by web gives
/// ([`split`]; unit `readable/register-split`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Split {
    /// Each renamed token's bytes in the body, and its name.
    pub edits: Vec<((usize, usize), String)>,
    /// The entries' registers renamed: their declaration now a web's.
    pub entry_renames: BTreeMap<String, String>,
    /// Locals declared at the body's start (`let mut x: u32 = 0;`): a web
    /// that doesn't hold the entry's value reads no first value.
    pub decls: Vec<String>,
    /// The registers split, which [`plan`] then leaves.
    pub regs: BTreeSet<u8>,
    /// Variables named.
    pub named: usize,
    /// Webs named for the type of the `Ref` they hold.
    pub typed: usize,
    /// Locals a split added (webs of a register, less one each).
    pub added: usize,
    /// Registers a read of which in the body may be another value than
    /// their DWARF variable's: a web of theirs read there is a stray
    /// ([`strays`]) or holds a pointer an integer's name doesn't fit.
    /// [`super::value_names`] names no copy of them by DWARF.
    pub doubt: BTreeSet<u8>,
}

/// Which of register rN's webs `ws` in `body` hold no value of its DWARF
/// variable, whatever its range says (agbcc's ranges are a variable's
/// whole scope, so a register's other values sit inside it; unit
/// `readable/names-in-range`):
///
/// - the value it comes in with, but a parameter's in r0-r3: the
///   caller's, which a `push` saves;
/// - a value nothing reads: a write no C variable needs (a dead store
///   the printer keeps);
/// - a statement's temporary: every access of the web is under one `//
///   file:N` note, and it is written there (a C variable is set by one
///   statement and read by another; a value set and read in one
///   statement is the compiler's);
/// - a value only copied into another register that a different DWARF
///   variable lives in (`r3 = r7;` where r3 is `var`): that variable's
///   value, computed in rN first.
pub fn strays(
    body: &str,
    ws: &[super::reg_split::Web],
    r: u8,
    locals: &[crate::names::Local],
    vars: &[usize],
) -> Vec<bool> {
    let param = vars.iter().any(|&n| locals[n].param) && r < 4;
    // The line notes' starts and text, in order.
    let mut notes: Vec<(usize, &str)> = Vec::new();
    let mut at = 0;
    for l in body.split_inclusive('\n') {
        if super::is_line_note(l.trim_end()) {
            notes.push((at, l.trim()));
        }
        at += l.len();
    }
    let note_of = |p: usize| {
        let i = notes.partition_point(|&(s, _)| s < p);
        (i > 0).then(|| notes[i - 1].1)
    };
    let ours: BTreeSet<&str> = vars.iter().map(|&n| locals[n].name.as_str()).collect();
    // A register `rM` (M not N) a variable other than rN's lives in.
    let other_var = |w: &str| {
        w.strip_prefix('r')
            .and_then(|d| d.parse::<u8>().ok())
            .filter(|&m| m != r && m < 13)
            .is_some_and(|m| {
                locals
                    .iter()
                    .any(|l| l.home == Home::Reg(m) && !ours.contains(l.name.as_str()))
            })
    };
    ws.iter()
        .map(|w| {
            if w.entry {
                return !param;
            }
            if w.reads == 0 {
                return true;
            }
            let lines: BTreeSet<Option<&str>> = w.at.iter().map(|&(s, _)| note_of(s)).collect();
            if !w.writes.is_empty() && lines.len() == 1 && lines.iter().all(Option::is_some) {
                return true;
            }
            // Every read a whole statement `rM = rN;`.
            w.at.iter()
                .filter(|a| !w.writes.contains(a))
                .all(|&(s, e)| {
                    let ls = body[..s].rfind('\n').map_or(0, |i| i + 1);
                    let le = body[e..].find('\n').map_or(body.len(), |i| e + i);
                    body[ls..s]
                        .trim_start()
                        .strip_suffix(" = ")
                        .is_some_and(&other_var)
                        && &body[e..le] == ";"
                })
        })
        .collect()
}

/// The register locals of `body` (the function's text after its
/// entries) apart by their webs ([`super::reg_split::webs`]), where that
/// names a web DWARF can't name with the rest: each web takes the DWARF
/// variable of its register at its own accesses (the blocks it is printed
/// in, [`Uses::within`]), as [`plan`] names a whole register, and webs of
/// one variable are one local. Where the whole register takes no name, a
/// variable names only a web it alone fits (agbcc's ranges are a
/// variable's whole scope, where the register's temporaries fit too). A web an integer's name would fit but that
/// holds a pointer ([`super::reg_split::pointer_of`]) takes no name: the
/// register reused for a temporary; one a `Ref` is made of or given is
/// named for its type. The webs no name fits stay one local, the
/// register's. A web of r0-r3 a call wrote takes no new name: the
/// callee's value. A register is split only where its webs' names differ
/// from what [`plan`] gives it whole: a web named where the whole register
/// isn't, or a web left out of the whole's name. A stray web ([`strays`])
/// takes no name, and a dead one (nothing reads it) keeps the register's
/// where the whole takes a variable's.
pub fn split(
    names: &SourceMap,
    facts: &Facts,
    webs: &BTreeMap<String, Vec<super::reg_split::Web>>,
    body: &str,
    words: &BTreeSet<String>,
) -> Split {
    let f = facts.f;
    let mut out = Split::default();
    let locals = names.locals.get(&f.entry).map_or(&[][..], Vec::as_slice);
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let ok = |id: &str, taken: &BTreeSet<String>| {
        !words.contains(id)
            && !taken.contains(id)
            && !printers(id)
            && syn::parse_str::<syn::Ident>(id).is_ok()
    };
    for (reg, ws) in webs {
        let Some(r) = reg.strip_prefix('r').and_then(|d| d.parse::<u8>().ok()) else {
            continue;
        };
        if r > 12 {
            continue;
        }
        let vars: Vec<usize> = (0..locals.len())
            .filter(|&n| locals[n].home == Home::Reg(r))
            .collect();
        let u = uses(facts, usize::from(r));
        let whole = (!vars.is_empty())
            .then(|| var_of(f, locals, &vars, r, &u))
            .flatten();
        let whole_id = whole
            .and_then(|v| names.lift_local_ident(v))
            .filter(|id| ok(id, &taken));
        let ty_of = |name: &str| {
            vars.iter()
                .find(|&&n| locals[n].name == name)
                .and_then(|&n| locals[n].ty.as_deref())
        };
        let ptrs: Vec<super::reg_split::Pointer> = ws
            .iter()
            .map(|w| super::reg_split::pointer_of(body, w))
            .collect();
        // Each web's DWARF variable. Where the whole register has one,
        // each web takes it but one a `Ref` is made of or given, which
        // an integer's name doesn't fit (the whole one's type wrong).
        // Else a web takes the variable of its own accesses
        // ([`Uses::within`]) but one holding a pointer an integer's name
        // doesn't fit, or, in r0-r3, a call's result (the callee's
        // value); and a variable names a web only where it fits one web
        // alone: agbcc's ranges are the variable's whole scope, so a
        // register's temporaries there fit its name as well as the
        // variable's own value does. A web nothing reads goes with the
        // register's declaration.
        let pointer_var = |v: &str| ty_of(v).is_some_and(|t| t.contains('*') || t.contains('['));
        // A web that holds none of the variable's values takes no name
        // ([`strays`]).
        let stray = if vars.is_empty() {
            vec![false; ws.len()]
        } else {
            strays(body, ws, r, locals, &vars)
        };
        let web_vars: Vec<Option<&str>> = match whole {
            Some(v) => ptrs
                .iter()
                .zip(&stray)
                .map(|(p, &st)| ((pointer_var(v) || !p.typed) && !st).then_some(v))
                .collect(),
            None => {
                let each: Vec<Option<&str>> = ws
                    .iter()
                    .zip(&ptrs)
                    .zip(&stray)
                    .map(|((w, p), &st)| {
                        if vars.is_empty() || w.reads == 0 || st {
                            return None;
                        }
                        let v = var_of_web(f, locals, &vars, r, &u.within(&w.pcs, w.entry))?;
                        let veto = !pointer_var(v) && p.any;
                        let callee = r < 4 && super::reg_split::callee_value(body, w);
                        (!veto && !callee).then_some(v)
                    })
                    .collect();
                each.iter()
                    .map(|v| v.filter(|v| each.iter().filter(|x| *x == &Some(*v)).count() == 1))
                    .collect()
            }
        };
        // Each variable's identifier; one taken already leaves its webs
        // unnamed.
        let mut ids: BTreeMap<&str, String> = BTreeMap::new();
        for v in web_vars.iter().flatten() {
            if ids.contains_key(v) {
                continue;
            }
            if let Some(id) = names.lift_local_ident(v)
                && ok(&id, &taken)
            {
                ids.insert(v, id);
            }
        }
        let mut id_of: Vec<Option<String>> = web_vars
            .iter()
            .map(|v| v.and_then(|v| ids.get(v).cloned()))
            .collect();
        // A web no variable names that a `Ref` is made of or given takes
        // its type's name (`object_event`, as a `let` does,
        // [`super::value_names`]): one name a type, webs of one type one
        // local.
        let mut by_type: BTreeMap<String, String> = BTreeMap::new();
        let mut typed = 0;
        for (i, p) in ptrs.iter().enumerate() {
            if id_of[i].is_some() || !p.typed || ws[i].reads == 0 {
                continue;
            }
            let Some(base) = &p.name else {
                continue;
            };
            if let Some(n) = by_type.get(base) {
                id_of[i] = Some(n.clone());
                continue;
            }
            let free = (1..10)
                .map(|k| match k {
                    1 => base.clone(),
                    _ => format!("{base}{k}"),
                })
                .find(|n| ok(n, &taken) && !ids.values().any(|x| x == n));
            if let Some(n) = free {
                by_type.insert(base.clone(), n.clone());
                id_of[i] = Some(n);
                typed += 1;
            }
        }
        // Reads that may be another value than the variable's: a stray
        // web read, or a pointer an integer's name doesn't fit.
        let live = |i: &usize| ws[*i].reads > 0;
        if !vars.is_empty()
            && (0..ws.len())
                .filter(live)
                .any(|i| !ws[i].entry && id_of[i].is_none() && (stray[i] || ptrs[i].any))
        {
            out.doubt.insert(r);
        }
        // As the whole register prints: nothing to split. A dead web
        // takes the register's name where the whole has the variable's
        // (a write nothing reads is no variable's).
        let dead_apart = whole_id.is_some() && ws.iter().any(|w| w.reads == 0 && !w.entry);
        let same = whole_id.is_some()
            && !dead_apart
            && (0..ws.len()).filter(live).all(|i| id_of[i] == whole_id);
        if same {
            continue;
        }
        if (0..ws.len()).filter(live).all(|i| id_of[i].is_none()) {
            // No web is the variable's: where the whole register would
            // take its name, it keeps its own.
            if whole_id.is_some() {
                out.regs.insert(r);
            }
            continue;
        }
        // The local that keeps the entries' declaration: the entry's web,
        // else one the register's name stays with, else the first named.
        let entry = ws.iter().position(|w| w.entry);
        let keeper: Option<String> = match entry {
            Some(e) if ws[e].reads > 0 => id_of[e].clone(),
            _ if (0..ws.len()).filter(live).any(|i| id_of[i].is_none()) => None,
            _ => (0..ws.len()).filter(live).find_map(|i| id_of[i].clone()),
        };
        if let Some(k) = &keeper {
            out.entry_renames.insert(reg.clone(), k.clone());
        }
        let mut declared: BTreeSet<String> = BTreeSet::new();
        for (w, id) in ws.iter().zip(&id_of) {
            let name = match (w.reads, &keeper) {
                (0, Some(k)) if whole_id.is_none() || w.entry => k.clone(),
                (0, _) => reg.clone(),
                _ => id.clone().unwrap_or_else(|| reg.clone()),
            };
            let kept = match &keeper {
                Some(k) => *k == name,
                None => name == *reg,
            };
            if !kept && declared.insert(name.clone()) {
                out.decls.push(name.clone());
            }
            if name != *reg {
                out.edits.extend(w.at.iter().map(|&a| (a, name.clone())));
            }
        }
        out.named += ids.len();
        out.typed += typed;
        out.added += declared.len();
        taken.extend(ids.into_values());
        taken.extend(by_type.into_values());
        out.regs.insert(r);
    }
    out
}

/// The DWARF variable of rN at all of `u`'s accesses (its `vars`, of
/// `locals`), where liveness and the values written agree: rN's only
/// variable there, live into each block it is live into, and every value
/// written fitting its type ([`crate::dwarf::fits`]).
fn var_of<'a>(
    f: &Func,
    locals: &'a [crate::names::Local],
    vars: &[usize],
    r: u8,
    u: &Uses,
) -> Option<&'a str> {
    if u.at.is_empty() {
        return None;
    }
    let holds = |n: usize, a: u32| locals[n].from <= a && a < locals[n].to;
    let mut at_names: BTreeSet<&str> = BTreeSet::new();
    for &a in &u.at {
        let here: Vec<usize> = vars.iter().copied().filter(|&n| holds(n, a)).collect();
        if here.is_empty() {
            return None;
        }
        at_names.extend(here.iter().map(|&n| locals[n].name.as_str()));
    }
    let [name] = at_names.iter().copied().collect::<Vec<_>>()[..] else {
        return None;
    };
    let mine: Vec<usize> = vars
        .iter()
        .copied()
        .filter(|&n| locals[n].name == name)
        .collect();
    let param = mine.iter().any(|&n| locals[n].param);
    // The value rN comes in with is the variable's only for a parameter
    // in an argument register; else only a `push` may read it (it saves
    // the caller's value).
    let entry_ok = !u.entry_read || (param && r < 4);
    let live_ok = entry_ok
        && u.live_into
            .iter()
            .all(|&(a, _)| mine.iter().any(|&n| holds(n, a)));
    let ty = locals[mine[0]].ty.as_deref();
    let types_ok = u.writes.iter().all(|&(k, i)| {
        let insts = &f.blocks[&k].block.insts;
        let Op::SetReg(_, v) = insts[i].op else {
            return true;
        };
        let address = insts
            .iter()
            .any(|x| matches!(x.op, Op::Load { addr, .. } | Op::Store { addr, .. } if addr == v));
        crate::dwarf::fits(ty, insts, v.index(), address)
    });
    (live_ok && types_ok).then_some(name)
}

/// [`var_of`] for one web: where its blocks have no access of rN (a
/// call reading or writing it unseen), the points it is live into them
/// stand for its accesses.
fn var_of_web<'a>(
    f: &Func,
    locals: &'a [crate::names::Local],
    vars: &[usize],
    r: u8,
    u: &Uses,
) -> Option<&'a str> {
    if !u.at.is_empty() {
        return var_of(f, locals, vars, r, u);
    }
    let mut v = Uses {
        at: u.live_into.iter().map(|&(a, _)| a).collect(),
        at_block: u.live_keys.clone(),
        live_into: u.live_into.clone(),
        live_keys: u.live_keys.clone(),
        entry_read: u.entry_read,
        writes: u.writes.clone(),
    };
    v.at.dedup();
    var_of(f, locals, vars, r, &v)
}

/// The block where a range `[from, to)` starts: the one holding `from`,
/// else the first that starts inside the range.
fn block_at(f: &Func, from: u32, to: u32) -> Option<u32> {
    f.blocks
        .iter()
        .find(|(k, gb)| *k & !1 <= from && from < gb.end)
        .or_else(|| {
            f.blocks
                .iter()
                .find(|(k, _)| (from..to).contains(&(*k & !1)))
        })
        .map(|(&k, _)| k)
}

/// `text` with each whole word of `renames` replaced, but in strings,
/// char literals and `//` comments, and after a `.` (a field or method)
/// or a `'` (a label).
pub fn rename(text: &str, renames: &BTreeMap<String, String>) -> String {
    if renames.is_empty() {
        return text.to_string();
    }
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            // A string to its closing quote.
            let s = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            out.push_str(&text[s..i]);
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            let e = text[i..].find('\n').map_or(b.len(), |n| i + n);
            out.push_str(&text[i..e]);
            i = e;
        } else if word(c) {
            let s = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            let w = &text[s..i];
            let after_dot_or_tick = super::after_dot(b, s) || (s > 0 && b[s - 1] == b'\'');
            match renames.get(w) {
                Some(n) if !after_dot_or_tick && !b[s].is_ascii_digit() => out.push_str(n),
                _ => out.push_str(w),
            }
        } else {
            let n = text[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[i..i + n]);
            i += n;
        }
    }
    out
}

/// `text` with each block's comments after its first line ending in
/// `pc(0x…);`: at that line's indent when the `pc` stands alone, one level
/// deeper when it ends a `match` arm's opening line (`N => { pc(0x…);`).
/// Comments whose block prints no `pc` are dropped; gives how many went in.
pub fn insert_notes(text: &str, notes: &BTreeMap<u32, Vec<String>>) -> (String, usize) {
    let mut by_line: BTreeMap<usize, &Vec<String>> = BTreeMap::new();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    for (k, ns) in notes {
        let pc = format!("pc(0x{k:08x});");
        let arm = format!("=> {{ {pc}");
        let at = |l: &&str| l.trim() == pc || l.trim_end().ends_with(&arm);
        if let Some(i) = lines.iter().position(at) {
            by_line.insert(i, ns);
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut n = 0;
    for (i, l) in lines.iter().enumerate() {
        out.push_str(l);
        if let Some(ns) = by_line.get(&i) {
            let mut ind = l[..l.len() - l.trim_start().len()].to_string();
            if !l.trim_start().starts_with("pc(") {
                // An arm's opening line: the body sits one level in.
                ind.push_str("    ");
            }
            if !l.ends_with('\n') {
                out.push('\n');
            }
            for c in *ns {
                out.push_str(&ind);
                out.push_str(c);
                out.push('\n');
                n += 1;
            }
        }
    }
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_words_only() {
        let m: BTreeMap<String, String> = [("r4".to_string(), "p".to_string())].into();
        let t = "let v1: u32 = r4; s.r4 = r40; // r4 here\npanic!(\"r4\"); 'r4: loop { r4 += 1 }";
        assert_eq!(
            rename(t, &m),
            "let v1: u32 = p; s.r4 = r40; // r4 here\npanic!(\"r4\"); 'r4: loop { p += 1 }"
        );
    }

    #[test]
    fn notes_after_pc() {
        let t = "fn f() {\n    pc(0x08000101);\n    r0 = 1;\n        pc(0x08000105);\n}\n";
        let notes: BTreeMap<u32, Vec<String>> =
            [(0x0800_0105, vec![format!("{LOCAL_NOTE}r0: x")])].into();
        let (s, n) = insert_notes(t, &notes);
        assert_eq!(n, 1);
        assert!(s.contains("        pc(0x08000105);\n        // dwarf r0: x\n}"));
    }

    #[test]
    fn notes_in_match_arm() {
        let t = "        match b {\n            3 => { pc(0x08000105);\n                r0 = 1;\n            }\n";
        let notes: BTreeMap<u32, Vec<String>> =
            [(0x0800_0105, vec![format!("{LOCAL_NOTE}r0: x")])].into();
        let (s, n) = insert_notes(t, &notes);
        assert_eq!(n, 1);
        assert!(s.contains(
            "            3 => { pc(0x08000105);\n                // dwarf r0: x\n                r0 = 1;"
        ));
    }

    #[test]
    fn printers_names() {
        for w in [
            "r4",
            "v12",
            "l8",
            "a0",
            "f_08000101",
            "x_08000101",
            "g",
            "sp",
        ] {
            assert!(printers(w), "{w}");
        }
        for w in ["p", "row", "rx", "value", "x"] {
            assert!(!printers(w), "{w}");
        }
    }

    #[test]
    fn frame_locals_take_the_variable_homed_at_their_start() {
        let slot = |name: &str, k: i32, ty: &str| crate::names::Local {
            name: name.into(),
            home: Home::Slot(k),
            from: 0x0800_0100,
            to: 0x0800_0200,
            ty: Some(ty.into()),
            param: false,
        };
        let mut m = SourceMap::default();
        // sp after the prologue is the entry's -0x20: `level` (a u8 agbcc
        // spills as a word) at -0x20, `hp` at -0x1c, two scopes' `a` and
        // `b` sharing -0x18, `words` already a word of the text at -0x14.
        m.locals.insert(
            0x0800_0101,
            vec![
                slot("level", 0, "u8"),
                slot("hp", 4, "u32"),
                slot("a", 8, "u32"),
                slot("b", 8, "u16"),
                slot("words", 12, "u32"),
                slot("count", 16, "u16"),
                slot("buf", 20, "u8[4]"),
                slot("move", 24, "u32"),
            ],
        );
        let ls: Vec<(String, i32, i32, bool)> = [
            (-0x20, -0x1c, false),
            (-0x1c, -0x18, false),
            (-0x18, -0x14, false),
            (-0x14, -0x10, false),
            (-0x10, -0xc, true),
            (-0xc, -0x8, true),
            (-0x8, -0x4, false),
        ]
        .iter()
        .map(|&(lo, hi, b)| (format!("l{}", -lo), lo, hi, b))
        .collect();
        let words: BTreeSet<String> = ["l32", "l28", "l24", "l20", "l16", "l12", "l8", "words"]
            .map(String::from)
            .into();
        let taken: BTreeSet<String> = ["hp".to_string()].into();
        let r = frame_names(&m, 0x0800_0101, -0x20, &ls, &words, &taken);
        // `hp` is another rename's; `count` names its bytes, `buf`
        // is already an array and `move` is a keyword.
        assert_eq!(
            r,
            [
                ("l32".to_string(), "level".to_string()),
                ("l16".to_string(), "count_bytes".to_string()),
                ("l12".to_string(), "buf".to_string())
            ]
            .into()
        );
    }

    fn local(name: &str, reg: u8, param: bool) -> crate::names::Local {
        crate::names::Local {
            name: name.into(),
            home: Home::Reg(reg),
            from: 0x0800_0100,
            to: 0x0800_0200,
            ty: Some("u32".into()),
            param,
        }
    }

    #[test]
    fn strays_are_the_values_no_variable_holds() {
        // r7 is `top`, r3 is `var`: the caller's r7 saved; `top` set at
        // line 10 and read at 11; a temporary of line 12 alone; a value
        // only copied into `var`'s register; a write nothing reads.
        let body = "    l8 = r7;\n    // a.c:10\n    r7 = ld16(g, r0);\n    // a.c:11\n    r1 = r7 + 1;\n    // a.c:12\n    r7 = r1 >> 1;\n    r2 = r7;\n    // a.c:13\n    r7 = r1 << 2;\n    // a.c:14\n    r3 = r7;\n    r4 = r3;\n    r7 = r2;\n";
        let cands = ["r7".to_string()];
        let ws = super::super::reg_split::webs(body, &cands).unwrap();
        let ws = &ws["r7"];
        assert_eq!(ws.len(), 5, "{ws:?}");
        let locals = [local("top", 7, false), local("var", 3, false)];
        let st = strays(body, ws, 7, &locals, &[0]);
        let txt: Vec<Vec<&str>> = ws
            .iter()
            .map(|w| w.at.iter().map(|&(s, e)| &body[s - 6..e]).collect())
            .collect();
        assert_eq!(st, [true, false, true, true, true], "{txt:?}");
        // A parameter's value in r0-r3 is its own.
        let locals = [local("n", 0, true)];
        let body0 = body.replace("r7", "r0");
        let ws = super::super::reg_split::webs(&body0, &["r0".to_string()]).unwrap();
        assert!(!strays(&body0, &ws["r0"], 0, &locals, &[0])[0]);
    }
}
