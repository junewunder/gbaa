//! A function's entries and wrappers: `f_`, `x_` and `a_`
//! ([`FnPrinter::entries`]), signatures from a [`Shape`], the passes over
//! the printed functions that drop a `Result` ([`no_result`]) or an entry
//! nothing calls ([`one_entry`]), and the forms that catch a context
//! restore.

use super::*;

/// A printed function's entries, as [`FnPrinter::entries`] wrote them
/// above its body, which [`one_entry`] trims to what the program calls
/// (unit `native/lift-one-entry`).
#[derive(Clone, Debug, Default)]
pub(super) struct Entries {
    /// `a_<key>`, a shaped function's four-register adapter, for `FNS`
    /// (empty for a four-register function, whose plain entry is that).
    pub(super) adapter: String,
    /// The entries with the extended one, `x_<key>(g, Regs)`, and the
    /// body's head: `f_` a call into `x_` that holds the body (or, for a
    /// function that takes r4-r11 from its callers, a stop), or `x_` a
    /// call into `f_` that does (its body in the plain entry).
    pub(super) keep_x: String,
    /// The body's head in the plain entry `f_` alone, where nothing needs
    /// `x_` (its registers from `Regs::call` where `x_` took them).
    pub(super) no_x: String,
    /// It takes r4-r11 from its callers: the extended entry stays.
    pub(super) taker: bool,
}

impl Entries {
    /// Every entry, as printed.
    pub(super) fn all(&self) -> String {
        format!("{}{}", self.adapter, self.keep_x)
    }
}

/// A call of a lifted function by its numbered name in `t`: where the
/// name starts, its letter (`f`, `x` or `a`), its key, and where the
/// call's `)` is. A definition (`fn f_<key>(`) is no call.
pub(super) fn lifted_calls(t: &str) -> Vec<(usize, u8, u32, usize)> {
    let b = t.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut calls = Vec::new();
    let mut j = 0;
    while j + 11 <= b.len() {
        let hit = matches!(b[j], b'f' | b'x' | b'a')
            && b[j + 1] == b'_'
            && (j == 0 || !word(b[j - 1]))
            && b[j + 2..j + 10].iter().all(u8::is_ascii_hexdigit)
            && b[j + 10] == b'('
            && !t[..j].ends_with("fn ");
        if !hit {
            j += 1;
            continue;
        }
        let k = u32::from_str_radix(&t[j + 2..j + 10], 16).expect("hex digits");
        let mut depth = 0usize;
        let mut close = None;
        for (i, &c) in b.iter().enumerate().skip(j + 10) {
            match c {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        match close {
            Some(c) => calls.push((j, b[j], k, c)),
            None => break,
        }
        j += 10;
    }
    calls
}

/// Where the `?` that passes up call `(_, letter, _, close)`'s `Exit` is:
/// right after it, or after the block it ends (`{ g.lr = r14; f_<key>(…)
/// }?`, a call that sets lr). `None` for a call with none.
fn call_question(t: &str, close: usize) -> Option<usize> {
    let rest = &t[close + 1..];
    if rest.starts_with('?') {
        Some(close + 1)
    } else if rest.starts_with(" }?") {
        Some(close + 3)
    } else {
        None
    }
}

/// The printed functions that can't exit, by key (unit
/// `native/lift-no-exit-result`; measured first by
/// `native/lift-one-entry`): a function's text can pass up an `Exit`
/// where it has an `Err(`, or a `?` anywhere but after a call of a lifted
/// function's `f_` or `x_` entry (a wait, `call_fn`, a BIOS call, an
/// adapter `a_`: any other), or where it calls by name a lifted function
/// that can (a `?`, or a tail call that returns its `Result`), or one not
/// printed. Those of `forced` (stand-ins, checked functions: their text
/// is the holes file's or the check's) count as exiting.
pub(super) fn cannot_exit(out: &[(u32, String)], forced: &BTreeSet<u32>) -> BTreeSet<u32> {
    // By key: whether it exits itself, and the lifted functions it calls.
    let mut own: BTreeMap<u32, (bool, BTreeSet<u32>)> = BTreeMap::new();
    for (k, t) in out {
        let calls = lifted_calls(t);
        let passed: BTreeSet<usize> = calls
            .iter()
            .filter(|c| c.1 != b'a')
            .filter_map(|c| call_question(t, c.3))
            .collect();
        // A `return` of anything but `Ok(…)` or a lifted function's call
        // returns a `Result` it was given (`return call_fn(…);`).
        let lifted_at: BTreeSet<usize> =
            calls.iter().filter(|c| c.1 != b'a').map(|c| c.0).collect();
        let returns_other = t.match_indices("return ").any(|(i, _)| {
            let at = i + "return ".len();
            !t[at..].starts_with("Ok(") && !lifted_at.contains(&at)
        });
        let exits = forced.contains(k)
            || t.contains("Err(")
            || returns_other
            || t.match_indices('?').any(|(i, _)| !passed.contains(&i));
        let e = own.entry(*k).or_default();
        e.0 |= exits;
        e.1.extend(calls.iter().filter(|c| c.1 != b'a').map(|c| c.2));
    }
    // Exiting spreads to callers until nothing changes.
    let mut exits: BTreeSet<u32> = own.iter().filter(|(_, e)| e.0).map(|(&k, _)| k).collect();
    loop {
        let more: Vec<u32> = own
            .iter()
            .filter(|(k, e)| {
                !exits.contains(k)
                    && e.1
                        .iter()
                        .any(|c| exits.contains(c) || !own.contains_key(c))
            })
            .map(|(&k, _)| k)
            .collect();
        if more.is_empty() {
            break;
        }
        exits.extend(more);
    }
    own.into_keys().filter(|k| !exits.contains(k)).collect()
}

/// Whether `t`, function `k`'s text, still declares `f_<key>` or
/// `x_<key>` returning a `Result`.
pub(super) fn returns_result(t: &str, k: u32) -> bool {
    t.lines().any(|l| {
        (l.starts_with(&format!("pub fn f_{k:08x}("))
            || l.starts_with(&format!("pub fn x_{k:08x}(")))
            && l.contains("-> Result<")
    })
}

/// The functions of `never` (they can't exit: [`cannot_exit`]) printed
/// with their plain return type (unit `native/lift-no-exit-result`):
/// their `f_` and `x_` entries return it, their returns give the value
/// itself, and every call of one by name loses its `?` (a stand-in's
/// too), or where a function that can exit returns its value (a tail
/// call, a stand-in's last expression), takes it in `Ok(…)`. An adapter
/// `a_` keeps its `Result`, an `Ok(…)` around the call.
pub(super) fn no_result(out: &mut [(u32, String)], never: &BTreeSet<u32>) {
    for (k, t) in out.iter_mut() {
        let me = never.contains(k);
        // (where, bytes taken out, text put in), applied from the end.
        let mut edits: Vec<(usize, usize, &str)> = Vec::new();
        for (j, letter, c, close) in lifted_calls(t) {
            if letter == b'a' || !never.contains(&c) {
                continue;
            }
            match call_question(t, close) {
                Some(q) => edits.push((q, 1, "")),
                None if !me => {
                    edits.push((j, 0, "Ok("));
                    edits.push((close + 1, 0, ")"));
                }
                None => {}
            }
        }
        if me {
            let b = t.as_bytes();
            for (i, _) in t.match_indices("return Ok(") {
                let open = i + "return Ok".len();
                let mut depth = 0usize;
                let close = (open..b.len()).find(|&x| {
                    match b[x] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                if let Some(close) = close {
                    edits.push((i + "return ".len(), 3, ""));
                    edits.push((close, 1, ""));
                }
            }
            let mut at = 0;
            for l in t.split_inclusive('\n') {
                let entry = l.starts_with(&format!("pub fn f_{k:08x}("))
                    || l.starts_with(&format!("pub fn x_{k:08x}("));
                if entry
                    && let Some(r) = l.find("-> Result<")
                    && let Some(e) = l[r..].find(", Exit> {")
                {
                    edits.push((at + r + 3, "Result<".len(), ""));
                    edits.push((at + r + e, ", Exit>".len(), ""));
                }
                at += l.len();
            }
        }
        if edits.is_empty() {
            continue;
        }
        edits.sort_by_key(|e| std::cmp::Reverse((e.0, e.1)));
        for (at, n, put) in edits {
            t.replace_range(at..at + n, put);
        }
    }
}

/// Each printed function's entries trimmed to those something calls
/// (unit `native/lift-one-entry`): the extended entry `x_<key>` only
/// where some text calls it (a fall or jump into the function, a call
/// that passes r4-r11, a stand-in by name) or the function takes r4-r11
/// from its callers or has a name (a stop's backtrace finds the function
/// by its body's key: [`named`]); else the body is the plain entry's own.
/// The adapter `a_<key>` only for a function in `reach` (`FNS`) or that
/// some text calls by name. Returns how many entries the lifted
/// functions print beyond their one.
pub(super) fn one_entry(
    out: &mut [(u32, String)],
    entries: &BTreeMap<u32, Entries>,
    reach: &BTreeSet<u32>,
    named: &BTreeMap<u32, String>,
) -> usize {
    // Each function's own entries, where its text has them as printed
    // (not a checked function's two copies, nor a hard hole's errors).
    let own: BTreeMap<u32, (usize, &Entries)> = out
        .iter()
        .enumerate()
        .filter_map(|(i, (k, t))| {
            let e = entries.get(k)?;
            t.contains(&e.all()).then_some((*k, (i, e)))
        })
        .collect();
    // The `x_` and `a_` names called anywhere but in their own entries.
    let mut called: BTreeSet<(u8, u32)> = BTreeSet::new();
    for (k, t) in out.iter() {
        let t = match own.get(k) {
            Some((_, e)) => t.replacen(&e.all(), "", 1),
            None => t.clone(),
        };
        let b = t.as_bytes();
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        for j in 0..b.len().saturating_sub(9) {
            if matches!(b[j], b'x' | b'a')
                && b[j + 1] == b'_'
                && (j == 0 || !word(b[j - 1]))
                && b.get(j + 10).is_none_or(|&c| !word(c))
                && let Ok(k) = u32::from_str_radix(&t[j + 2..j + 10], 16)
                && t[j + 2..j + 10].bytes().all(|c| c.is_ascii_hexdigit())
            {
                called.insert((b[j], k));
            }
        }
    }
    let mut extra = 0;
    for (&k, &(i, e)) in &own {
        let x = e.taker || named.contains_key(&k) || called.contains(&(b'x', k));
        let a = !e.adapter.is_empty() && (reach.contains(&k) || called.contains(&(b'a', k)));
        extra += usize::from(x) + usize::from(a);
        let new = match (x, a) {
            (true, true) => continue,
            (true, false) => e.keep_x.clone(),
            (false, true) => format!("{}{}", e.adapter, e.no_x),
            (false, false) => e.no_x.clone(),
        };
        out[i].1 = out[i].1.replacen(&e.all(), &new, 1);
    }
    extra
}

impl FnPrinter<'_, '_> {
    /// The function's entries and the start of its body
    /// (native/lift-register-locals), given the `body` printed. Of the
    /// registers and flags `body` names, each it reads as it came (live at
    /// the entry block's start, [`FnPrinter::dead_writes`]) is taken, the
    /// rest declared (zero or false: nothing reads that before writing
    /// it). sp is always taken: the printed code passes it by name (calls,
    /// `bank_sp`), which liveness doesn't see. A `mut` only for a register
    /// the body writes.
    ///
    /// Where all it takes is sp, its parameters (r0-r3 of a four-register
    /// function's array), an entry lr proven [`RET`] ([`lr_entries`]) and
    /// r4-r11 its summary shows reach no use (saved and restored for a
    /// caller that keeps its own), the body goes in the plain entry, `f_`, those its arguments by name,
    /// and the extended entry, `x_`, calls it with its `Regs`' values.
    /// Otherwise `f_` calls `x_` with [`Regs::call`]'s, and `x_` holds the
    /// body. A function that takes r4-r11 ([`taking`]) has a plain entry
    /// that panics: the plain one would zero them.
    ///
    /// A shaped function's plain entry takes its parameters and gives
    /// its results; its adapter, `a_<key>`, is the four-register form
    /// `call_fn` takes it by (`FNS`), and gives back the registers that
    /// aren't results as they came.
    pub(super) fn entries(&mut self, body: &str, ty: &str) -> String {
        let k = self.f.entry;
        let words = rust_words(body);
        let live = self
            .live_in
            .get(&self.f.entry)
            .copied()
            .unwrap_or(live::ALL);
        let written = written_words(body);
        // (register number or 15 + flag index, `mut `, name)
        let (mut taken, mut zeros) = (Vec::new(), Vec::new());
        let regs = (0..15).map(|r| (r, format!("r{r}"), live::reg(r), "0u32"));
        let flags = Flag::ALL.into_iter().map(|fl| {
            (
                15 + fl.index(),
                flag(fl).to_string(),
                live::flag(fl),
                "false",
            )
        });
        // A four-register function gives back as passed each of r0-r3
        // holding only its entry lr on every return ([`FnPrinter::ret`]):
        // taken, and kept as it came in `e<n>`.
        let kept = if self.me.is_none() { self.lr_left() } else { 0 };
        let keep_lines: String = (0..4)
            .filter(|r| kept & 1 << r != 0)
            .map(|r| format!("    let e{r}: u32 = r{r};\n"))
            .collect();
        for (i, name, bit, zero) in regs.chain(flags) {
            let keep = i < 4 && kept & 1 << i != 0;
            if !words.contains(name.as_str()) && !keep {
                continue;
            }
            let m = if written.contains(&name) { "mut " } else { "" };
            // Live as liveness has it, and read in the text: a stack local
            // written and never read is left out after liveness ran
            // ([`FnPrinter::frame_gone`]), and with it a save's read.
            if (live & bit != 0 && reads_name(body, &name)) || name == "r13" || keep {
                self.soft.unpacked += 1;
                taken.push((i, m, name));
            } else {
                zeros.push((format!("{m}{name}"), zero.to_string()));
            }
        }
        // The check of that, on the text alone: a register taken that the
        // printed code never reads (one kept as `e<n>` is read there).
        self.soft.unpacked_unread += taken_unread(
            body,
            taken
                .iter()
                .filter(|t| !(t.0 < 4 && kept & 1 << t.0 != 0))
                .map(|t| t.2.as_str()),
        );
        let let_line = |names: Vec<String>, from: Vec<String>| match &names[..] {
            [] => String::new(),
            [n] => format!("    let {n} = {};\n", from[0]),
            ns => format!("    let ({}) = ({});\n", ns.join(", "), from.join(", ")),
        };
        let taker = self.me.is_none() && self.passed(k) != 0;
        if self.gives(k) != 0 {
            self.soft.givers.push((k, self.gives(k)));
        }
        let params: u8 = self.me.map_or(0xf, |sh| sh.params);
        // r4-r11 as they came reach no use (a save, its restore unread:
        // callers keep their own) and come back in no result it gives
        // (agbcc's `pop {r3}; mov r8, r3` leaves the entry r8 in r3, which
        // a shaped function doesn't return unless r3 is a result): `x_`'s
        // and `Regs::call`'s zeroes alike.
        let returned = self.me.map_or(0xf, |sh| sh.results);
        let unused_high = unused_high(self.sums.get(k), returned);
        let in_f = !taker
            && taken.iter().all(|&(i, _, _)| {
                i == 13
                    || (i < 4 && params & 1 << i != 0)
                    // One a shaped function's liveness keeps live past its
                    // parameters (a read past a hole the prototype
                    // settles): 0, as `Regs::call` gives it.
                    || (i < 4 && self.me.is_some())
                    || (i == 14 && self.lr_ret)
                    || ((4..12).contains(&i) && unused_high)
            });
        // Each entry is kept apart ([`Entries`]): [`one_entry`] keeps
        // those the program calls once every function is printed.
        let mut e = Entries::default();
        // Its borrowed parameters (native/lift-lent-print): `pN: Lent<'_>`,
        // and rN, where the body reads it as it came, the `Lent`'s guest
        // address (with `--shadow-locals`; else `Lent::NOWHERE`, which a
        // null check finds nonzero): what it computes from
        // that reaches only the `Lent`'s accesses and passes, which print
        // over it.
        let borrowed = self.lends.borrowed.get(&k).copied().unwrap_or(0);
        // Its stack parameters (readable/lift-stack-args): `, saN: u32`
        // each, and an entry by registers or by `a_` loads them from the
        // frame's bytes there.
        let stack = self.my_stack_params().to_vec();
        let stack_sig: String = stack
            .iter()
            .map(|&(lo, _)| format!(", {}: u32", stack_param_name(lo)))
            .collect();
        let (x_lets, x_args) = stack_loads(&stack, "s.r[13]");
        let (a_lets, a_args) = stack_loads(&stack, "sp");
        let lent_lets: String = taken
            .iter()
            .filter(|&&(i, _, _)| i < 4 && borrowed & 1 << i != 0)
            .map(|&(i, m, ref name)| format!("    let {m}{name}: u32 = p{i}.addr();\n"))
            .collect();
        if !in_f && !stack_sig.is_empty() {
            self.hole(
                k & !1,
                HoleKind::Summary,
                "a function taking its stack arguments as parameters (readable/lift-stack-args) whose body needs its extended entry (its lr, r4-r11, r12 or flags as they came): its frame::stack_params check missed what FnPrinter::entries found",
            );
        }
        if in_f {
            self.soft.body_in_plain += 1;
            // Its arguments by name; `_` for one the body doesn't take.
            let arg = |r: usize| {
                taken
                    .iter()
                    .find(|&&(i, _, _)| i == r)
                    .map_or("_".to_string(), |(_, m, name)| format!("{m}{name}"))
            };
            let sig = match self.me {
                None => format!(
                    "{}: u32, [{}]: [u32; 4]",
                    arg(13),
                    (0..4).map(arg).collect::<Vec<_>>().join(", ")
                ),
                Some(sh) => {
                    std::iter::once(13)
                        .chain(shape::regs(sh.params))
                        .map(|r| match r < 4 && borrowed & 1 << r != 0 {
                            true => format!("p{r}: {}", self.lent_param_ty(r as u8)),
                            false => format!("{}: u32", arg(r)),
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                        + &stack_sig
                }
            };
            let call = match self.me {
                None => "s.r[13], [s.r[0], s.r[1], s.r[2], s.r[3]]".to_string(),
                Some(sh) => {
                    std::iter::once(13)
                        .chain(shape::regs(sh.params))
                        .map(|r| format!("s.r[{r}]"))
                        .collect::<Vec<_>>()
                        .join(", ")
                        + &x_args
                }
            };
            if let Some(sh) = self.me {
                e.adapter = format!(
                    "pub fn a_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let [mut r0, mut r1, mut r2, mut r3] = a; {a_lets}{}f_{k:08x}(g, sp{}{a_args})?; Ok([r0, r1, r2, r3]) }}\n",
                    lhs(sh.results),
                    args(sh.params),
                );
            }
            // The entry lr, proven `RET`, r0-r3 past its parameters and
            // r4-r11 (unused, as `Regs::call` gives them), then what it
            // declares.
            let (mut names, mut from): (Vec<String>, Vec<String>) = taken
                .iter()
                .filter(|&&(i, _, _)| {
                    (4..15).contains(&i) && i != 13 || i < 4 && params & 1 << i == 0
                })
                .map(|&(i, m, ref name)| {
                    let v = if i == 14 { "RET" } else { "0u32" };
                    (format!("{m}{name}"), v.to_string())
                })
                .unzip();
            for (n, z) in zeros {
                names.push(n);
                from.push(z);
            }
            e.no_x = format!(
                "pub fn f_{k:08x}(g: &mut Game, {sig}) -> Result<{ty}, Exit> {{\n{}",
                let_line(names, from) + &keep_lines + &lent_lets
            );
            // Registers can't hold a host local: nothing enters a borrower
            // by them ([`frame::lend`]), but a named one keeps `x_`.
            e.keep_x = if borrowed != 0 {
                format!(
                    "pub fn x_{k:08x}(g: &mut Game, s: Regs) -> Result<{ty}, Exit> {{ let _ = (g, s); panic!(\"0x{k:08x} borrows a host local: no entry by registers\") }}\n{}",
                    e.no_x
                )
            } else {
                format!(
                    "pub fn x_{k:08x}(g: &mut Game, s: Regs) -> Result<{ty}, Exit> {{ {x_lets}f_{k:08x}(g, {call}) }}\n{}",
                    e.no_x
                )
            };
            let all = e.all();
            self.soft.entries.insert(k, e);
            return all;
        }
        if !taker {
            self.soft.regs_call += 1;
        }
        // The plain entry: a call into `x_`, or where `x_` isn't needed,
        // the body's head with `Regs::call`'s registers in `s`.
        let (plain, head) = match self.me {
            None if taker => {
                let m = self.passed(k);
                self.soft.takers.push((k, m));
                let regs: Vec<String> = (4..12)
                    .filter(|r| m & 1 << (r - 4) != 0)
                    .map(|r| format!("r{r}"))
                    .collect();
                e.taker = true;
                (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let _ = (g, sp, a); panic!(\"0x{k:08x} takes {} from its caller, and this call (through a pointer the holes file's takes doesn't name, or a stand-in's) passes none\") }}\n",
                        regs.join(", ")
                    ),
                    String::new(),
                )
            }
            None => (
                format!(
                    "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ x_{k:08x}(g, Regs::call(sp, a)) }}\n"
                ),
                format!(
                    "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n    let s = Regs::call(sp, a);\n"
                ),
            ),
            Some(sh) => {
                let ps: String = shape::regs(sh.params)
                    .map(|r| match r < 4 && borrowed & 1 << r != 0 {
                        true => format!(", p{r}: {}", self.lent_param_ty(r as u8)),
                        false => format!(", a{r}: u32"),
                    })
                    .chain(std::iter::once(stack_sig.clone()))
                    .collect();
                let a: Vec<String> = (0..4)
                    .map(|r| {
                        if borrowed & 1 << r != 0 {
                            format!("p{r}.addr()")
                        } else if sh.params & 1 << r != 0 {
                            format!("a{r}")
                        } else {
                            "0".into()
                        }
                    })
                    .collect();
                let call_regs = format!("[{}]", a.join(", "));
                e.adapter = format!(
                    "pub fn a_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let [mut r0, mut r1, mut r2, mut r3] = a; {a_lets}{}f_{k:08x}(g, sp{}{a_args})?; Ok([r0, r1, r2, r3]) }}\n",
                    lhs(sh.results),
                    args(sh.params),
                );
                (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32{ps}) -> Result<{ty}, Exit> {{ x_{k:08x}(g, Regs::call(sp, {call_regs})) }}\n"
                    ),
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32{ps}) -> Result<{ty}, Exit> {{\n    let s = Regs::call(sp, {call_regs});\n"
                    ),
                )
            }
        };
        // One line: `let (mut r0, r13, mut r1) = (s.r[0], s.r[13], 0u32);`.
        let (mut names, mut from): (Vec<String>, Vec<String>) = taken
            .iter()
            .map(|&(i, m, ref name)| {
                let src = if i < 15 {
                    format!("s.r[{i}]")
                } else {
                    format!("s.f[{}]", i - 15)
                };
                (format!("{m}{name}"), src)
            })
            .unzip();
        for (n, z) in zeros {
            names.push(n);
            from.push(z);
        }
        let lets = let_line(names, from) + &keep_lines;
        e.keep_x = format!(
            "{plain}pub fn x_{k:08x}(g: &mut Game, s: Regs) -> Result<{ty}, Exit> {{\n{lets}"
        );
        e.no_x = if e.taker {
            e.keep_x.clone()
        } else {
            format!("{head}{lets}")
        };
        let all = e.all();
        self.soft.entries.insert(k, e);
        all
    }
}

/// The plain four-register entry of `k`, as `FNS` holds it: a shaped
/// function's adapter, or for one of `never` (it can't exit, so returns
/// its registers as they are: [`no_result`]) a closure taking them in
/// `Ok`.
pub(super) fn plain(shapes: &BTreeMap<u32, Shape>, never: &BTreeSet<u32>, k: u32) -> String {
    if shapes.contains_key(&k) {
        format!("a_{k:08x}")
    } else if never.contains(&k) {
        format!("|g, sp, a| Ok(f_{k:08x}(g, sp, a))")
    } else {
        format!("f_{k:08x}")
    }
}

/// What a catch point's call of a context save stores, till its function
/// prints whole: the registers [`catch_form`] sets back.
pub(super) const CTX_REGS: &str = "\u{5}";

/// And where [`catch_form`] sets them back.
const CTX_BACK: &str = "\u{6}";

/// A catch point's `match` form ([`longjmp`]), its `arms` printed: run in
/// the prelude's `catch_restore`, and a restore of the buffer its last
/// call of a save was given goes on at that call's return site
/// (`ctx_at`), r0-r3 as the restore returned them, its r4-r11 and sp as
/// they were at the call. [`fill_ctx_regs`] names those registers. Its
/// `return v` keeps the `Result` ([`cannot_exit`]), as the closure's type
/// says.
pub(super) fn catch_form(arms: &str, ty: &str) -> String {
    format!(
        "    let mut b = 0usize;
    let (mut ctx_buf, mut ctx_at): (u32, usize) = (0, 0);
    let mut ctx_regs = {CTX_REGS};
    loop {{
        let thrown = match catch_restore(|| -> Result<{ty}, Exit> {{ loop {{
        match b {{
{arms}            _ => unreachable!(),
        }}
        }} }}) {{
            Ok(v) => return v,
            Err(t) => t,
        }};
        let got = restored(thrown, ctx_buf);
{CTX_BACK}        b = ctx_at;
    }}
}}

"
    )
}

/// A resume point's `match` form ([`longjmp`]), its `arms` printed: run
/// in the prelude's `catch_restore`, and an unwinding of a restore of a
/// saved block whose sp is this frame's (its sp at the call under way)
/// and whose key is one of `targets` goes on there (each with the code
/// that does: its label's, or the jump into its function), r0-r3 and the r4-r12 the
/// restorer wrote as it had them ([`fill_resume_regs`] names them). Any
/// other goes on up.
pub(super) fn resume_form(arms: &str, ty: &str, targets: &[(u32, String)]) -> String {
    let keys: Vec<String> = targets.iter().map(|(k, _)| format!("{k:#010x}")).collect();
    let mut to = String::new();
    for (k, l) in targets {
        write!(to, "{k:#010x} => {l}, ").unwrap();
    }
    format!(
        "    let mut b = 0usize;
    loop {{
        let thrown = match catch_restore(|| -> Result<{ty}, Exit> {{ loop {{
        match b {{
{arms}            _ => unreachable!(),
        }}
        }} }}) {{
            Ok(v) => return v,
            Err(t) => t,
        }};
        let got = resumed(thrown, {RESUME_SP}, &[{}]);
{CTX_BACK}        match got.key {{ {to}_ => unreachable!() }}
    }}
}}

",
        keys.join(", ")
    )
}

/// Where [`resume_form`] passes its sp, till its function prints whole.
const RESUME_SP: &str = "\u{7}";

/// A resume point's text with its registers in ([`resume_form`]): r0-r3
/// and those of r4-r12 its body names, set from the restorer's, and its
/// sp, if it names one, the frame's to match.
pub(super) fn fill_resume_regs(s: &str) -> String {
    let words = rust_words(s);
    let has = |r: usize| words.contains(format!("r{r}").as_str());
    let mut back = String::new();
    for r in (0..4).filter(|&r| has(r)) {
        writeln!(back, "        r{r} = got.r[{r}];").unwrap();
    }
    for r in (4..13).filter(|&r| has(r)) {
        writeln!(
            back,
            "        if got.sets & 1 << {r} != 0 {{ r{r} = got.r[{r}]; }}"
        )
        .unwrap();
    }
    let sp = if has(13) { "Some(r13)" } else { "None" };
    s.replace(CTX_BACK, &back).replace(RESUME_SP, sp)
}

/// A catch point's text with its registers in ([`catch_form`]): those of
/// r0-r11 and sp its body names, taken at each call of the save and set
/// back with r0-r3 as the restore gave them.
pub(super) fn fill_ctx_regs(s: &str) -> String {
    let words = rust_words(s);
    let has = |r: usize| words.contains(format!("r{r}").as_str());
    let kept: Vec<String> = (4..12)
        .chain([13])
        .filter(|&r| has(r))
        .map(|r| format!("r{r}"))
        .collect();
    let mut back = String::new();
    for r in (0..4).filter(|&r| has(r)) {
        writeln!(back, "        r{r} = got[{r}];").unwrap();
    }
    for (i, r) in kept.iter().enumerate() {
        writeln!(back, "        {r} = ctx_regs[{i}];").unwrap();
    }
    let first = s.find(CTX_REGS).unwrap_or(0);
    let (head, rest) = s.split_at(first);
    let rest = rest
        .replacen(CTX_REGS, &format!("[0u32; {}]", kept.len()), 1)
        .replace(CTX_REGS, &format!("[{}]", kept.join(", ")))
        .replace(CTX_BACK, &back);
    format!("{head}{rest}")
}

/// A four-register entry `<from><key>` calling `<to><key>`, a function
/// of shape `sh` (a stand-in in its prototype's shape,
/// native/lift-proto-overrides): r0-r3 in, its results over them out.
pub(super) fn shaped_adapter(from: &str, k: u32, sh: Shape, to: &str) -> String {
    format!(
        "pub fn {from}{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let [mut r0, mut r1, mut r2, mut r3] = a; {}{to}{k:08x}(g, sp{})?; Ok([r0, r1, r2, r3]) }}\n",
        lhs(sh.results),
        args(sh.params),
    )
}

/// A function's return type: all of r0-r3 (`None`), or its results.
pub(super) fn ret_ty(s: Option<Shape>) -> String {
    match s.map(|s| s.results.count_ones()) {
        None => "[u32; 4]".into(),
        Some(0) => "()".into(),
        Some(1) => "u32".into(),
        Some(n) => format!("({})", vec!["u32"; n as usize].join(", ")),
    }
}

/// The registers of `m` as a value: `()`, `r0`, `(r0, r1)`.
pub(super) fn tuple(m: u8) -> String {
    let rs: Vec<String> = shape::regs(m).map(|r| format!("r{r}")).collect();
    match rs.len() {
        1 => rs[0].clone(),
        _ => format!("({})", rs.join(", ")),
    }
}

/// What a call's results are assigned to: nothing, `r0 = `, `(r0, r1) = `.
pub(super) fn lhs(m: u8) -> String {
    if m == 0 {
        String::new()
    } else {
        format!("{} = ", tuple(m))
    }
}

/// A call's arguments after `sp`: `, r0, r2`.
pub(super) fn args(m: u8) -> String {
    shape::regs(m).map(|r| format!(", r{r}")).collect()
}

/// `{r0, r1}`.
pub(super) fn reg_list(m: u16) -> String {
    (0..4)
        .filter(|r| m & 1 << r != 0)
        .map(|r| format!("r{r}"))
        .collect::<Vec<_>>()
        .join(", ")
}
