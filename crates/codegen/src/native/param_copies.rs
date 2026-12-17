//! A parameter takes its prototype's name in the signature where the body
//! printed it as its register (unit `readable/c-params`).
//!
//! agbcc moves an argument out of r0-r3 into the register its variable
//! lives in (`adds r4, r0, #0`) or narrows it there (`lsl #24; lsr #24`),
//! so a body that writes r0 later (a call's result, its own) kept r0 as the
//! parameter's name: `fn f(g, r13, mut r0: u32)`, `let mut task = 0u32;`,
//! `task = r0;`, and r0 read again. Here the parameter is the variable:
//! `fn f(g, r13, task: u32)`, the copy and the variable's zero declaration
//! gone, rN's reads up to its next write the name's (`taskId = r0 as u8 as
//! u32;` reads `taskId = taskId as u8 as u32;`), and rN declared at that
//! write (`let r0: u32 = f(g, r13);`, or `let mut r0: u32;` ahead of the
//! labelled block holding it). A value bound to rN as it came (`let v43:
//! u32 = r2;`, then `len = v43;`) is the copy's too.
//!
//! On the text alone, with each block's kind (`Kind`: a loop, a
//! labelled block, any other) for what runs when:
//!
//! - the copy (`task = r0;`, `let task: u32 = r0;`, or of the alias) runs
//!   once, first of anything after it: in no block but labelled ones, none
//!   left by a `break` before it; before it the name is only declared,
//!   with zero (`let mut task = 0u32;`, or its place in a `let (…) = (…);`),
//!   or, with no copy, declared so once or named nowhere;
//! - the first write of rN or the name past the copy ends the reads: no
//!   loop holds a read and it (a read after it in the loop's next turn
//!   would be the new value's), nor it a read of rN in its own value;
//! - rN's write, that one or the first naming rN past the name's, runs
//!   before every later line, as the copy does, so rN past it is its own.
//!
//! Exact: the name held the parameter's value until it was first written
//! (a zero-declared local is never read before its write: the printer
//! declares so only what liveness shows unread), rN's entry value had no
//! reader past its next write, and the alias is the entry value while
//! neither is written, up to a `let` binding its name again.
//!
//! Signedness and narrowing stay: a narrowed copy (`taskId = r0 as u8 as
//! u32;`) is the name's first write and keeps its casts, and a parameter
//! C declares signed folds only where the signed pass's casts don't rise
//! for it ([`keep_signs`]: first_long's `n`, compared signed, stays a
//! local the pass declares `i32`).
//!
//! On by default (metric `params_folded`); `GBAA_PARAM_COPIES=off` leaves
//! it out, for an A/B. Turned on once Emerald's and Metroid's lifts with it
//! built and passed their native route checks (readable/c-params-on).

use super::joins::delta;
use std::collections::BTreeSet;

/// `line` without its comments (`// …` to its end, `/* … */`).
fn code(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let a = rest.find("/*");
        let b = rest.find("//");
        match (a, b) {
            (Some(a), b) if b.is_none_or(|b| a < b) => {
                out.push_str(&rest[..a]);
                match rest[a..].find("*/") {
                    Some(e) => rest = &rest[a + e + 2..],
                    None => return out,
                }
            }
            (_, Some(b)) => {
                out.push_str(&rest[..b]);
                return out;
            }
            _ => {
                out.push_str(rest);
                return out;
            }
        }
    }
}

/// Whether `text` holds `w` as a word (not after a `.`: a field).
fn has_word(text: &str, w: &str) -> bool {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    text.match_indices(w).any(|(i, _)| {
        let j = i + w.len();
        (i == 0 || !word(b[i - 1]) && b[i - 1] != b'.') && (j == b.len() || !word(b[j]))
    })
}

/// The body's head: the first line opening a function's body (`pub fn
/// …(…) … {`), not a one-line entry.
fn head(lines: &[&str]) -> Option<usize> {
    lines.iter().position(|l| {
        let t = l.trim_end();
        t.starts_with("pub fn ") && t.ends_with('{')
    })
}

/// The parameter `reg` in signature `sig`: the byte range of `mut rN:
/// u32` or `rN: u32` and whether it had `mut`.
fn param_at(sig: &str, reg: &str) -> Option<(usize, usize)> {
    for p in [format!("mut {reg}: u32"), format!("{reg}: u32")] {
        for (i, _) in sig.match_indices(&p) {
            let before = &sig[..i];
            let after = &sig[i + p.len()..];
            if (before.ends_with(", ") || before.ends_with('('))
                && (after.starts_with(',') || after.starts_with(')'))
            {
                return Some((i, i + p.len()));
            }
        }
    }
    None
}

/// The zero declaration of `name` in `let` line `t` (trimmed): `let mut
/// x = 0u32;`, `let mut x: u32 = 0;` or a place in `let (mut a, mut x) =
/// (0u32, 0u32);`. The line without it (empty when nothing is left).
fn without_decl(t: &str, name: &str) -> Option<String> {
    let zero = |v: &str| matches!(v.trim(), "0u32" | "0");
    let single = |p: &str| {
        let p = p.trim();
        let p = p.strip_prefix("mut ").unwrap_or(p);
        let p = p.strip_suffix(": u32").unwrap_or(p);
        p == name
    };
    let body = t.strip_prefix("let ")?.strip_suffix(';')?;
    let (lhs, rhs) = body.split_once(" = ")?;
    if let (Some(ls), Some(rs)) = (
        lhs.strip_prefix('(').and_then(|l| l.strip_suffix(')')),
        rhs.strip_prefix('(').and_then(|r| r.strip_suffix(')')),
    ) {
        let ls: Vec<&str> = ls.split(", ").collect();
        let rs: Vec<&str> = rs.split(", ").collect();
        if ls.len() != rs.len() {
            return None;
        }
        let at = ls.iter().position(|p| single(p))?;
        if !zero(rs[at]) {
            return None;
        }
        let keep: Vec<(&str, &str)> = ls
            .iter()
            .zip(&rs)
            .enumerate()
            .filter(|&(i, _)| i != at)
            .map(|(_, (l, r))| (*l, *r))
            .collect();
        return Some(match &keep[..] {
            [] => String::new(),
            [(l, r)] => format!("let {l} = {r};"),
            _ => format!(
                "let ({}) = ({});",
                keep.iter().map(|p| p.0).collect::<Vec<_>>().join(", "),
                keep.iter().map(|p| p.1).collect::<Vec<_>>().join(", ")
            ),
        });
    }
    (single(lhs) && zero(rhs)).then(String::new)
}

/// Trimmed code `t` as an assignment `lhs = rhs;` (no `==`, one line).
fn assignment(t: &str) -> Option<(&str, &str)> {
    let st = t.strip_suffix(';')?;
    let (lhs, rhs) = st.split_once(" = ")?;
    (!rhs.starts_with('=') && !lhs.contains(['=', '<', '>', '!'])).then_some((lhs, rhs))
}

/// The names assignment target `lhs` writes: `x`, or each of a tuple's or
/// array's (`(r0, r1)`); none for anything else (a field, a `let`).
fn targets(lhs: &str) -> Vec<&str> {
    let inner = lhs
        .strip_prefix('(')
        .and_then(|l| l.strip_suffix(')'))
        .or_else(|| lhs.strip_prefix('[').and_then(|l| l.strip_suffix(']')));
    match inner {
        Some(i) => i.split(", ").map(str::trim).collect(),
        None => vec![lhs.trim()],
    }
}

/// What opened a block: a loop runs its statements again; a labelled
/// block (`'b2: {`) runs them once, left early only by a `break` to its
/// label; any other (`if`, `else`, a `match` or an arm) may not run them.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Loop,
    Label(String),
    Other,
}

/// The blocks open before each line from `h` (the function's own first),
/// innermost last: each its opening line and kind.
fn blocks(codes: &[String], h: usize) -> Vec<Vec<(usize, Kind)>> {
    let mut out = vec![Vec::new(); codes.len() + 1];
    let mut st: Vec<(usize, Kind)> = Vec::new();
    for (i, c) in codes.iter().enumerate().skip(h) {
        out[i] = st.clone();
        let b = c.as_bytes();
        let (mut in_str, mut esc, mut from) = (false, false, 0);
        for (k, &ch) in b.iter().enumerate() {
            if in_str {
                match ch {
                    _ if esc => esc = false,
                    b'\\' => esc = true,
                    b'"' => in_str = false,
                    _ => {}
                }
                continue;
            }
            match ch {
                b'"' => in_str = true,
                b'{' => {
                    let t = c[from..k].trim();
                    let t = t.strip_prefix("else").map_or(t, str::trim);
                    let unlabelled = match t.strip_prefix('\'') {
                        Some(l) => l.split_once(':').map_or(t, |(_, r)| r.trim()),
                        None => t,
                    };
                    let kind = if ["loop", "while ", "for "]
                        .iter()
                        .any(|p| unlabelled.starts_with(p))
                    {
                        Kind::Loop
                    } else if let Some(l) = t.strip_prefix('\'').and_then(|l| l.strip_suffix(':')) {
                        Kind::Label(l.to_string())
                    } else {
                        Kind::Other
                    };
                    st.push((i, kind));
                    from = k + 1;
                }
                b'}' => {
                    st.pop();
                    from = k + 1;
                }
                b';' => from = k + 1,
                _ => {}
            }
        }
    }
    out[codes.len()] = st;
    out
}

/// A write of rN past which rN is its own: its line, whether it is `rN =
/// …;` (else a tuple's or array's), and, where it is in a labelled block,
/// the line opening the outermost, before which rN is declared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegWrite {
    pub line: usize,
    pub plain: bool,
    pub decl_at: Option<usize>,
}

/// Where the parameter's register is written past the copy, or its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    /// Neither is written again: every read of rN is the name's.
    None,
    /// rN's write; its value's reads of rN are the name's.
    Reg(RegWrite),
    /// The name's write, at this line (its value's reads of rN the
    /// name's), then the next of rN, if rN is named again.
    Name(usize, Option<RegWrite>),
}

/// One parameter taken by its variable's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fold {
    /// The register parameter, `r0`-`r3`.
    pub reg: String,
    /// The variable's name, the prototype's.
    pub name: String,
    /// The body writes the name past the copy (or its `let` had `mut`).
    pub mutable: bool,
    /// The copy's line in the text [`plan`] read, if there is one.
    pub copy: Option<usize>,
    /// The lines before the write whose rN reads take the name.
    pub reads: Vec<usize>,
    /// The first write of rN or the name past the copy.
    pub write: Write,
    /// A value bound to rN as it came (its line, its name, whether a read
    /// past the write keeps it), and the lines before the write whose
    /// reads of it take the name.
    pub alias: Option<(usize, String, bool)>,
    pub alias_reads: Vec<usize>,
}

/// Whether a parameter may take prototype name `id`: not a name Rust
/// can't bind (`type`, `self`) nor one of the printer's own (`r4`, `g`).
pub fn takes(id: &str) -> bool {
    !super::local_names::printers(id) && syn::parse_str::<syn::Ident>(id).is_ok()
}

/// The name `t` binds to `reg` as it came: `let v43: u32 = r2;`.
fn alias_of(t: &str, reg: &str) -> Option<String> {
    let lhs = t
        .strip_suffix(&format!(" = {reg};"))?
        .strip_prefix("let ")?;
    let x = lhs.strip_suffix(": u32").unwrap_or(lhs);
    (!x.is_empty() && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| x.to_string())
}

/// The parameters of the function text `text` (its entries and body,
/// from the first `pub fn` line with a body) that [`apply`] folds, given
/// the prototype's name of each of r0-r3.
pub fn plan(text: &str, protos: &[Option<String>; 4]) -> Vec<Fold> {
    let lines: Vec<&str> = text.lines().collect();
    let Some(h) = head(&lines) else {
        return Vec::new();
    };
    let sig = lines[h];
    let n = lines.len();
    let codes: Vec<String> = lines.iter().map(|l| code(l)).collect();
    let st = blocks(&codes, h);
    let top = |i: usize| st[i].len() == 1;
    let in_loop = |i: usize| st[i].iter().any(|b| b.1 == Kind::Loop);
    let share_loop =
        |i: usize, j: usize| st[i].iter().any(|b| b.1 == Kind::Loop && st[j].contains(b));
    // A write at line `j` every later line runs after: in no block but
    // labelled ones, none of which a `break` before it leaves.
    let dominates = |j: usize| {
        delta(&codes[j]) == 0
            && st[j][1..].iter().all(|(o, k)| match k {
                Kind::Label(l) => {
                    let brk = format!("break '{l}");
                    !(*o..j).any(|i| {
                        codes[i].match_indices(&brk).any(|(x, _)| {
                            !codes[i][x + brk.len()..]
                                .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                        })
                    })
                }
                _ => false,
            })
    };
    let reg_write = |j: usize, reg: &str, name: &str| -> Option<RegWrite> {
        let (lhs, _) = assignment(codes[j].trim())?;
        let ts = targets(lhs);
        (ts.contains(&reg) && !ts.contains(&name) && dominates(j)).then(|| RegWrite {
            line: j,
            plain: ts.len() == 1 && lhs.trim() == reg,
            decl_at: st[j].get(1).map(|b| b.0),
        })
    };
    let mut out = Vec::new();
    let mut names_used: BTreeSet<String> = BTreeSet::new();
    'p: for (r, name) in protos.iter().enumerate() {
        let Some(name) = name else { continue };
        let reg = format!("r{r}");
        if param_at(sig, &reg).is_none() || has_word(sig, name) || names_used.contains(name) {
            continue;
        }
        let copy_forms = [
            format!("{name} = {reg};"),
            format!("let {name}: u32 = {reg};"),
            format!("let mut {name}: u32 = {reg};"),
            format!("let {name} = {reg};"),
            format!("let mut {name} = {reg};"),
        ];
        let (mut decls, mut copy, mut reads, mut w) = (Vec::new(), None, Vec::new(), None);
        // A value bound to rN as it came (`let v43: u32 = r2;`), which the
        // copy may copy instead (`len = v43;`).
        let mut alias: Option<(usize, String)> = None;
        for (i, c) in codes.iter().enumerate().skip(h + 1) {
            if copy.is_none() && top(i) && without_decl(c.trim(), name).is_some() {
                decls.push(i);
                continue;
            }
            // The copy runs first of anything after it, once.
            let of_alias = alias
                .as_ref()
                .is_some_and(|(_, x)| c.trim() == format!("{name} = {x};"));
            if copy.is_none()
                && (of_alias || copy_forms.iter().any(|f| c.trim() == f))
                && dominates(i)
            {
                copy = Some(i);
                continue;
            }
            // A `let` binding either is a write (`written_words` sees
            // `x = `, not `let x: T = `).
            let ws = super::written_words(c);
            let w_reg = ws.contains(&reg) || super::joins::binds(c, &reg);
            let w_name = ws.contains(name.as_str()) || super::joins::binds(c, name);
            if !w_reg && !w_name {
                if has_word(c, &reg) {
                    reads.push(i);
                    if copy.is_none()
                        && alias.is_none()
                        && dominates(i)
                        && let Some(x) = alias_of(c.trim(), &reg)
                    {
                        alias = Some((i, x));
                    }
                }
                // Before the copy the name held no value of the parameter's.
                if copy.is_none() && has_word(c, name) {
                    continue 'p;
                }
                continue;
            }
            w = Some(i);
            break;
        }
        let let_copy = copy.is_some_and(|c| codes[c].trim().starts_with("let "));
        let decls_ok = match copy {
            Some(_) => decls.len() == usize::from(!let_copy),
            // No copy: the name declared with zero, or nowhere.
            None => {
                decls.len() == 1
                    || (decls.is_empty() && !(h + 1..n).any(|i| has_word(&codes[i], name)))
            }
        };
        if !decls_ok || (copy.is_none() && reads.is_empty() && w.is_none()) {
            continue;
        }
        // The alias's reads before the write are the name's too; one
        // past it keeps the alias.
        let (mut alias_reads, mut keep_alias) = (Vec::new(), false);
        if let Some((a, x)) = &alias {
            // A `let` binding the alias's name again (the printer reuses
            // `vN` in another block) is another value up to the end of the
            // block holding it; past that block the alias is read again.
            let rebinds: Vec<usize> = (a + 1..n)
                .filter(|&i| super::joins::binds(&codes[i], x))
                .collect();
            let shadowed = |i: usize| {
                rebinds
                    .iter()
                    .any(|&b| b < i && st[b].last().is_some_and(|o| st[i].contains(o)))
            };
            let end = w.unwrap_or(n);
            // A rebinding reads the alias in its value alone.
            let of_alias = |i: usize| {
                if rebinds.contains(&i) {
                    !shadowed(i)
                        && codes[i]
                            .split_once(" = ")
                            .is_some_and(|(_, v)| has_word(v, x))
                } else {
                    has_word(&codes[i], x) && !shadowed(i)
                }
            };
            alias_reads = (a + 1..end)
                .filter(|&i| Some(i) != copy && of_alias(i))
                .collect();
            keep_alias = (end..n).any(|i| Some(i) != w && of_alias(i));
            // The write's value reads the alias's name as another value.
            if let Some(j) = w
                && shadowed(j)
                && assignment(codes[j].trim()).is_some_and(|(_, rhs)| has_word(rhs, x))
            {
                continue;
            }
            if let Some(j) = w
                && let Some((_, rhs)) = assignment(codes[j].trim())
                && has_word(rhs, x)
                && in_loop(j)
            {
                continue;
            }
        }
        // A read before the write runs before it: no loop holds both.
        if let Some(j) = w
            && reads.iter().chain(&alias_reads).any(|&i| share_loop(i, j))
        {
            continue;
        }
        let write = match w {
            None => Write::None,
            Some(j) => {
                let Some((lhs, rhs)) = assignment(codes[j].trim()) else {
                    continue;
                };
                let ts = targets(lhs);
                // Its value's reads of rN, as a read before it.
                if has_word(rhs, &reg) && in_loop(j) {
                    continue;
                }
                if ts.contains(&reg.as_str()) {
                    match reg_write(j, &reg, name) {
                        Some(rw) => Write::Reg(rw),
                        None => continue,
                    }
                } else if ts.contains(&name.as_str()) {
                    // Past the name's write, rN's next naming writes it.
                    match (j + 1..n).find(|&i| has_word(&codes[i], &reg)) {
                        None => Write::Name(j, None),
                        Some(k) => match reg_write(k, &reg, name) {
                            Some(rw)
                                if assignment(codes[k].trim())
                                    .is_some_and(|(_, r)| !has_word(r, &reg)) =>
                            {
                                Write::Name(j, Some(rw))
                            }
                            _ => continue,
                        },
                    }
                } else {
                    continue;
                }
            }
        };
        let from = copy.map_or(h + 1, |c| c + 1);
        let rest: String = (from..n)
            .filter(|i| !decls.contains(i))
            .map(|i| codes[i].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let mutable = copy.is_some_and(|c| codes[c].trim().starts_with("let mut "))
            || super::written_words(&rest).contains(name.as_str());
        names_used.insert(name.clone());
        out.push(Fold {
            reg,
            name: name.clone(),
            mutable,
            copy,
            reads,
            write,
            alias: alias.map(|(a, x)| (a, x, keep_alias)),
            alias_reads,
        });
    }
    out
}

/// Of `folds` ([`plan`]'s, of `text`), those that keep the signed pass's
/// casts: a parameter C declares signed (`signed`, by register) and
/// the body compares signed was a zero-declared local the signed pass
/// could declare `i32` for nothing; as a `u32` parameter it is bound again
/// for a cast and a line, or keeps a cast at each compare (first_long's
/// `n`). `casts` is what a text costs once signed ([`super::signed`]):
/// each signed fold stays only where it costs no more than leaving it.
pub fn keep_signs(
    text: &str,
    folds: Vec<Fold>,
    signed: &[bool; 4],
    casts: impl Fn(&str) -> usize,
) -> Vec<Fold> {
    let is_signed = |f: &Fold| {
        f.reg[1..]
            .parse::<usize>()
            .ok()
            .and_then(|r| signed.get(r))
            .copied()
            .unwrap_or(false)
    };
    if !folds.iter().any(is_signed) {
        return folds;
    }
    let (mut kept, tried): (Vec<Fold>, Vec<Fold>) = folds.into_iter().partition(|f| !is_signed(f));
    let mut base = casts(&apply(text, &kept, true));
    for f in tried {
        let mut with = kept.clone();
        with.push(f);
        let c = casts(&apply(text, &with, true));
        if c <= base {
            kept = with;
            base = c;
        }
    }
    // In the registers' order, as [`plan`] gave them.
    kept.sort_by(|a, b| a.reg.cmp(&b.reg));
    kept
}

/// `l` with each word `from` (not a field) as `to`.
fn rename_in(l: &str, from: &str, to: &str) -> String {
    let m = std::collections::BTreeMap::from([(from.to_string(), to.to_string())]);
    super::local_names::rename(l, &m)
}

/// `text` with `folds` made ([`plan`]'s, of the same text): each
/// parameter by its name, the copy and the zero declaration gone, rN's
/// reads up to its next write the name's, and rN declared at that write.
/// `body` false: `text` is a printed entry's head alone
/// ([`super::Entries`]), of which the signature and declarations change.
pub fn apply(text: &str, folds: &[Fold], body: bool) -> String {
    if folds.is_empty() {
        return text.to_string();
    }
    let mut lines: Vec<Option<String>> = text.lines().map(|l| Some(l.to_string())).collect();
    let Some(h) = head(
        &lines
            .iter()
            .map(|l| l.as_deref().unwrap_or(""))
            .collect::<Vec<_>>(),
    ) else {
        return text.to_string();
    };
    let codes: Vec<String> = lines
        .iter()
        .map(|l| code(l.as_deref().unwrap_or("")))
        .collect();
    let st = blocks(&codes, h);
    let writes_after = |from: usize, w: &str| -> bool {
        let rest: String = codes[from.min(codes.len())..].join("\n");
        super::written_words(&rest).contains(w)
    };
    let indent = |l: &str| l[..l.len() - l.trim_start().len()].to_string();
    // Lines to put before others: rN's declarations ahead of a block.
    let mut before: Vec<(usize, String)> = Vec::new();
    for f in folds {
        let (reg, name) = (&f.reg, &f.name);
        // The signature.
        if let Some(sig) = lines[h].clone()
            && let Some((a, b)) = param_at(&sig, reg)
        {
            let m = if f.mutable { "mut " } else { "" };
            lines[h] = Some(format!("{}{m}{name}: u32{}", &sig[..a], &sig[b..]));
        }
        // The zero declaration, before the copy or the write (an entry's
        // head has neither).
        let end = match (body, f.copy, &f.write) {
            (false, _, _) => lines.len(),
            (true, Some(c), _) => c,
            (true, None, Write::Reg(rw)) => rw.line,
            (true, None, Write::Name(j, _)) => *j,
            (true, None, Write::None) => lines.len(),
        };
        for i in h + 1..end {
            if st[i].len() != 1 || !has_word(&codes[i], name) {
                continue;
            }
            // The line as an earlier fold left it (two may share it).
            let Some(l) = lines[i].clone() else { continue };
            if let Some(rest) = without_decl(code(&l).trim(), name) {
                lines[i] = (!rest.is_empty()).then(|| format!("{}{rest}", indent(&l)));
            }
        }
        if !body {
            continue;
        }
        if let Some(c) = f.copy {
            lines[c] = None;
        }
        for &i in &f.reads {
            if let Some(l) = &lines[i] {
                lines[i] = Some(rename_in(l, reg, name));
            }
        }
        if let Some((a, x, keep)) = &f.alias {
            for &i in &f.alias_reads {
                if let Some(l) = &lines[i] {
                    lines[i] = Some(rename_in(l, x, name));
                }
            }
            if !keep {
                lines[*a] = None;
            }
        }
        let alias = f.alias.as_ref().map(|a| a.1.as_str());
        // A write's value reads rN as the name; rN declared at its own.
        let value = |lines: &mut Vec<Option<String>>, j: usize| -> Option<(String, String)> {
            let l = lines[j].clone()?;
            let t = l.trim_start();
            let eq = t.find(" = ")?;
            let (lhs, rhs) = t.split_at(eq);
            let mut rhs = rename_in(rhs, reg, name);
            if let Some(x) = alias {
                rhs = rename_in(&rhs, x, name);
            }
            // A copy in an `if` (`task = r0;`) is the name's own value.
            lines[j] = (lhs.trim() != name || rhs != format!(" = {name};"))
                .then(|| format!("{}{lhs}{rhs}", indent(&l)));
            Some((lhs.to_string(), rhs))
        };
        let declare =
            |lines: &mut Vec<Option<String>>, before: &mut Vec<(usize, String)>, rw: &RegWrite| {
                let Some(l) = lines[rw.line].clone() else {
                    return;
                };
                let m = if writes_after(rw.line + 1, reg) {
                    "mut "
                } else {
                    ""
                };
                match rw.decl_at {
                    Some(o) => {
                        let at = lines[o].as_deref().map(indent).unwrap_or_default();
                        before.push((o, format!("{at}let mut {reg}: u32;")));
                    }
                    None if rw.plain => {
                        let t = l.trim_start();
                        lines[rw.line] = Some(format!(
                            "{}let {m}{reg}: u32{}",
                            indent(&l),
                            &t[reg.len()..]
                        ));
                    }
                    None => before.push((rw.line, format!("{}let {m}{reg}: u32;", indent(&l)))),
                }
            };
        match &f.write {
            Write::None => {}
            Write::Reg(rw) => {
                value(&mut lines, rw.line);
                declare(&mut lines, &mut before, rw);
            }
            Write::Name(j, rw) => {
                value(&mut lines, *j);
                if let Some(rw) = rw {
                    declare(&mut lines, &mut before, rw);
                }
            }
        }
    }
    for (i, d) in before.into_iter().rev() {
        if let Some(l) = &lines[i] {
            lines[i] = Some(format!("{d}\n{l}"));
        }
    }
    let mut s: String = lines.into_iter().flatten().map(|l| l + "\n").collect();
    if !text.ends_with('\n') {
        s.pop();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protos(ns: &[&str]) -> [Option<String>; 4] {
        std::array::from_fn(|i| ns.get(i).map(|n| n.to_string()))
    }

    #[test]
    fn a_copied_parameter_takes_its_name() {
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let mut task = 0u32;\n    // c:1\n    r13 = r13.wrapping_add(0xfffffff8u32);\n    task = r0;\n    r0 = h(g, r13);\n    if r0 != 0 {\n        g.set(task, r0);\n    }\n    return 0x0u32;\n}\n";
        let p = plan(t, &protos(&["task"]));
        assert_eq!(p.len(), 1);
        let out = apply(t, &p, true);
        assert_eq!(
            out,
            "pub fn f(g: &mut Game, mut r13: u32, task: u32) -> u32 {\n    // c:1\n    r13 = r13.wrapping_add(0xfffffff8u32);\n    let r0: u32 = h(g, r13);\n    if r0 != 0 {\n        g.set(task, r0);\n    }\n    return 0x0u32;\n}\n"
        );
    }

    #[test]
    fn a_tuple_declaration_and_write() {
        let t = "pub fn f(g: &mut Game, _: u32, mut r0: u32, mut r1: u32) -> u32 {\n    let (mut a, mut b, mut c) = (0u32, 0u32, 0u32);\n    b = r1;\n    (r0, r1) = h(g)?;\n    r1 = r1 + b;\n    return r1;\n}\n";
        let p = plan(t, &protos(&["x", "b"]));
        assert_eq!(
            p.iter()
                .map(|f| (f.reg.as_str(), f.name.as_str(), f.mutable))
                .collect::<Vec<_>>(),
            [("r0", "x", false), ("r1", "b", false)]
        );
        let out = apply(t, &p, true);
        assert_eq!(
            out,
            "pub fn f(g: &mut Game, _: u32, x: u32, b: u32) -> u32 {\n    let (mut a, mut c) = (0u32, 0u32);\n    let r0: u32;\n    let mut r1: u32;\n    (r0, r1) = h(g)?;\n    r1 = r1 + b;\n    return r1;\n}\n"
        );
    }

    #[test]
    fn an_entry_value_read_again_keeps_the_register() {
        // Read in a loop that writes it.
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let mut task = 0u32;\n    task = r0;\n    loop {\n        h(r0);\n        r0 = 1;\n    }\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        // Read past a write of the name.
        let t = "pub fn f(g: &mut Game, mut r13: u32, r0: u32) -> u32 {\n    let mut task = 0u32;\n    task = r0;\n    task = 2;\n    return r0;\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        // The copy inside a loop.
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let mut task = 0u32;\n    loop {\n        task = r0;\n    }\n    r0 = 1;\n    return task;\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        // The first write in a block: a path past it keeps the entry value.
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let mut task = 0u32;\n    task = r0;\n    if c {\n        r0 = 1;\n    }\n    return r0;\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        // The name read before the copy.
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let mut task = 0u32;\n    h(task);\n    task = r0;\n    return task;\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
    }

    #[test]
    fn reads_before_the_next_write_take_the_name() {
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let mut sprite = 0u32;\n    sprite = r0;\n    h(g, r13, r0);\n    if c {\n        k(r0);\n    }\n    r0 = r0 + 1;\n    loop {\n        r0 = r0 + sprite;\n    }\n}\n";
        let p = plan(t, &protos(&["sprite"]));
        assert_eq!(p.len(), 1);
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, mut r13: u32, sprite: u32) -> u32 {\n    h(g, r13, sprite);\n    if c {\n        k(sprite);\n    }\n    let mut r0: u32 = sprite + 1;\n    loop {\n        r0 = r0 + sprite;\n    }\n}\n"
        );
        // Never written again: every read.
        let t = "pub fn f(g: &mut Game, r13: u32, r0: u32) -> () {\n    let mut sprite = 0u32;\n    sprite = r0;\n    loop {\n        h(r0, sprite);\n    }\n}\n";
        let p = plan(t, &protos(&["sprite"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, r13: u32, sprite: u32) -> () {\n    loop {\n        h(sprite, sprite);\n    }\n}\n"
        );
    }

    #[test]
    fn two_folds_share_a_declaration() {
        let t = "pub fn f(g: &mut Game, r13: u32, mut r0: u32, r1: u32) -> () {\n    let (mut r4, mut slot, mut step) = (0u32, 0u32, 0u32);\n    slot = r0;\n    step = r1;\n    r0 = h(g, r13);\n    g.set(r0, slot + step);\n}\n";
        let p = plan(t, &protos(&["slot", "step"]));
        assert_eq!(p.len(), 2);
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, r13: u32, slot: u32, step: u32) -> () {\n    let mut r4 = 0u32;\n    let r0: u32 = h(g, r13);\n    g.set(r0, slot + step);\n}\n"
        );
    }

    #[test]
    fn a_narrowed_copy_in_a_labelled_block() {
        let t = "pub fn f(g: &mut Game, mut r13: u32, r0: u32) -> () {\n    let mut taskId = 0u32;\n    'b2: {\n        r13 = r13.wrapping_add(0xfffffffcu32);\n        taskId = r0 as u8 as u32;\n        if c {\n            break 'b2;\n        }\n        h(g, taskId);\n    }\n}\n";
        let p = plan(t, &protos(&["taskId"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, mut r13: u32, mut taskId: u32) -> () {\n    'b2: {\n        r13 = r13.wrapping_add(0xfffffffcu32);\n        taskId = taskId as u8 as u32;\n        if c {\n            break 'b2;\n        }\n        h(g, taskId);\n    }\n}\n"
        );
        // rN written in the block, after a break out of it: not declared
        // there.
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    'b2: {\n        let v1: u32 = r0 as u8 as u32;\n        if v1 == 0 {\n            break 'b2;\n        }\n        r0 = h(g);\n    }\n    return r0;\n}\n";
        assert!(plan(t, &protos(&["taskId"])).is_empty());
        // No break before it: declared ahead of the block.
        let t = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    'b2: {\n        let v1: u32 = r0 as u8 as u32;\n        r0 = h(g, v1);\n        if r0 == 0 {\n            break 'b2;\n        }\n    }\n    return r0;\n}\n";
        let p = plan(t, &protos(&["taskId"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, mut r13: u32, taskId: u32) -> u32 {\n    let mut r0: u32;\n    'b2: {\n        let v1: u32 = taskId as u8 as u32;\n        r0 = h(g, v1);\n        if r0 == 0 {\n            break 'b2;\n        }\n    }\n    return r0;\n}\n"
        );
    }

    #[test]
    fn a_let_of_either_name_ends_the_reads() {
        let t = "pub fn f(g: &mut Game, mut r13: u32, r0: u32) -> () {\n    h(r0);\n    let r0: u32 = k(g);\n    h(r0);\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        let t = "pub fn f(g: &mut Game, mut r13: u32, r0: u32) -> () {\n    h(r0);\n    let task: Ref<t::Task> = k(g);\n    h(r0);\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
    }

    #[test]
    fn a_copy_through_an_alias() {
        let t = "pub fn f(g: &mut Game, r13: u32, r2: u32) -> () {\n    let mut len = 0u32;\n    let v43: u32 = r2;\n    len = v43;\n    h(v43 + 1);\n    if len > 3 {\n        len = v43 + 2;\n    }\n    h(len);\n}\n";
        let p = plan(t, &protos(&["a", "b", "len"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, r13: u32, mut len: u32) -> () {\n    h(len + 1);\n    if len > 3 {\n        len = len + 2;\n    }\n    h(len);\n}\n"
        );
        // Read past the name's write: the alias stays.
        let t = "pub fn f(g: &mut Game, r13: u32, r2: u32) -> () {\n    let mut len = 0u32;\n    let v43: u32 = r2;\n    len = v43;\n    len = 4;\n    h(v43 + len);\n}\n";
        let p = plan(t, &protos(&["a", "b", "len"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, r13: u32, mut len: u32) -> () {\n    let v43: u32 = len;\n    len = 4;\n    h(v43 + len);\n}\n"
        );
    }

    #[test]
    fn an_alias_name_bound_again_is_another_value() {
        let t = "pub fn f(g: &mut Game, r13: u32, r0: u32) -> () {\n    let mut sprite = 0u32;\n    let v24: u32 = r0;\n    sprite = v24;\n    h(v24);\n    if c {\n        let v24: bool = k(g) == 0;\n        if v24 {\n            h(sprite);\n        }\n    }\n}\n";
        let p = plan(t, &protos(&["sprite"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, r13: u32, sprite: u32) -> () {\n    h(sprite);\n    if c {\n        let v24: bool = k(g) == 0;\n        if v24 {\n            h(sprite);\n        }\n    }\n}\n"
        );
    }

    #[test]
    fn an_alias_read_past_the_block_rebinding_it_is_the_name() {
        // The `else` reads the first `v16`, not the `if`'s.
        let t = "pub fn f(g: &mut Game, r13: u32, r1: u32) -> () {\n    let mut p = 0u32;\n    let v16: u32 = r1;\n    p = v16;\n    if c {\n        let v16: u32 = k(g, p);\n        h(v16);\n    } else {\n        h(v16);\n    }\n}\n";
        let p = plan(t, &protos(&["a", "p"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, r13: u32, p: u32) -> () {\n    if c {\n        let v16: u32 = k(g, p);\n        h(v16);\n    } else {\n        h(p);\n    }\n}\n"
        );
    }

    #[test]
    fn a_let_copy_and_no_later_use() {
        let t = "pub fn f(g: &mut Game, mut r13: u32, r2: u32) -> u32 {\n    let left: u32 = r2;\n    return left;\n}\n";
        let p = plan(t, &protos(&["a", "b", "left"]));
        assert_eq!(
            apply(t, &p, true),
            "pub fn f(g: &mut Game, mut r13: u32, left: u32) -> u32 {\n    return left;\n}\n"
        );
    }

    #[test]
    fn an_entry_head_changes_alike() {
        let full = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let (mut r4, mut task) = (0u32, 0u32);\n    task = r0;\n    task = task + 1;\n    return task;\n}\n";
        let p = plan(full, &protos(&["task"]));
        let e = "pub fn f(g: &mut Game, mut r13: u32, mut r0: u32) -> u32 {\n    let (mut r4, mut task) = (0u32, 0u32);\n";
        let out = apply(full, &p, true);
        assert!(out.starts_with(&apply(e, &p, false)), "{out}");
        assert!(out.starts_with("pub fn f(g: &mut Game, mut r13: u32, mut task: u32) -> u32 {\n    let mut r4 = 0u32;\n"), "{out}");
    }
    #[test]
    fn a_keyword_or_printers_name_stays_the_register() {
        for id in ["type", "self", "match", "r4", "v12", "g", "sp"] {
            assert!(!takes(id), "{id}");
        }
        for id in ["caseId", "battler", "type_", "r"] {
            assert!(takes(id), "{id}");
        }
    }

    /// What the text costs in casts once the signed pass has run.
    fn signed_casts(t: &str) -> usize {
        let s = super::super::signed::sign_in(t, None).map_or(t.to_string(), |s| s.0);
        super::super::casts::count(&s)
    }

    #[test]
    fn a_signed_parameter_compared_signed_stays_a_local() {
        // first_long's `n` (C's s32): as a local the signed pass declares
        // it `i32` for a cast at its copy; as a `u32` parameter each of its
        // two compares keeps its cast.
        let t = "pub fn f(g: &mut Game, _: u32, r0: u32, min: u32) -> u32 {\n    let (mut n, mut i) = (0u32, 0u32);\n    let v18: u32 = r0;\n    n = v18;\n    i = 0x0u32;\n    let v37: bool = (v18 as i32) <= 0;\n    loop {\n        i = i.wrapping_add(1);\n        if (i as i32) >= (n as i32) {\n            break;\n        }\n    }\n    return i;\n}\n";
        let ps = protos(&["n", "min"]);
        let p = plan(t, &ps);
        assert_eq!(p.len(), 1);
        assert!(signed_casts(&apply(t, &p, true)) > signed_casts(t));
        assert!(keep_signs(t, p.clone(), &[true; 4], signed_casts).is_empty());
        // Unsigned in C: folded, the alias's read too.
        let p = keep_signs(t, p, &[false; 4], signed_casts);
        assert_eq!(p.len(), 1);
        assert!(
            apply(t, &p, true).starts_with("pub fn f(g: &mut Game, _: u32, n: u32, min: u32) -> u32 {\n    let mut i = 0u32;\n    i = 0x0u32;\n    let v37: bool = (n as i32) <= 0;\n"),
        );
        // Signed but compared unsigned or not at all: folded.
        let t = "pub fn f(g: &mut Game, _: u32, r0: u32) -> () {\n    let mut n = 0u32;\n    n = r0;\n    h(g, n);\n}\n";
        let p = plan(t, &protos(&["n"]));
        assert_eq!(keep_signs(t, p, &[true; 4], signed_casts).len(), 1);
    }

    #[test]
    fn a_binding_of_the_name_in_a_block_is_not_captured() {
        // `r0` inside the `if` is the entry value; `task` there is the
        // block's own, so r0 can't read as `task`.
        let t = "pub fn f(g: &mut Game, r13: u32, r0: u32) -> () {\n    let mut task = 0u32;\n    task = r0;\n    if c {\n        let task: u32 = k(g);\n        h(task, r0);\n    }\n    h(task);\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        // Nor a `let` of the register in a block: past it r0 is another.
        let t = "pub fn f(g: &mut Game, r13: u32, r0: u32) -> () {\n    let mut task = 0u32;\n    task = r0;\n    if c {\n        let r0: u32 = k(g);\n        h(task, r0);\n    }\n    h(r0);\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
    }

    #[test]
    fn a_register_reused_on_one_path_keeps_its_name() {
        // Written in both arms: neither write runs before every later line,
        // so the read past the `if` can't be told the entry value or a new.
        let t = "pub fn f(g: &mut Game, r13: u32, mut r0: u32) -> u32 {\n    let mut task = 0u32;\n    task = r0;\n    if c {\n        r0 = 1;\n    } else {\n        r0 = 2;\n    }\n    return r0 + task;\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        // The name written in a loop that reads the register before it: the
        // read's next turn would be the loop's value, not the entry's.
        let t = "pub fn f(g: &mut Game, r13: u32, r0: u32) -> u32 {\n    let mut task = 0u32;\n    task = r0;\n    loop {\n        h(r0);\n        task = k(g);\n    }\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
        // The register written in a labelled block past a `break` out of it:
        // the line after the block may see either value.
        let t = "pub fn f(g: &mut Game, r13: u32, mut r0: u32) -> u32 {\n    let mut task = 0u32;\n    task = r0;\n    'b1: {\n        if c {\n            break 'b1;\n        }\n        r0 = k(g);\n    }\n    return r0 + task;\n}\n";
        assert!(plan(t, &protos(&["task"])).is_empty());
    }
}
