//! The facts file: what people and agents say about a game, as TOML keyed
//! by address, one fact a line. `docs/facts-file.md` is its reference; the
//! tests here hold the two together.

use super::{By, Facts, Func, Spot, Thing, Type};
use codegen::names::SourceMap;
use codegen::types::Ty;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use toml::{Table, Value};

/// What a fact says when the code doesn't show the answer.
pub const NOT_KNOWN: &str = "not known";

pub fn number(s: &str) -> Option<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

/// One fact, as written.
#[derive(Clone, Debug, PartialEq)]
struct Fact {
    is: Value,
    by: By,
    sure: Option<u8>,
    why: String,
    /// Where it is, for messages.
    at: String,
}

#[derive(Clone, Debug, Default)]
struct Struct {
    union: bool,
    size: Option<Fact>,
    fields: BTreeMap<Place, Fact>,
}

/// A field: its offset and, for a bitfield, its lowest bit and width.
type Place = (u32, Option<(u32, u32)>);

/// Facts files, read and laid together, before they meet the game's names.
#[derive(Clone, Debug, Default)]
pub struct Doc {
    /// `struct Actor`, `union Slot`.
    structs: BTreeMap<String, Struct>,
    /// `enum Mode`: its integer's type.
    enums: BTreeMap<String, Option<Fact>>,
    values: BTreeMap<(String, u32), ()>,
    types: BTreeMap<Spot, Fact>,
    names: BTreeMap<Thing, Fact>,
    bit_names: BTreeMap<(String, Place), Fact>,
    about: BTreeMap<Thing, Fact>,
    takes: BTreeMap<Func, Fact>,
    passes: BTreeMap<u32, Fact>,
    /// What couldn't be read, or two files say differently. Each names its
    /// place; the rest of the file still counts.
    pub wrong: Vec<String>,
}

fn put<K: Ord>(m: &mut BTreeMap<K, Fact>, k: K, new: Fact, wrong: &mut Vec<String>) {
    match m.get(&k) {
        Some(old) if old.is == new.is || old.by > new.by => {}
        Some(old) if old.by == new.by => wrong.push(format!(
            "{} is {} and {}: two files disagree",
            new.at, old.is, new.is
        )),
        _ => {
            m.insert(k, new);
        }
    }
}

struct Reader<'a> {
    file: String,
    d: &'a mut Doc,
}

impl Reader<'_> {
    fn bad(&mut self, at: &str, say: &str) {
        self.d.wrong.push(format!("{}: {at}: {say}", self.file));
    }

    /// `{ is = .., by = "agents", sure = 80, why = ".." }`.
    fn fact(&mut self, at: &str, v: &Value) -> Option<Fact> {
        let r = self.fact_or(at, v);
        r.map_err(|e| self.bad(at, &e)).ok()
    }
    fn fact_or(&self, at: &str, v: &Value) -> Result<Fact, String> {
        let t = v
            .as_table()
            .ok_or("a fact is { is = .., by = .., sure = .., why = .. }")?;
        if let Some(k) = t
            .keys()
            .find(|k| !["is", "by", "sure", "why"].contains(&k.as_str()))
        {
            return Err(format!("`{k}` is no part of a fact"));
        }
        let is = t.get("is").ok_or("no `is`")?.clone();
        let by = match t.get("by").and_then(Value::as_str) {
            Some("person") => By::Person,
            Some("decompilation") => By::Decompilation,
            Some("agents") => By::Agents,
            Some("guess") => By::Guess,
            _ => {
                return Err(
                    "`by` is \"person\", \"decompilation\", \"agents\" or \"guess\"".into(),
                );
            }
        };
        let sure = match t.get("sure") {
            None => None,
            Some(s) => Some(
                s.as_integer()
                    .filter(|s| (0..=100).contains(s))
                    .ok_or("`sure` is 0 to 100")? as u8,
            ),
        };
        let why = match t.get("why") {
            None => String::new(),
            Some(w) => w.as_str().ok_or("`why` is text")?.to_string(),
        };
        if matches!(by, By::Agents | By::Guess) && (sure.is_none() || why.is_empty()) {
            return Err("an agent says how `sure` and `why`".into());
        }
        Ok(Fact {
            is,
            by,
            sure,
            why,
            at: format!("{}: {at}", self.file),
        })
    }

    fn table<'t>(
        &mut self,
        at: &str,
        v: &'t Value,
    ) -> impl Iterator<Item = (&'t String, &'t Value)> + use<'t> {
        if !v.is_table() {
            self.bad(at, "not a table");
        }
        v.as_table().into_iter().flatten()
    }

    /// `name`, `type` and `about` of something with an address.
    fn thing(&mut self, at: &str, spot: Spot, k: &str, v: &Value) {
        let Some(f) = self.fact(&format!("{at}.{k}"), v) else {
            return;
        };
        let w = &mut self.d.wrong;
        match k {
            "type" => put(&mut self.d.types, spot, f, w),
            "name" => put(&mut self.d.names, Thing::Spot(spot), f, w),
            "about" => put(&mut self.d.about, Thing::Spot(spot), f, w),
            _ => self.bad(at, &format!("no fact is called `{k}`")),
        }
    }

    fn doc(&mut self, t: &Table, sha: &str) {
        let head = t.get("facts").and_then(Value::as_table);
        let text = |k: &str| head.and_then(|h| h.get(k)?.as_str());
        if head.and_then(|h| h.get("format")?.as_integer()) != Some(1) {
            return self.bad("[facts]", "needs `format = 1`");
        }
        if !text("rom_sha1").is_some_and(|s| s.eq_ignore_ascii_case(sha)) {
            return self.bad("[facts]", &format!("`rom_sha1` isn't this ROM's ({sha})"));
        }
        for (k, v) in t.iter().filter(|x| x.0 != "facts") {
            for (key, v) in self.table(k, v) {
                let at = format!("{k}.{key}");
                match k.as_str() {
                    "function" | "global" => match number(key) {
                        None => self.bad(&at, "not an address"),
                        Some(a) if k == "global" => {
                            for (what, v) in self.table(&at, v) {
                                self.thing(&at, Spot::Global(a), what, v);
                            }
                        }
                        Some(a) => self.function(&at, a & !1, v),
                    },
                    "struct" | "union" => self.structure(&at, format!("{k} {key}"), v),
                    "enum" => self.enumeration(&at, format!("enum {key}"), v),
                    _ => self.bad(k, "no such table"),
                }
            }
        }
    }

    fn function(&mut self, at: &str, f: Func, v: &Value) {
        for (k, v) in self.table(at, v) {
            let here = format!("{at}.{k}");
            match k.as_str() {
                "name" | "about" | "module" | "takes" | "returns" => {
                    let Some(x) = self.fact(&here, v) else {
                        continue;
                    };
                    let (d, w) = (&mut *self.d, &mut vec![]);
                    match k.as_str() {
                        "name" => put(&mut d.names, Thing::Func(f), x, w),
                        "about" => put(&mut d.about, Thing::Func(f), x, w),
                        "module" => put(&mut d.names, Thing::Module(f), x, w),
                        "takes" => put(&mut d.takes, f, x, w),
                        _ => put(&mut d.types, Spot::Returns(f), x, w),
                    }
                    d.wrong.append(w);
                }
                "param" | "local" | "stack" | "case" | "call" => {
                    for (key, v) in self.table(&here, v) {
                        let here = format!("{here}.{key}");
                        let spot = match k.as_str() {
                            "local" => key.parse().map(|o| Spot::Local(f, o)),
                            _ => number(key).ok_or("not a number".to_string()).map(|n| {
                                match k.as_str() {
                                    "param" => Spot::Param(f, n as usize),
                                    "stack" => Spot::Stack(f, n),
                                    // By its own keys, below.
                                    _ => Spot::Case(f, n as usize, 0),
                                }
                            }),
                        };
                        let spot = match spot {
                            Ok(s) => s,
                            Err(e) => {
                                self.bad(&here, &e);
                                continue;
                            }
                        };
                        for (what, v) in self.table(&here, v) {
                            let here2 = format!("{here}.{what}");
                            match (k.as_str(), &spot) {
                                ("call", Spot::Case(_, a, _)) => {
                                    if what != "passes" {
                                        self.bad(&here, "a call has only `passes`");
                                    } else if let Some(x) = self.fact(&here2, v) {
                                        let w = &mut self.d.wrong;
                                        put(&mut self.d.passes, *a as u32, x, w);
                                    }
                                }
                                ("case", Spot::Case(_, n, _)) => {
                                    let Some(c) = number(what) else {
                                        self.bad(&here2, "not a number");
                                        continue;
                                    };
                                    for (what, v) in self.table(&here2, v) {
                                        if what != "returns" {
                                            self.bad(&here2, "a case has only `returns`");
                                        } else if let Some(x) = self.fact(&here2, v) {
                                            let w = &mut self.d.wrong;
                                            put(&mut self.d.types, Spot::Case(f, *n, c), x, w);
                                        }
                                    }
                                }
                                _ => self.thing(&here, spot.clone(), what, v),
                            }
                        }
                    }
                }
                _ => self.bad(at, &format!("a function has no `{k}`")),
            }
        }
    }

    fn structure(&mut self, at: &str, name: String, v: &Value) {
        self.d.structs.entry(name.clone()).or_default().union = name.starts_with("union ");
        for (k, v) in self.table(at, v) {
            let here = format!("{at}.{k}");
            match k.as_str() {
                "size" | "name" | "about" => {
                    let Some(x) = self.fact(&here, v) else {
                        continue;
                    };
                    let d = &mut *self.d;
                    match k.as_str() {
                        "size" => {
                            let s = d.structs.get_mut(&name).unwrap();
                            let mut one: BTreeMap<(), Fact> =
                                s.size.take().map(|x| ((), x)).into_iter().collect();
                            put(&mut one, (), x, &mut d.wrong);
                            s.size = one.remove(&());
                        }
                        "name" => put(&mut d.names, Thing::Type(name.clone()), x, &mut d.wrong),
                        _ => put(&mut d.about, Thing::Type(name.clone()), x, &mut d.wrong),
                    }
                }
                "field" => {
                    for (key, v) in self.table(&here, v) {
                        let here = format!("{here}.{key}");
                        let Some(p) = place(key) else {
                            self.bad(&here, "a field is 0x10, or 0x10-3-2: 2 bits from bit 3");
                            continue;
                        };
                        for (what, v) in self.table(&here, v) {
                            if p.1.is_none() && what != "type" {
                                self.thing(&here, Spot::Field(name.clone(), p.0), what, v);
                                continue;
                            }
                            let Some(x) = self.fact(&format!("{here}.{what}"), v) else {
                                continue;
                            };
                            let d = &mut *self.d;
                            match what.as_str() {
                                "type" => {
                                    let s = d.structs.get_mut(&name).unwrap();
                                    put(&mut s.fields, p, x, &mut d.wrong);
                                }
                                "name" => put(&mut d.bit_names, (name.clone(), p), x, &mut d.wrong),
                                _ => self.bad(&here, &format!("a bitfield has no `{what}`")),
                            }
                        }
                    }
                }
                _ => self.bad(at, &format!("a struct has no `{k}`")),
            }
        }
    }

    fn enumeration(&mut self, at: &str, name: String, v: &Value) {
        self.d.enums.entry(name.clone()).or_default();
        for (k, v) in self.table(at, v) {
            let here = format!("{at}.{k}");
            match k.as_str() {
                "type" => {
                    let x = self.fact(&here, v);
                    self.d.enums.insert(name.clone(), x);
                }
                "name" | "about" => {
                    let Some(x) = self.fact(&here, v) else {
                        continue;
                    };
                    let d = &mut *self.d;
                    let m = if k == "name" {
                        &mut d.names
                    } else {
                        &mut d.about
                    };
                    put(m, Thing::Type(name.clone()), x, &mut d.wrong);
                }
                "value" => {
                    for (key, v) in self.table(&here, v) {
                        let here = format!("{here}.{key}");
                        // A negative one as its word: 0xffffffff.
                        let Some(n) = number(key) else {
                            self.bad(&here, "not a number");
                            continue;
                        };
                        for (what, v) in self.table(&here, v) {
                            let Some(x) = self.fact(&format!("{here}.{what}"), v) else {
                                continue;
                            };
                            let d = &mut *self.d;
                            d.values.insert((name.clone(), n), ());
                            let t = Thing::Value(name.clone(), n);
                            match what.as_str() {
                                "name" => put(&mut d.names, t, x, &mut d.wrong),
                                "about" => put(&mut d.about, t, x, &mut d.wrong),
                                _ => self.bad(&here, &format!("a value has no `{what}`")),
                            }
                        }
                    }
                }
                _ => self.bad(at, &format!("an enum has no `{k}`")),
            }
        }
    }
}

/// `0x10`, or `0x10-3-2`: two bits, from bit 3 of what is at 0x10.
fn place(k: &str) -> Option<Place> {
    let p: Vec<u32> = k.split('-').map(number).collect::<Option<_>>()?;
    match p[..] {
        [o] => Some((o, None)),
        [o, lo, n] if n > 0 && lo + n <= 32 => Some((o, Some((lo, n)))),
        _ => None,
    }
}

impl Doc {
    /// Adds a file's text. `file` is what messages call it.
    pub fn add(&mut self, file: &str, text: &str, sha: &str) {
        let mut r = Reader {
            file: file.to_string(),
            d: self,
        };
        match text.parse::<Table>() {
            Ok(t) => r.doc(&t, sha),
            Err(e) => {
                let e = e.to_string();
                r.bad("not TOML", e.trim());
            }
        }
    }

    /// Every `*.toml` of a folder, in order of name. No folder: no facts.
    pub fn folder(dir: &Path, sha: &str) -> std::io::Result<Doc> {
        let mut d = Doc::default();
        if !dir.exists() {
            return Ok(d);
        }
        let mut fs: Vec<_> = std::fs::read_dir(dir)?
            .map(|e| Ok(e?.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        fs.retain(|p| p.extension().is_some_and(|e| e == "toml"));
        fs.sort();
        for p in fs {
            let n = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            d.add(&n, &std::fs::read_to_string(&p)?, sha);
        }
        Ok(d)
    }

    /// The structs and enums as a layer of names file: the layouts live in
    /// one place, `codegen::types`, whoever gave them.
    pub fn layouts(&self, sha: &str) -> String {
        let q = |s: &str| format!("{s:?}");
        let mut s = format!("[map]\nrom_sha1 = \"{sha}\"\nformat = 1\n");
        for (e, t) in &self.enums {
            let size = t
                .as_ref()
                .and_then(|t| int_size(t.is.as_str()?))
                .unwrap_or(4);
            let _ = writeln!(s, "[types.{}]\nkind = \"enum\"\nsize = {size}", q(e));
        }
        for (n, d) in &self.structs {
            let end = d
                .fields
                .iter()
                .map(|((o, _), f)| o + f.is.as_str().and_then(|c| self.size(c, 0)).unwrap_or(4));
            // With no size said, up to the last field known.
            let size = d
                .size
                .as_ref()
                .and_then(|x| u32::try_from(x.is.as_integer()?).ok())
                .or(end.max())
                .unwrap_or(0);
            let kind = if d.union { "union" } else { "struct" };
            let _ = writeln!(
                s,
                "[types.{}]\nkind = \"{kind}\"\nsize = {size}\nfields = [",
                q(n)
            );
            for (p @ (o, bits), f) in &d.fields {
                let c = f.is.as_str().unwrap_or(NOT_KNOWN);
                if c == NOT_KNOWN {
                    continue;
                }
                let name = match bits {
                    None => self.names.get(&Thing::Spot(Spot::Field(n.clone(), *o))),
                    Some(_) => self.bit_names.get(&(n.clone(), *p)),
                };
                let name = name
                    .filter(|x| x.sure.is_none_or(|s| s >= super::SURE))
                    .and_then(|x| x.is.as_str().map(String::from))
                    .unwrap_or_else(|| match bits {
                        None => format!("f{o:x}"),
                        Some((lo, _)) => format!("f{o:x}_{lo}"),
                    });
                let size = self.size(c, 0).unwrap_or(4);
                let bits = bits.map_or(String::new(), |(l, n)| format!(", bits = [{l}, {n}]"));
                let _ = writeln!(
                    s,
                    "  {{ name = {}, off = {o}, size = {size}, type = {}{bits} }},",
                    q(&name),
                    q(c)
                );
            }
            s.push_str("]\n");
        }
        s
    }

    /// A type's size, as far as these files say it.
    fn size(&self, c: &str, depth: u32) -> Option<u32> {
        let c = c.trim();
        if c.contains("(*)") || c.ends_with('*') {
            return Some(4);
        }
        if let Some((e, dims)) = c.split_once('[') {
            let n: Option<Vec<u32>> = dims
                .split(['[', ']'])
                .filter(|d| !d.trim().is_empty())
                .map(|d| number(d.trim()))
                .collect();
            return Some(self.size(e, depth)? * n?.iter().product::<u32>());
        }
        if let Some(n) = int_size(c) {
            return Some(n);
        }
        if let Some(e) = self.enums.get(c) {
            return e
                .as_ref()
                .map_or(Some(4), |f| f.is.as_str().and_then(int_size));
        }
        // A struct that holds itself has no size.
        if depth > 20 {
            return None;
        }
        let s = self.structs.get(c)?;
        if let Some(x) = &s.size
            && let Some(n) = x.is.as_integer()
        {
            return u32::try_from(n).ok();
        }
        let ends = s.fields.iter();
        ends.map(|((o, _), f)| Some(o + self.size(f.is.as_str()?, depth + 1)?))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .max()
    }

    /// Everything said, into the store. `map` already has [`Doc::layouts`].
    pub fn tell(&self, map: &SourceMap, to: &mut Facts) -> Vec<String> {
        let mut wrong = self.wrong.clone();
        let typed = |f: &Fact, wrong: &mut Vec<String>| -> Option<Option<Type>> {
            let r = match f.is.as_str() {
                Some(NOT_KNOWN) => Ok(None),
                Some(c) => read_type(map, c).map(Some),
                None => Err("a type is text".into()),
            };
            r.map_err(|e| wrong.push(format!("{}: {e}", f.at))).ok()
        };
        for (s, f) in &self.types {
            if let Some(t) = typed(f, &mut wrong) {
                if let Spot::Stack(..) = s
                    && t.as_ref().is_some_and(|t| t.ty.is_none())
                {
                    wrong.push(format!("{}: a stack object's type has a size", f.at));
                    continue;
                }
                to.say(s.clone(), t, f.by, &f.why);
            }
        }
        for (n, d) in &self.structs {
            if self.size(n, 0).is_none() && (d.size.is_none() && !d.fields.is_empty()) {
                wrong.push(format!("{n}: a field has no size, or it holds itself"));
            }
            for ((o, bits), f) in &d.fields {
                if let Some(t) = typed(f, &mut wrong)
                    && bits.is_none()
                {
                    to.say(Spot::Field(n.clone(), *o), t, f.by, &f.why);
                }
            }
        }
        for (t, f) in &self.names {
            match f.is.as_str() {
                // Looked at, and no name found: nothing to print.
                Some("unknown") => {}
                Some(n) if ident(n) => {
                    to.call(t.clone(), n, f.by, f.sure.unwrap_or(100));
                }
                // A module is a file's name.
                Some(n) if matches!(t, Thing::Module(_)) => {
                    to.call(t.clone(), n, f.by, f.sure.unwrap_or(100));
                }
                _ => wrong.push(format!("{}: {} is no name for Rust", f.at, f.is)),
            }
        }
        for (t, f) in &self.about {
            match f.is.as_str() {
                Some(s) => {
                    to.about.insert(t.clone(), s.to_string());
                }
                None => wrong.push(format!("{}: a remark is text", f.at)),
            }
        }
        let mut count = |f: &Fact, to: &mut BTreeMap<u32, (usize, By)>, k: u32| match f
            .is
            .as_integer()
            .and_then(|n| usize::try_from(n).ok())
        {
            Some(n) if n <= 16 => {
                to.insert(k, (n, f.by));
            }
            _ => wrong.push(format!("{}: a count of arguments", f.at)),
        };
        for (k, f) in &self.takes {
            count(f, &mut to.takes, *k);
        }
        for (k, f) in &self.passes {
            count(f, &mut to.passes, *k);
        }
        wrong
    }
}

/// Whether Rust takes `n` as a name as it is.
fn ident(n: &str) -> bool {
    n.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
        && n.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
        && n.chars().any(|c| c != '_')
}

fn int_size(c: &str) -> Option<u32> {
    Some(match c {
        "u8" | "s8" | "bool8" | "char" => 1,
        "u16" | "s16" | "bool16" => 2,
        "u32" | "s32" | "bool32" | "int" => 4,
        _ => return None,
    })
}

/// A C type as it is written, without a declarator's name: `u8`, `struct
/// Actor *`, `s16[4]`, `struct Actor (*)[8]`, `void (*)(u8)`, `void`.
pub fn read_type(map: &SourceMap, c: &str) -> Result<Type, String> {
    let text: Vec<&str> = c
        .split_whitespace()
        .filter(|w| !matches!(*w, "const" | "volatile" | "static" | "extern"))
        .collect();
    let c = text.join(" ").replace("*const", "*");
    let types = &map.typed;
    let said = |ty| Type { c: c.clone(), ty };
    if c.is_empty() {
        return Err("no type".into());
    }
    if c == "void" || c.starts_with("void *") {
        return Ok(said(None));
    }
    if let Some((e, n)) = c.split_once("(*)[") {
        let n = n.strip_suffix(']').and_then(|n| number(n.trim()));
        let (Some(e), Some(n)) = (types.of_c(e.trim()), n) else {
            return Err(format!("{c}: can't read this pointer to an array"));
        };
        return Ok(said(Some(Ty::Ptr(Box::new(Ty::Array(Box::new(e), n))))));
    }
    if c.contains("(*)(") {
        return Ok(said(Some(Ty::U32)));
    }
    // The type under the stars and brackets must be one somebody laid out,
    // or a pointer to it is only an address.
    let base = c.split(['*', '[']).next().unwrap_or("").trim();
    if types.of_c(base).is_none() {
        let tagged = ["struct ", "union ", "enum "]
            .iter()
            .any(|t| base.starts_with(t));
        if c.contains('*') && !c.contains('[') && (tagged || map.types.contains_key(base)) {
            return Ok(said(None));
        }
        return Err(format!("{c}: nobody says what `{base}` is"));
    }
    match types.of_c(&c) {
        Some(ty) => Ok(said(Some(ty))),
        None => Err(format!("{c}: can't read this type")),
    }
}

#[cfg(test)]
mod tests;
