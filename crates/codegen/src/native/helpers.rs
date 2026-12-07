//! Helpers declared once by example (native/lift-helper-match;
//! `docs/native-port-design.md`, "LLM rewrites that add helpers and change
//! signatures", Shared helpers).
//!
//! A helpers file (`gbaa-lift --helpers FILE`: `helpers/<name>.toml` for a
//! test program, a game's private `mods/<game>/helpers.toml`) gives each
//! helper as an example, not a pattern:
//!
//! ```toml
//! [[helper]]
//! name = "item_of"          # the Rust name: an identifier no lifted function has
//! like = 0x0800028a         # one site's first instruction (clones.txt's `first at`)
//! ops = 5                   # optional: which region, where several start there
//! params = ["task"]         # one name per input, in the pattern's order
//! returns = "u32"           # or "bool"
//! kind = "fn"               # the only kind lifted yet
//! why = "katam's TaskGetStructPtr, a macro"
//! ```
//!
//! The lifter takes the region at `like` ([`region`]) in its normal form
//! as the pattern: the IR's own ops, each a `let` printed as the lift
//! prints an op ([`super::expr`]) and a load as the prelude's `ldN` on
//! the address the IR aligns, with its inputs (the values it reads from
//! outside) numbered in the order it first reads them and its constants
//! kept. So the body printed once in `helpers.rs` is the region itself,
//! exact by construction, and two regions with one text compute the same
//! function of their inputs. Every region in a printed block with the
//! pattern's text prints as a call ([`super::FnPrinter`]); one whose text
//! differs only in its constants is a near miss, listed in the report.
//!
//! A region is an expression tree: pure ops and unguarded loads, the
//! loads with no store, PSR or user-bank write between them and the
//! region's value (so the call, printed where the value is, reads what
//! they read). It writes nothing and leaves nothing, so it is a function:
//! `kind = "fn"`. A diamond (an if whose arms write one register,
//! [`super::clones::diamonds`]) leaves its block and writes a register
//! that lives on: `like` at one is refused, as is `kind = "macro"`, which
//! no helper prints as yet.
//!
//! A matched site isn't called, and is listed as such, where its loads
//! read a frame the lift keeps in Rust locals (a stack local, a lent or
//! caller's slot, a stack parameter) or an `[[open_bus]]` address, or its
//! constants are dense function IDs: the body's plain loads would read
//! guest memory that doesn't hold those values.

use super::clones::{inside, positions};
use crate::func::GBlock;
use analysis::ir::{BinOp, Inst, Op, ValueId};
use armv4t::sem::Width;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

/// The most ops one region takes: past it, further values are inputs.
const MAX_OPS: usize = 64;

/// One `[[helper]]` of a helpers file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub name: String,
    pub like: u32,
    pub ops: Option<usize>,
    pub params: Vec<String>,
    pub returns: String,
    pub kind: String,
    pub why: String,
}

/// Parse a helpers file: its `[[helper]]` tables.
pub fn parse(text: &str) -> Result<Vec<Spec>, String> {
    let t: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    let mut out = Vec::new();
    for (k, v) in &t {
        if k != "helper" {
            return Err(format!("{k}: not a helpers file's table (only [[helper]])"));
        }
        let list = v.as_array().ok_or("helper: not a list of tables")?;
        for e in list {
            let e = e.as_table().ok_or("helper: not a table")?;
            let s = |k: &str| -> Result<String, String> {
                e.get(k)
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .ok_or(format!("helper: missing {k}"))
            };
            let name = s("name")?;
            let like = e
                .get("like")
                .and_then(|v| v.as_integer())
                .ok_or(format!("helper {name}: missing like (an address)"))?
                as u32;
            let ops = match e.get("ops") {
                None => None,
                Some(v) => Some(
                    v.as_integer()
                        .ok_or(format!("helper {name}: ops: not an integer"))?
                        as usize,
                ),
            };
            let params = e
                .get("params")
                .and_then(|v| v.as_array())
                .ok_or(format!("helper {name}: missing params (a list of names)"))?
                .iter()
                .map(|p| {
                    p.as_str()
                        .map(str::to_string)
                        .ok_or(format!("helper {name}: params: not a list of names"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let returns = s("returns")?;
            let kind = e
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("fn")
                .to_string();
            let why = s("why")?;
            out.push(Spec {
                name,
                like,
                ops,
                params,
                returns,
                kind,
                why,
            });
        }
    }
    Ok(out)
}

/// One region in normal form: rooted at inst `root` of a block.
#[derive(Clone, Debug)]
pub struct Region {
    pub root: usize,
    /// The body with its inputs as `@N@` ([`fill`]): `let`s, then the
    /// root's name.
    pub body: String,
    /// The values it reads from outside, by inst, in input order.
    pub inputs: Vec<usize>,
    /// Whether each input is a bit (`bool`).
    pub input_bits: Vec<bool>,
    /// The insts it takes the place of (the root among them), constants
    /// left out: its ops, and the adds of constants folded into one.
    pub interior: Vec<usize>,
    /// Its ops: the `let`s of its body.
    pub ops: usize,
    /// Its constants, by inst.
    pub consts: Vec<usize>,
    /// Whether its value is a bit.
    pub ret_bit: bool,
    /// The guest address of its first instruction.
    pub first: u32,
}

impl Region {
    /// The normal form: the body with its inputs `a0`, `a1`, ….
    pub fn text(&self) -> String {
        let names: Vec<String> = (0..self.inputs.len()).map(|n| format!("a{n}")).collect();
        fill(&self.body, &names)
    }

    pub fn ops(&self) -> usize {
        self.ops
    }

    /// Whether it reads memory.
    pub fn loads(&self, insts: &[Inst]) -> bool {
        self.interior
            .iter()
            .any(|&i| matches!(insts[i].op, Op::Load { .. }))
    }
}

/// `body` with each `@N@` the `N`th of `names`.
pub fn fill(body: &str, names: &[String]) -> String {
    let mut out = String::with_capacity(body.len());
    let mut parts = body.split('@');
    out.push_str(parts.next().unwrap_or(""));
    while let Some(n) = parts.next() {
        let i: usize = n.parse().expect("an input's number");
        out.push_str(&names[i]);
        out.push_str(parts.next().unwrap_or(""));
    }
    out
}

/// `text` with every word constant `K`: two regions alike but for their
/// constants (a near miss) have one.
pub fn masked(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"0x") && (i == 0 || !(b[i - 1].is_ascii_alphanumeric())) {
            let mut j = i + 2;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            if b[j..].starts_with(b"u32") {
                out.push('K');
                i = j + 3;
                continue;
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

/// One spelling of an op, of the several the IR has for one source
/// shape: an add of a constant (`add`, `sub` of a constant, `adc` with a
/// constant carry in), a subtract (`adc(a, !b, 1)`), an add (`adc(a, b,
/// 0)`), a commutative op with its constant moved right, or the op as it
/// is. Each is exact: the same function of the operands.
enum Canon {
    AddK(ValueId, u32),
    Sub(ValueId, ValueId),
    Add(ValueId, ValueId),
    Swapped(BinOp, ValueId, ValueId),
    Plain,
}

struct Walk<'a> {
    insts: &'a [Inst],
    epochs: &'a [u32],
    ats: &'a [u32],
    epoch: u32,
    names: HashMap<usize, String>,
    lets: Vec<String>,
    inputs: Vec<usize>,
    interior: Vec<usize>,
    consts: Vec<usize>,
    first: u32,
    /// The insts printed as a `let` of their own (not one another's
    /// value, an add of 0).
    own: Vec<usize>,
}

impl Walk<'_> {
    fn joins(&self, i: usize) -> bool {
        let inst = &self.insts[i];
        inside(inst)
            && (!matches!(inst.op, Op::Load { .. }) || self.epochs[i] == self.epoch)
            && (self.lets.len() < MAX_OPS
                || matches!(inst.op, Op::Const(_) | Op::Pool(_) | Op::Bit(_)))
    }

    fn konst(&self, v: ValueId) -> Option<u32> {
        match self.insts[v.index()].op {
            Op::Const(c) | Op::Pool(c) if self.joins(v.index()) => Some(c),
            _ => None,
        }
    }

    fn bit(&self, v: ValueId) -> Option<bool> {
        match self.insts[v.index()].op {
            Op::Bit(b) if self.joins(v.index()) => Some(b),
            _ => None,
        }
    }

    fn canon(&self, op: Op) -> Canon {
        match op {
            Op::Bin(BinOp::Add, a, b) => match (self.konst(a), self.konst(b)) {
                (_, Some(k)) => Canon::AddK(a, k),
                (Some(k), None) => Canon::AddK(b, k),
                _ => Canon::Plain,
            },
            Op::Bin(BinOp::Sub, a, b) => match self.konst(b) {
                Some(k) => Canon::AddK(a, k.wrapping_neg()),
                None => Canon::Plain,
            },
            Op::Bin(o, a, b) if self.konst(a).is_some() && self.konst(b).is_none() => {
                Canon::Swapped(o, b, a)
            }
            Op::Adc { a, b, c } => {
                let Some(cb) = self.bit(c) else {
                    return Canon::Plain;
                };
                let carry = u32::from(cb);
                if let (true, Op::Not(x)) = (cb, self.insts[b.index()].op)
                    && self.joins(b.index())
                {
                    return match self.konst(x) {
                        Some(k) => Canon::AddK(a, k.wrapping_neg()),
                        None => Canon::Sub(a, x),
                    };
                }
                match (self.konst(a), self.konst(b)) {
                    (_, Some(k)) => Canon::AddK(a, k.wrapping_add(carry)),
                    (Some(k), None) => Canon::AddK(b, k.wrapping_add(carry)),
                    _ if !cb => Canon::Add(a, b),
                    _ => Canon::Plain,
                }
            }
            _ => Canon::Plain,
        }
    }

    /// `v` as an add of a constant to another value, if it is one in the
    /// region.
    fn add_k(&self, v: ValueId) -> Option<(ValueId, u32)> {
        if !self.joins(v.index()) {
            return None;
        }
        match self.canon(self.insts[v.index()].op) {
            Canon::AddK(x, k) => Some((x, k)),
            _ => None,
        }
    }

    /// Take inst `i` into the region, its value named `n`.
    fn take(&mut self, i: usize, n: String) -> String {
        self.interior.push(i);
        self.first = self.first.min(self.ats[i]);
        self.names.insert(i, n.clone());
        n
    }

    fn name(&mut self, v: ValueId) -> String {
        let i = v.index();
        if let Some(n) = self.names.get(&i) {
            return n.clone();
        }
        let op = self.insts[i].op;
        if !self.joins(i) {
            let n = format!("@{}@", self.inputs.len());
            self.inputs.push(i);
            self.names.insert(i, n.clone());
            return n;
        }
        match op {
            Op::Const(c) | Op::Pool(c) => {
                self.consts.push(i);
                return format!("{c:#x}u32");
            }
            Op::Bit(b) => {
                self.consts.push(i);
                return b.to_string();
            }
            _ => {}
        }
        // Its operands first: inputs and `let`s are numbered in the order
        // the region first reads them.
        let e = match self.canon(op) {
            Canon::AddK(x, k) => {
                // A chain of adds of constants is one add of their sum.
                let (mut base, mut sum) = (x, k);
                let mut through = Vec::new();
                while let Some((y, k2)) = self.add_k(base) {
                    through.push(base.index());
                    sum = sum.wrapping_add(k2);
                    base = y;
                }
                for j in through {
                    self.interior.push(j);
                    self.first = self.first.min(self.ats[j]);
                }
                if let Some(c) = self.konst(base) {
                    self.consts.push(base.index());
                    return self.take(i, format!("{:#x}u32", c.wrapping_add(sum)));
                }
                let b = self.name(base);
                if sum == 0 {
                    return self.take(i, b);
                }
                format!("{b}.wrapping_add({sum:#x}u32)")
            }
            Canon::Sub(a, x) => {
                let (a, x) = (self.name(a), self.name(x));
                format!("{a}.wrapping_sub({x})")
            }
            Canon::Add(a, b) => {
                let (a, b) = (self.name(a), self.name(b));
                format!("{a}.wrapping_add({b})")
            }
            Canon::Swapped(o, a, b) => {
                let (na, nb) = (self.name(a), self.name(b));
                let n = |x: ValueId| if x == a { na.clone() } else { nb.clone() };
                super::expr(&Op::Bin(o, a, b), &n, &n)
            }
            Canon::Plain => {
                let ops = op.operands();
                let mut named: HashMap<ValueId, String> = HashMap::new();
                for &x in &ops {
                    let n = self.name(x);
                    named.insert(x, n);
                }
                let n = |x: ValueId| named[&x].clone();
                match op {
                    Op::Load { width, addr } => {
                        let (f, m) = match width {
                            Width::Byte => ("ld8", ""),
                            Width::Half => ("ld16", " & !1"),
                            Width::Word => ("ld32", " & !3"),
                        };
                        format!("{f}(g, {}{m})", n(addr))
                    }
                    op => super::expr(&op, &n, &n),
                }
            }
        };
        let t = format!("t{}", self.lets.len());
        let ty = if crate::print::is_bit(&op) {
            "bool"
        } else {
            "u32"
        };
        self.lets.push(format!("let {t}: {ty} = {e};"));
        self.own.push(i);
        self.take(i, t)
    }
}

/// The region rooted at inst `root` of `insts` (whose barrier epochs and
/// guest addresses `positions` gave): `None` unless `root` is an op a
/// region takes, not a constant, and the region has two ops or more.
pub fn region(insts: &[Inst], epochs: &[u32], ats: &[u32], root: usize) -> Option<Region> {
    let op = insts[root].op;
    if !inside(&insts[root]) || matches!(op, Op::Const(_) | Op::Pool(_) | Op::Bit(_)) {
        return None;
    }
    let mut w = Walk {
        insts,
        epochs,
        ats,
        epoch: epochs[root],
        names: HashMap::new(),
        lets: Vec::new(),
        inputs: Vec::new(),
        interior: Vec::new(),
        consts: Vec::new(),
        first: u32::MAX,
        own: Vec::new(),
    };
    let last = w.name(ValueId(root as u32));
    // Two ops or more, the root's value one of them: not another value
    // it adds 0 to, which is that value's region.
    if w.lets.len() < 2 || !w.own.contains(&root) {
        return None;
    }
    let input_bits = w
        .inputs
        .iter()
        .map(|&i| crate::print::is_bit(&insts[i].op))
        .collect();
    let mut body = String::new();
    for l in &w.lets {
        writeln!(body, "{l}").unwrap();
    }
    body.push_str(&last);
    Some(Region {
        root,
        body,
        inputs: w.inputs,
        input_bits,
        ops: w.lets.len(),
        interior: w.interior,
        consts: w.consts,
        ret_bit: crate::print::is_bit(&op),
        first: w.first,
    })
}

/// A block's regions, one per op a region can be rooted at.
pub fn regions(insts: &[Inst]) -> Vec<Region> {
    let (epochs, ats) = positions(insts);
    (0..insts.len())
        .filter_map(|i| region(insts, &epochs, &ats, i))
        .collect()
}

/// A helper's pattern, resolved from its [`Spec`]'s site.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub spec: Spec,
    /// [`Region::text`] at `like`.
    pub text: String,
    /// [`masked`] of it.
    pub masked: String,
    pub body: String,
    pub input_bits: Vec<bool>,
    pub ret_bit: bool,
    pub loads: bool,
    pub ops: usize,
}

impl Pattern {
    /// The call of it on `args`.
    pub fn call(&self, args: &[String]) -> String {
        let mut a: Vec<String> = Vec::new();
        if self.loads {
            a.push("g".into());
        }
        a.extend(args.iter().cloned());
        format!("{}({})", self.spec.name, a.join(", "))
    }
}

fn ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !super::modules::RESERVED.contains(&s)
}

/// The names a helper can't take: the lift's own items and the prelude's
/// common ones (a lifted function's `f_`, `x_`, `a_`, `ref_f_` and
/// `h_` prefixes besides).
fn taken(name: &str) -> bool {
    ["f_", "x_", "a_", "ref_f_", "h_"]
        .iter()
        .any(|p| name.starts_with(p))
        || matches!(
            name,
            "g" | "ld8" | "ld16" | "ld32" | "st8" | "st16" | "st32" | "main" | "Game"
        )
}

/// Resolve `spec` against the lifted blocks (each with its function's key
/// and its dead writes): the pattern, or why it is refused.
pub fn resolve<'b>(
    spec: &Spec,
    blocks: impl Iterator<Item = (u32, &'b BTreeMap<u32, GBlock>)>,
    fn_names: &BTreeMap<u32, String>,
) -> Result<Pattern, String> {
    let at = spec.like;
    let me = format!("helper {} (like {at:#010x})", spec.name);
    if !ident(&spec.name) || taken(&spec.name) {
        return Err(format!(
            "{me}: name: not a Rust identifier the lift leaves free"
        ));
    }
    if fn_names.values().any(|n| n == &spec.name) {
        return Err(format!("{me}: name: a lifted function's name"));
    }
    if !matches!(spec.returns.as_str(), "u32" | "bool") {
        return Err(format!(
            "{me}: returns = {:?}: a helper gives a u32 or a bool",
            spec.returns
        ));
    }
    if spec.kind != "fn" {
        return Err(format!(
            "{me}: kind = {:?}: only kind = \"fn\" is lifted as yet",
            spec.kind
        ));
    }
    for (k, fblocks) in blocks {
        for b in fblocks.values() {
            let insts = &b.block.insts;
            if !insts.iter().any(|i| i.op == Op::Insn(at)) {
                continue;
            }
            let (epochs, ats) = positions(insts);
            let here: Vec<Region> = (0..insts.len())
                .filter_map(|i| region(insts, &epochs, &ats, i))
                .filter(|r| r.first == at)
                .collect();
            // A diamond starting there (an if whose arms write one
            // register) is no function: it leaves its block and writes a
            // register that lives on.
            let none = Vec::new();
            let diamond = || {
                super::clones::diamonds(fblocks, |_| &none[..])
                    .iter()
                    .any(|(_, a)| *a == at)
            };
            let refused = format!(
                "{me}: the region there is an if whose arms write a register the function reads on: it leaves its block and writes a live local, so kind = \"fn\" is refused"
            );
            if here.is_empty() {
                if diamond() {
                    return Err(refused);
                }
                return Err(format!(
                    "{me}: no pure region of two ops or more starts there (in f_{k:08x})"
                ));
            }
            // Used by something outside every region: the clone count's
            // roots.
            let used_out: BTreeSet<usize> = insts
                .iter()
                .filter(|i| !inside(i))
                .flat_map(|i| i.op.operands().into_iter().chain(i.guard))
                .map(|v| v.index())
                .collect();
            // Of those taking as many inputs as `params` names and giving
            // what `returns` says: the one of `ops` ops, else the smallest
            // the clone count would list (used by something outside every
            // region).
            let bit = spec.returns == "bool";
            let fits = here
                .iter()
                .filter(|r| r.inputs.len() == spec.params.len() && r.ret_bit == bit);
            let pick: Vec<&Region> = match spec.ops {
                Some(n) => fits.filter(|r| r.ops() == n).collect(),
                None => {
                    let roots: Vec<&Region> = fits.filter(|r| used_out.contains(&r.root)).collect();
                    let min = roots.iter().map(|r| r.ops()).min();
                    roots.into_iter().filter(|r| Some(r.ops()) == min).collect()
                }
            };
            // The regions there, for a refusal to list.
            let listed = || {
                let mut l: Vec<String> = here
                    .iter()
                    .map(|r| format!("[ops = {}: {}]", r.ops(), r.text().replace('\n', " ")))
                    .collect();
                l.sort();
                l.dedup();
                l.join(" ")
            };
            let Some(r) = pick.first() else {
                if diamond() {
                    return Err(refused);
                }
                return Err(format!(
                    "{me}: no region there reads {} inputs and gives a {}{}: {}",
                    spec.params.len(),
                    spec.returns,
                    spec.ops.map_or(String::new(), |n| format!(" in {n} ops")),
                    listed()
                ));
            };
            if pick.iter().any(|o| o.text() != r.text()) {
                return Err(format!(
                    "{me}: several regions start there with {} ops; give ops to pick one: {}",
                    r.ops(),
                    listed()
                ));
            }
            if spec.params.len() != r.inputs.len() {
                return Err(format!(
                    "{me}: params gives {} names, but the region reads {} inputs: {}",
                    spec.params.len(),
                    r.inputs.len(),
                    r.text().replace('\n', " ")
                ));
            }
            let mut seen = BTreeSet::new();
            for p in &spec.params {
                if !ident(p) || p == "g" || p.starts_with('t') && p[1..].parse::<u32>().is_ok() {
                    return Err(format!(
                        "{me}: params: {p:?} isn't a name the body leaves free"
                    ));
                }
                if !seen.insert(p) {
                    return Err(format!("{me}: params: {p:?} twice"));
                }
            }
            let text = r.text();
            return Ok(Pattern {
                spec: spec.clone(),
                masked: masked(&text),
                text,
                body: r.body.clone(),
                input_bits: r.input_bits.clone(),
                ret_bit: r.ret_bit,
                loads: r.loads(insts),
                ops: r.ops(),
            });
        }
    }
    Err(format!("{me}: no lifted block has an instruction there"))
}

/// What the printer did with the patterns: each one's calls, the near
/// misses and the matches it didn't call, by helper.
#[derive(Default, Debug)]
pub struct Tally {
    /// (function key, site's first instruction)
    pub calls: BTreeMap<String, BTreeSet<(u32, u32)>>,
    /// (function key, site, the region's text)
    pub near: BTreeMap<String, BTreeSet<(u32, u32, String)>>,
    /// (function key, site, why)
    pub left: BTreeMap<String, BTreeSet<(u32, u32, String)>>,
}

/// `helpers.rs`: each pattern's body, a function. `plant` makes every
/// body wrong (`gbaa-lift --plant-helper`): its value plus one, or a bit
/// negated, which the native check must catch.
pub fn module(pats: &[Pattern], tally: &Tally, plant: bool) -> String {
    let mut s = String::from(
        "// Helpers declared by example (native/lift-helper-match): each body is the\n\
         // region at its `like` site, printed once; every exact match calls it.\n\
         use crate::*;\n\
         use armv4t::sem::ShiftType;\n\
         use armv4t::sem::prim;\n\
         use armv4t::sem::prim::MulKind;\n",
    );
    for p in pats {
        let calls = tally.calls.get(&p.spec.name).map_or(0, |c| c.len());
        let mut params: Vec<String> = Vec::new();
        if p.loads {
            params.push("g: &mut Game".into());
        }
        for (n, b) in p.spec.params.iter().zip(&p.input_bits) {
            params.push(format!("{n}: {}", if *b { "bool" } else { "u32" }));
        }
        let ret = if p.ret_bit { "bool" } else { "u32" };
        let body = fill(&p.body, &p.spec.params);
        let (lets, last) = body.rsplit_once('\n').unwrap_or(("", &body));
        let last = match (plant, p.ret_bit) {
            (false, _) => last.to_string(),
            (true, false) => format!("{last}.wrapping_add(1)"),
            (true, true) => format!("!{last}"),
        };
        write!(
            s,
            "\n/// {}\n/// The region at {:#010x}; {calls} call{}.\n#[allow(dead_code, unused_parens)]\npub fn {}({}) -> {ret} {{\n",
            p.spec.why,
            p.spec.like,
            if calls == 1 { "" } else { "s" },
            p.spec.name,
            params.join(", ")
        )
        .unwrap();
        for l in lets.lines() {
            writeln!(s, "    {l}").unwrap();
        }
        writeln!(s, "    {last}\n}}").unwrap();
    }
    s
}

/// The word constants of `text`, in order.
fn constants(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("0x") {
        let t = &rest[i..];
        let end = t[2..]
            .find(|c: char| !c.is_ascii_hexdigit())
            .map_or(t.len(), |e| e + 2);
        if t[end..].starts_with("u32") {
            out.push(&t[..end]);
        }
        rest = &t[end..];
    }
    out
}

/// How near miss `text` differs from pattern `pat` (their [`masked`]
/// texts equal): each constant it has where the pattern has another.
fn differs(pat: &str, text: &str) -> String {
    let d: Vec<String> = constants(pat)
        .into_iter()
        .zip(constants(text))
        .filter(|(a, b)| a != b)
        .map(|(a, b)| format!("{b} for {a}"))
        .collect();
    d.join(", ")
}

/// The report's section: each helper's calls, near misses and matches
/// left, each site by function (by name where `names` has one).
pub fn report(pats: &[Pattern], tally: &Tally, names: &BTreeMap<u32, String>) -> String {
    let mut s = String::new();
    if pats.is_empty() {
        return s;
    }
    let f = |k: u32| match names.get(&k) {
        Some(n) => format!("f_{k:08x} {n}"),
        None => format!("f_{k:08x}"),
    };
    writeln!(
        s,
        "helpers declared by example (native/lift-helper-match): {}",
        pats.len()
    )
    .unwrap();
    for p in pats {
        let none = BTreeSet::new();
        let calls = tally.calls.get(&p.spec.name).unwrap_or(&none);
        let funcs: BTreeSet<u32> = calls.iter().map(|c| c.0).collect();
        writeln!(
            s,
            "  {}: {} ops, called at {} sites in {} functions",
            p.spec.name,
            p.ops,
            calls.len(),
            funcs.len()
        )
        .unwrap();
        for &(k, at) in calls {
            writeln!(s, "    call at {at:#010x} in {}", f(k)).unwrap();
        }
        // A near miss once per site, by the constants it has where the
        // pattern has others; none where the site has a call (an add of
        // a field's offset to the call's value is alike but for it).
        let none = BTreeSet::new();
        let mut near: BTreeMap<(u32, u32), Vec<String>> = BTreeMap::new();
        for (k, at, text) in tally.near.get(&p.spec.name).unwrap_or(&none) {
            if !calls.contains(&(*k, *at)) {
                near.entry((*k, *at))
                    .or_default()
                    .push(differs(&p.text, text));
            }
        }
        for ((k, at), mut d) in near {
            d.sort_by_key(|x| (x.matches(',').count(), x.clone()));
            writeln!(s, "    near miss at {at:#010x} in {}: {}", f(k), d[0]).unwrap();
        }
        for (k, at, why) in tally.left.get(&p.spec.name).unwrap_or(&none) {
            writeln!(
                s,
                "    matched but not called at {at:#010x} in {}: {why}",
                f(*k)
            )
            .unwrap();
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use armv4t::sem::Reg;

    fn i(op: Op) -> Inst {
        Inst { op, guard: None }
    }

    fn v(n: u32) -> ValueId {
        ValueId(n)
    }

    /// `rd = (ld16(rs + 2) & mask) << 3 + base`.
    fn item_of(rs: u8, rd: u8, mask: u32) -> Vec<Inst> {
        vec![
            i(Op::Insn(0x100)),
            i(Op::GetReg(Reg(rs))),
            i(Op::Const(2)),
            i(Op::Bin(BinOp::Add, v(1), v(2))),
            i(Op::Load {
                width: Width::Half,
                addr: v(3),
            }),
            i(Op::Const(mask)),
            i(Op::Bin(BinOp::And, v(4), v(5))),
            i(Op::Const(3)),
            i(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: v(6),
                amount: v(7),
            }),
            i(Op::Pool(0x0200_0000)),
            i(Op::Bin(BinOp::Add, v(8), v(9))),
            i(Op::SetReg(Reg(rd), v(10))),
        ]
    }

    #[test]
    fn a_region_prints_as_the_irs_ops_on_numbered_inputs() {
        let r = regions(&item_of(1, 0, 0x3f));
        let top = r.iter().find(|r| r.root == 10).unwrap();
        assert_eq!(
            top.text(),
            "let t0: u32 = a0.wrapping_add(0x2u32);\n\
             let t1: u32 = ld16(g, t0 & !1);\n\
             let t2: u32 = t1 & 0x3fu32;\n\
             let t3: u32 = prim::shift(ShiftType::Lsl, t2, 0x3u32, false).0;\n\
             let t4: u32 = t3.wrapping_add(0x2000000u32);\n\
             t4"
        );
        assert_eq!(top.inputs, vec![1]);
        assert_eq!(top.first, 0x100);
        let other = regions(&item_of(5, 2, 0x3f));
        assert_eq!(
            other.iter().find(|r| r.root == 10).unwrap().text(),
            top.text()
        );
        let near = regions(&item_of(1, 0, 0x1f));
        let n = near.iter().find(|r| r.root == 10).unwrap().text();
        assert_ne!(n, top.text());
        assert_eq!(masked(&n), masked(&top.text()));
    }

    #[test]
    fn a_load_past_a_store_is_an_input() {
        let mut insts = item_of(1, 0, 0x3f);
        // A store between the load and its use.
        insts.insert(
            5,
            i(Op::Store {
                width: Width::Word,
                addr: v(1),
                value: v(2),
            }),
        );
        // Shift the operands after it by one.
        for x in insts.iter_mut().skip(6) {
            for o in x.op.operands_mut() {
                if o.0 >= 5 {
                    o.0 += 1;
                }
            }
        }
        let r = regions(&insts);
        let top = r.iter().find(|r| r.root == 11).unwrap();
        assert_eq!(top.inputs, vec![4]);
    }

    fn gb(start: u32, insts: Vec<Inst>) -> GBlock {
        GBlock {
            key: start | 1,
            block: analysis::ir::Block {
                start,
                thumb: true,
                insts,
            },
            insns: Vec::new(),
            end: start + 2,
        }
    }

    fn spec(like: u32, params: &[&str], kind: &str) -> Spec {
        Spec {
            name: "item_of".into(),
            like,
            ops: None,
            params: params.iter().map(|p| p.to_string()).collect(),
            returns: "u32".into(),
            kind: kind.into(),
            why: "a macro".into(),
        }
    }

    #[test]
    fn a_site_resolves_to_its_region_or_is_refused() {
        let mut insts = item_of(1, 0, 0x3f);
        insts.push(i(Op::Exit(analysis::ir::Exit::Fallthrough(0x102))));
        let f: BTreeMap<u32, GBlock> = [(0x101, gb(0x100, insts))].into_iter().collect();
        let names = BTreeMap::new();
        let one = || std::iter::once((0x101u32, &f));
        let p = resolve(&spec(0x100, &["t"], "fn"), one(), &names).unwrap();
        assert_eq!(p.ops, 5);
        assert!(p.loads);
        assert!(p.call(&["v2".into()]).starts_with("item_of(g, v2)"));
        let e = resolve(&spec(0x100, &["t"], "macro"), one(), &names).unwrap_err();
        assert!(e.contains("kind"), "{e}");
        let e = resolve(&spec(0x100, &["t", "u"], "fn"), one(), &names).unwrap_err();
        assert!(e.contains("reads 2 inputs"), "{e}");
        let e = resolve(&spec(0x104, &["t"], "fn"), one(), &names).unwrap_err();
        assert!(e.contains("no lifted block"), "{e}");
    }

    /// `if (r2 & 0x10) == 0 { r0 = r2 + 1 } else { r0 = r2 + 2 }`: arms
    /// writing r0, which the join reads on.
    #[test]
    fn a_diamond_is_refused_as_a_function() {
        let r = |n| Reg(n);
        let head = vec![
            i(Op::Insn(0x200)),
            i(Op::GetReg(r(2))),
            i(Op::Const(0x10)),
            i(Op::Bin(BinOp::And, v(1), v(2))),
            i(Op::IsZero(v(3))),
            i(Op::Const(0x220)),
            Inst {
                op: Op::Exit(analysis::ir::Exit::Jump(v(5))),
                guard: Some(v(4)),
            },
            i(Op::Exit(analysis::ir::Exit::Fallthrough(0x210))),
        ];
        let arm = |k: u32, to: Op| {
            vec![
                i(Op::GetReg(r(2))),
                i(Op::Const(k)),
                i(Op::Bin(BinOp::Mul, v(0), v(1))),
                i(Op::Const(3)),
                i(Op::Bin(BinOp::Xor, v(2), v(3))),
                i(Op::SetReg(r(0), v(4))),
                i(Op::Const(0x230)),
                i(to),
            ]
        };
        let f: BTreeMap<u32, GBlock> = [
            (0x200, head),
            (0x210, arm(5, Op::Exit(analysis::ir::Exit::Jump(v(6))))),
            (
                0x220,
                arm(7, Op::Exit(analysis::ir::Exit::Fallthrough(0x230))),
            ),
            (
                0x230,
                vec![i(Op::Exit(analysis::ir::Exit::Fallthrough(0x232)))],
            ),
        ]
        .into_iter()
        .map(|(a, b)| (a | 1, gb(a, b)))
        .collect();
        let e = resolve(
            &spec(0x200, &["t"], "fn"),
            std::iter::once((0x201u32, &f)),
            &BTreeMap::new(),
        )
        .unwrap_err();
        assert!(e.contains("writes a live local"), "{e}");
    }

    #[test]
    fn helpers_files_parse_and_fill() {
        let s = parse(
            "[[helper]]\nname = \"item_of\"\nlike = 0x100\nparams = [\"t\"]\nreturns = \"u32\"\nwhy = \"a macro\"\n",
        )
        .unwrap();
        assert_eq!(s[0].kind, "fn");
        assert_eq!(s[0].like, 0x100);
        assert_eq!(fill("@0@ + @1@", &["x".into(), "y".into()]), "x + y");
        assert_eq!(masked("t1 & 0x3fu32"), "t1 & K");
        assert_eq!(
            differs("a & 0x3fu32 + 0x20u32", "a & 0x1fu32 + 0x20u32"),
            "0x1f for 0x3f"
        );
    }
}
