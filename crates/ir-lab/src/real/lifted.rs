//! What today's lift says about each function: its name, its parameters'
//! registers, its result, its waits, and what in its body the new style
//! has no form for.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sp {
    Unused,
    Still,
    Moved,
}

#[derive(Clone, Debug)]
pub struct Old {
    pub key: u32,
    pub name: String,
    /// `src/<file>`, and where its body is in it.
    pub file: String,
    pub at: std::ops::Range<usize>,
    /// The C file the lift says it is from.
    pub source: String,
    /// Each parameter after `g` and sp: its argument index in the ABI
    /// (r0 to r3, then the stack's words), and its type.
    pub params: Vec<(usize, String)>,
    pub ret: String,
    pub stops: bool,
    /// The guest addresses of its waits.
    pub spins: Vec<u32>,
    /// Why it can't be replaced.
    pub bar: Option<&'static str>,
    /// It passes its own sp on: 0, moved: its frame, or it has no use for one.
    pub sp: Sp,
    /// The type its sp has: a number, or a pointer to its frame.
    pub sp_ty: String,
    /// Its body is `x_<key>`, from every register.
    pub regs: bool,
    /// Its result, or what else it leaves in registers, is read by a caller.
    pub read: bool,
}

/// The end of the item that starts at `i`: past its `}` line.
fn end(t: &str, i: usize) -> usize {
    let line = t[i..].find('\n').map_or(t.len(), |n| i + n + 1);
    if t[i..line].trim_end().ends_with('}') {
        return line;
    }
    t[i..].find("\n}\n").map_or(t.len(), |n| i + n + 3)
}

fn split(s: &str) -> Vec<&str> {
    let (mut d, mut from, mut v) = (0, 0, vec![]);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '<' | '[' | '{' => d += 1,
            ')' | '>' | ']' | '}' => d -= 1,
            ',' if d == 0 => {
                v.push(s[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    let l = s[from..].trim();
    if !l.is_empty() {
        v.push(l);
    }
    v
}

fn close(s: &str) -> usize {
    let mut d = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => d += 1,
            ')' => {
                d -= 1;
                if d == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    s.len()
}

/// The register an adapter's argument comes from.
fn reg(e: &str) -> Option<usize> {
    if let Some(i) = e.find("s.r[") {
        return e[i + 4..].split(']').next()?.parse().ok();
    }
    let i = e.find("stk")?;
    let n: usize = e[i + 3..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()?;
    Some(4 + n / 4)
}

/// What a body calls that the new style has no form for.
const BARS: [(&str, &str); 14] = [
    ("catch_restore", "catches an unwinding"),
    ("restored", "catches an unwinding"),
    ("restore", "restores a saved context"),
    ("resume", "resumes a saved context"),
    ("resumed", "resumes a saved context"),
    ("msr_cpsr", "changes the CPU's mode"),
    ("msr_cpsr_c", "changes the CPU's mode"),
    ("mrs_cpsr", "reads the CPU's mode"),
    ("task_resume", "switches tasks"),
    ("task_yield", "switches tasks"),
    ("task_exit", "switches tasks"),
    ("intr_wait", "waits for an interrupt"),
    ("soft_reset", "resets"),
    ("register_ram_reset", "resets"),
];
const TOUCHES: [(&str, &str); 3] = [
    ("g.gave", "gives registers back"),
    ("g.lr", "reads its return address"),
    ("g.cpsr", "touches the CPU's mode"),
];

/// Whether `body` calls `f`.
fn calls(body: &str, f: &str) -> bool {
    body.match_indices(f).any(|(i, _)| {
        body[i + f.len()..].starts_with('(')
            && !body[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.')
    })
}

/// `args`: C's names for a function's parameters.
pub fn read(
    dir: &Path,
    find: &dyn Fn(&str) -> Option<u32>,
    args: &dyn Fn(u32) -> Vec<String>,
) -> (BTreeMap<u32, Old>, BTreeMap<String, String>) {
    let mut files = BTreeMap::new();
    for e in std::fs::read_dir(dir.join("src")).unwrap() {
        let p = e.unwrap().path();
        let n = p.file_name().unwrap().to_str().unwrap().to_string();
        if n.ends_with(".rs") {
            files.insert(n, std::fs::read_to_string(p).unwrap());
        }
    }
    let mut keys: BTreeMap<String, (u32, Vec<String>)> = BTreeMap::new();
    let mut heads = vec![];
    for (n, t) in &files {
        if n == "fns.rs" || n == "main.rs" {
            continue;
        }
        let source = t
            .strip_prefix("// From the decomp's ")
            .map(|s| {
                let s = s.lines().next().unwrap();
                s.split(" (part")
                    .next()
                    .unwrap()
                    .trim_end_matches('.')
                    .to_string()
            })
            .unwrap_or_default();
        let mut i = 0;
        while let Some(j) = t[i..].find("pub fn ").map(|j| i + j) {
            i = j + 7;
            if j > 0 && t.as_bytes()[j - 1] != b'\n' {
                continue;
            }
            let line = t[j..].lines().next().unwrap();
            let name = line[7..].split('(').next().unwrap();
            if name.starts_with("a_") {
                continue;
            }
            if let Some(k) = name.strip_prefix("x_")
                && let Ok(k) = u32::from_str_radix(k, 16)
            {
                // `{ let stk0 = …; NAME(g, s.r[13], …) }`
                if let Some(b) = line.split_once(" { ").map(|x| x.1.trim_end_matches(" }"))
                    && line.ends_with(" }")
                {
                    let c = b.rsplit("; ").next().unwrap();
                    if let Some((f, a)) = c.split_once('(')
                        && f.chars().all(|c| c.is_alphanumeric() || c == '_')
                    {
                        let a = &a[..a.rfind(')').unwrap_or(a.len())];
                        keys.insert(
                            f.to_string(),
                            (k, split(a).into_iter().skip(2).map(String::from).collect()),
                        );
                    }
                }
                continue;
            }
            heads.push((
                n.clone(),
                source.clone(),
                name.to_string(),
                j,
                line.to_string(),
            ));
        }
    }
    let mut out = BTreeMap::new();
    for (file, source, name, j, line) in heads {
        let t = &files[&file];
        let open = line.find('(').unwrap();
        let shut = open + close(&line[open..]);
        let ps = split(&line[open + 1..shut]);
        if ps.first() != Some(&"g: &mut Game") {
            continue;
        }
        let ret = line[shut + 1..]
            .trim_start()
            .strip_prefix("->")
            .and_then(|r| r.split(" {").next())
            .unwrap_or("()")
            .trim();
        let (stops, ret) = match ret.strip_prefix("Result<") {
            Some(r) => (true, r.trim_end_matches(", Exit>").to_string()),
            None => (false, ret.to_string()),
        };
        let at = j..end(t, j);
        let body = &t[at.clone()][line.len()..];
        let sp = if ps.get(1).is_none_or(|p| p.starts_with("_:")) {
            Sp::Unused
        } else if body.contains("r13 =") {
            Sp::Moved
        } else {
            Sp::Still
        };
        let mut bar = None;
        let mut regs_form = false;
        // A form of `x_`, which has the body.
        let mut own = keys.get(&name).cloned();
        if own.is_none()
            && let Some(i) = line.find("{ x_")
            && let Some(k) = line.get(i + 4..i + 12)
            && let Ok(k) = u32::from_str_radix(k, 16)
        {
            let regs = (0..ps.len().saturating_sub(2))
                .map(|i| format!("s.r[{i}]"))
                .collect();
            own = Some((k, regs));
            regs_form = true;
        }
        // It takes a saved register too, which C gives no meaning.
        if own.is_none()
            && line.contains(" from its caller, and this call")
            && let Some(i) = line.find("panic!(\"0x")
            && let Ok(k) = u32::from_str_radix(&line[i + 10..i + 18], 16)
        {
            own = Some((k, vec![]));
            regs_form = true;
        }
        // Its body is the form that takes every register.
        let (at, body) = match regs_form {
            true => {
                let j = t
                    .find(&format!("\npub fn x_{:08x}(", own.as_ref().unwrap().0))
                    .unwrap()
                    + 1;
                let l = t[j..].find('\n').unwrap();
                (j..end(t, j), &t[j..end(t, j)][l..])
            }
            false => (at, body),
        };
        let hex = |s: &str| u32::from_str_radix(s.strip_prefix("f_")?, 16).ok();
        let Some(key) = own
            .as_ref()
            .map(|o| o.0)
            .or_else(|| find(&name))
            .or_else(|| hex(&name))
        else {
            continue;
        };
        let mut params = vec![];
        for (i, p) in ps.iter().skip(2).enumerate() {
            let (n, ty) = p.split_once(": ").unwrap();
            // Not shaped: every argument register at once.
            if ty == "[u32; 4]" {
                params.push((0, ty.to_string()));
                continue;
            }
            let n = n.trim_start_matches("mut ");
            let r = own.as_ref().and_then(|o| reg(o.1.get(i)?)).or_else(|| {
                match n.strip_prefix("sa") {
                    Some(k) => k.parse::<usize>().ok().map(|k| 4 + k / 4),
                    None => n.strip_prefix('r').and_then(|r| r.parse().ok()),
                }
            });
            // By its name in C, or its place among the rest.
            let r = r.or_else(|| {
                let c = args(key);
                match c.iter().position(|c| c == n) {
                    Some(j) => (j == i).then_some(j),
                    None => (i < c.len().min(4)).then_some(i),
                }
            });
            match r {
                Some(r) => params.push((r, ty.to_string())),
                None => {
                    bar = bar.or(Some("a parameter in no known register"));
                    params.push((usize::MAX, format!("{n}: {ty}")));
                }
            }
        }
        if ty_unknown(&params, &ret) {
            bar = bar.or(Some("a parameter or result of a kind of its own"));
        }
        for (w, why) in BARS {
            if calls(body, w) {
                bar = bar.or(Some(why));
            }
        }
        for (w, why) in TOUCHES {
            if body.contains(w) {
                bar = bar.or(Some(why));
            }
        }
        let mut spins = vec![];
        for (i, _) in body.match_indices("hw::") {
            let s = &body[i + 4..];
            match s.strip_prefix("spin_at(g, 0x") {
                Some(s) => {
                    let h: String = s.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                    spins.push(u32::from_str_radix(&h, 16).unwrap());
                }
                None => bar = bar.or(Some("calls the runtime itself")),
            }
        }
        out.insert(
            key,
            Old {
                key,
                name,
                file,
                at,
                source,
                params,
                ret,
                stops,
                spins,
                bar,
                sp: if regs_form { Sp::Moved } else { sp },
                regs: regs_form,
                sp_ty: ps
                    .get(1)
                    .and_then(|p| p.split_once(": "))
                    .map_or("u32", |p| p.1)
                    .to_string(),
                read: false,
            },
        );
    }
    // Whose results are read: an assignment, a condition, an argument.
    let names: BTreeMap<&str, u32> = out.iter().map(|(k, o)| (o.name.as_str(), *k)).collect();
    let mut used = BTreeSet::new();
    for t in files.values() {
        for l in t.lines() {
            if l.starts_with("pub fn ") {
                continue;
            }
            let s = l.trim_start();
            for (i, _) in s.match_indices("(g, ") {
                let n = s[..i]
                    .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .next()
                    .unwrap();
                if n.len() < i
                    && let Some(k) = names.get(n)
                {
                    used.insert(*k);
                }
            }
        }
    }
    for k in used {
        out.get_mut(&k).unwrap().read = true;
    }
    (out, files)
}

fn ty_unknown(ps: &[(usize, String)], ret: &str) -> bool {
    let ok = |t: &str| {
        matches!(t, "u32" | "[u32; 4]") || t.starts_with("Ref<") || t.starts_with("Lent<")
    };
    ps.iter().any(|p| !ok(&p.1) && p.0 != usize::MAX)
        || !(ret == "()"
            || ret == "u32"
            || ret == "[u32; 4]"
            || ret.starts_with("Ref<")
            || ret.starts_with("(u32"))
}
