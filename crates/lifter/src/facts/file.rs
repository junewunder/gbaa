//! The facts file: what people and agents say about a game, as TOML keyed
//! by address, one fact a line. `docs/facts-file.md` is its reference; the
//! tests here hold the two together.
//!
//! Nothing is dropped in silence: every key of a file is a fact that
//! reaches the store, or is in [`Doc::wrong`] with its place.

use super::{By, Facts, Func, SURE, Said, Spot, Thing, Type};
use codegen::names::{Field, SourceMap, TypeDef};
use codegen::types::Ty;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write};
use std::path::Path;
use toml::{Table, Value};

/// What a type's fact says when the code doesn't show the answer, and what
/// a name's does.
pub const NOT_KNOWN: &str = "not known";
pub const UNKNOWN: &str = "unknown";

/// `0x1f` or `31`. Not `010`: a forgotten `x` more than a number.
pub fn number(s: &str) -> Option<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None if s.len() > 1 && s.starts_with('0') => None,
        None => s.parse().ok(),
    }
}

/// What a fact is about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Type(Spot),
    Name(Thing),
    About(Thing),
    Takes(Func),
    Passes(u32),
    Size(String),
}

/// One fact, as written.
#[derive(Clone, Debug, PartialEq)]
struct Fact {
    is: Value,
    by: By,
    sure: u8,
    why: String,
    /// Its file and place there, for messages.
    at: String,
}

impl Fact {
    fn said<T>(&self, is: Option<T>) -> Said<T> {
        Said {
            is,
            by: self.by,
            sure: self.sure,
            why: self.why.clone(),
        }
    }
    fn text(&self) -> Result<&str, String> {
        self.is.as_str().ok_or("needs text".into())
    }
    fn count(&self, most: i64) -> Result<u32, String> {
        let n = self.is.as_integer().filter(|n| (0..=most).contains(n));
        n.map(|n| n as u32)
            .ok_or(format!("{} is no number from 0 to {most}", self.is))
    }
}

/// Facts files, read and laid together, before they meet the game's names.
#[derive(Clone, Debug, Default)]
pub struct Doc {
    /// What each thing is said to be, the most trusted first.
    all: BTreeMap<Key, Vec<Fact>>,
    /// What couldn't be read, or two files say differently, each with its
    /// place. The rest still counts.
    pub wrong: Vec<String>,
}

/// Nothing in a game is bigger than its cartridge.
const MOST: i64 = 0x0200_0000;

fn address(s: &str) -> Result<u32, String> {
    number(s)
        .filter(|a| (0x0200_0000..0x0a00_0000).contains(a))
        .ok_or(format!("{s} is no address (0x08001234)"))
}

fn count(s: &str) -> Result<u32, String> {
    number(s).ok_or(format!("{s} is no number"))
}

/// A field's place: `0x10`, or `0x10-3-2`, 2 bits from bit 3.
fn place(s: &str, of: &str) -> Result<Spot, String> {
    let p: Option<Vec<u32>> = s.split('-').map(number).collect();
    let of = of.to_string();
    match p.as_deref() {
        Some(&[o]) if i64::from(o) < MOST => Ok(Spot::Field(of, o)),
        Some(&[o, lo, n]) if i64::from(o) < MOST && lo < 32 && (1..=32 - lo).contains(&n) => {
            Ok(Spot::Bits(of, o, lo, n))
        }
        _ => Err(format!(
            "{s}: a field is 0x10, or 0x10-3-2: 2 bits from bit 3"
        )),
    }
}

/// What the fact at this path of a file is about.
fn key(path: &[&str]) -> Result<Key, String> {
    if let ["struct" | "union" | "enum", s, ..] = *path
        && !ident(s)
    {
        return Err(format!("{s:?} is no name for a type"));
    }
    if let ["union", _, "member", m, ..] = *path
        && !ident(m)
    {
        return Err(format!("{m:?} is no name for a member"));
    }
    // `name`, `type` and `about` of something with a type.
    let typed = |what: &str, s: Spot| match what {
        "type" => Ok(Key::Type(s)),
        "name" => Ok(Key::Name(Thing::Spot(s))),
        "about" => Ok(Key::About(Thing::Spot(s))),
        _ => Err(format!("no fact is called `{what}`")),
    };
    let func = |a: &str| Ok::<u32, String>(address(a)? & !1);
    Ok(match *path {
        ["function", a, "name"] => Key::Name(Thing::Func(func(a)?)),
        ["function", a, "about"] => Key::About(Thing::Func(func(a)?)),
        ["function", a, "module"] => Key::Name(Thing::Module(func(a)?)),
        ["function", a, "takes"] => Key::Takes(func(a)?),
        ["function", a, "returns"] => Key::Type(Spot::Returns(func(a)?)),
        ["function", a, "param", n, w] => typed(w, Spot::Param(func(a)?, count(n)? as usize))?,
        ["function", a, "local", o, w] => typed(w, Spot::Local(func(a)?, o.parse()?))?,
        ["function", a, "stack", o, w] => typed(w, Spot::Stack(func(a)?, count(o)?))?,
        ["function", a, "call", c, "passes"] => {
            func(a)?;
            Key::Passes(address(c)? & !1)
        }
        ["function", a, "case", n, c, "returns"] => {
            Key::Type(Spot::Case(func(a)?, count(n)? as usize, count(c)?))
        }
        ["global", a, w] => typed(w, Spot::Global(address(a)?))?,
        ["struct" | "union", s, "size"] => Key::Size(format!("{} {s}", path[0])),
        ["struct" | "union" | "enum", s, "name"] => {
            Key::Name(Thing::Type(format!("{} {s}", path[0])))
        }
        ["struct" | "union" | "enum", s, "about"] => {
            Key::About(Thing::Type(format!("{} {s}", path[0])))
        }
        ["struct", s, "field", o, w] => typed(w, place(o, &format!("struct {s}"))?)?,
        ["union", s, "member", m, w @ ("type" | "about")] => {
            typed(w, Spot::Member(format!("union {s}"), m.into()))?
        }
        ["enum", s, "type"] => Key::Type(Spot::Enum(format!("enum {s}"))),
        // A negative one as its word: 0xffffffff.
        ["enum", s, "value", n, w @ ("name" | "about")] => {
            let t = Thing::Value(format!("enum {s}"), count(n)?);
            if w == "name" {
                Key::Name(t)
            } else {
                Key::About(t)
            }
        }
        _ => return Err("no such fact".into()),
    })
}

/// `{ is = .., by = "agents", sure = 80, why = ".." }`.
fn fact(t: &Table, at: String) -> Result<Fact, String> {
    let known = ["is", "by", "sure", "why"];
    if let Some(k) = t.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(format!("`{k}` is no part of a fact"));
    }
    let is = t.get("is").ok_or("no `is`")?.clone();
    let by = match t.get("by").and_then(Value::as_str) {
        Some("person") => By::Person,
        Some("decompilation") => By::Decompilation,
        Some("agents") => By::Agents,
        Some("guess") => By::Guess,
        _ => {
            return Err("`by` is \"person\", \"decompilation\", \"agents\" or \"guess\"".into());
        }
    };
    let sure = match t.get("sure") {
        None => None,
        Some(s) => {
            let s = s.as_integer().filter(|s| (0..=100).contains(s));
            Some(s.ok_or("`sure` is 0 to 100")? as u8)
        }
    };
    let why = match t.get("why") {
        None => String::new(),
        Some(w) => w.as_str().ok_or("`why` is text")?.to_string(),
    };
    if matches!(by, By::Agents | By::Guess) && (sure.is_none() || why.is_empty()) {
        return Err("an agent says how `sure` and `why`".into());
    }
    let sure = sure.unwrap_or(100);
    Ok(Fact {
        is,
        by,
        sure,
        why,
        at,
    })
}

impl Doc {
    /// Adds a file's text. `file` is what messages call it.
    pub fn add(&mut self, file: &str, text: &str, sha: &str) {
        let t = match text.parse::<Table>() {
            Ok(t) => t,
            Err(e) => {
                let e = format!(
                    "{file}: not TOML, none of it counts: {}",
                    e.to_string().trim()
                );
                return self.wrong.push(e);
            }
        };
        let head = t.get("facts").and_then(Value::as_table);
        if head.and_then(|h| h.get("format")?.as_integer()) != Some(1) {
            return (self.wrong).push(format!("{file}: [facts] needs `format = 1`"));
        }
        let rom = head.and_then(|h| h.get("rom_sha1")?.as_str());
        if !rom.is_some_and(|s| s.eq_ignore_ascii_case(sha)) {
            return (self.wrong).push(format!("{file}: `rom_sha1` isn't this ROM's ({sha})"));
        }
        for (k, v) in t.iter().filter(|x| x.0 != "facts") {
            if !["function", "global", "struct", "union", "enum"].contains(&k.as_str()) {
                self.wrong.push(format!("{file}: [{k}]: no such table"));
                continue;
            }
            self.walk(file, &mut vec![k], v);
        }
    }

    fn walk<'t>(&mut self, file: &str, path: &mut Vec<&'t str>, v: &'t Value) {
        let at = format!("{file}: {}", path.join("."));
        let t = match v.as_table() {
            Some(t) => t,
            None => {
                let say = "a fact is { is = .., by = .., sure = .., why = .. }";
                return self.wrong.push(format!("{at}: {say}"));
            }
        };
        // A fact, or what somebody meant to be one.
        let part = |k: &String| ["is", "by", "sure", "why"].contains(&k.as_str());
        if t.iter().any(|(k, v)| part(k) && !v.is_table()) {
            match key(path).and_then(|k| Ok((k, fact(t, at.clone())?))) {
                Err(e) => self.wrong.push(format!("{at}: {e}")),
                Ok((k, f)) => {
                    let fs = self.all.entry(k).or_default();
                    let i = fs.partition_point(|x| (x.by, x.sure) >= (f.by, f.sure));
                    fs.insert(i, f);
                }
            }
            return;
        }
        if t.is_empty() && path.len() > 2 {
            self.wrong.push(format!("{at}: nothing is said"));
        }
        for (k, v) in t {
            path.push(k);
            self.walk(file, path, v);
            path.pop();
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
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            d.add(&n, &std::fs::read_to_string(&p)?, sha);
        }
        Ok(d)
    }

    /// Takes out the facts that `bad` finds fault with, and says so.
    fn check(&mut self, bad: impl Fn(&Key, &Fact) -> Result<(), String>) {
        let wrong = &mut self.wrong;
        for (k, fs) in &mut self.all {
            fs.retain(|f| match bad(k, f) {
                Ok(()) => true,
                Err(e) => {
                    wrong.push(format!("{}: {e}", f.at));
                    false
                }
            });
        }
        self.all.retain(|_, fs| !fs.is_empty());
    }

    /// Two who are trusted alike and say different things, where nobody
    /// trusted more settles it.
    fn disagreements(&mut self) {
        for fs in self.all.values() {
            let other = fs.iter().find(|f| f.by == fs[0].by && f.is != fs[0].is);
            if let Some(o) = other {
                let (a, b) = (&fs[0], o);
                self.wrong.push(format!(
                    "{}: {}, but {}: {}: {} disagree",
                    a.at, a.is, b.at, b.is, a.by
                ));
            }
        }
    }

    /// Puts everything said into the store, and the layouts of structs and
    /// enums into the map: they live in one place, `codegen::types`,
    /// whoever gave them. `decomp` is what the names files alone say, in
    /// `names`.
    pub fn meet(
        mut self,
        sha: &str,
        names: &[&str],
        decomp: SourceMap,
        to: &mut Facts,
    ) -> Result<(SourceMap, Vec<String>), String> {
        if self.all.is_empty() {
            return Ok((decomp, self.wrong));
        }
        self.check(|k, f| match k {
            Key::Name(Thing::Module(_)) | Key::About(_) => f.text().map(|_| ()),
            Key::Name(_) => match f.text()? {
                n if stands_for_an_address(n) => Err(format!("{n} is what has no name")),
                n if n == UNKNOWN || ident(n) => Ok(()),
                n => Err(format!("{n:?} is no name for Rust")),
            },
            Key::Takes(_) | Key::Passes(_) => f.count(16).map(|_| ()),
            Key::Size(_) => match f.count(MOST)? {
                0 => Err("a size of 0".into()),
                _ => Ok(()),
            },
            Key::Type(Spot::Enum(_)) => match f.text()? {
                "u8" | "u16" | "u32" => Ok(()),
                c => Err(format!("an enum is read as u8, u16 or u32, not {c}")),
            },
            Key::Type(s) => match plain(f.text()?).as_str() {
                "void" if !matches!(s, Spot::Returns(_) | Spot::Case(..)) => {
                    Err("nothing but a result is void".into())
                }
                _ => Ok(()),
            },
        });
        // One spelling, so that two who agree are seen to.
        for (k, fs) in &mut self.all {
            if matches!(k, Key::Type(_)) {
                for f in fs {
                    f.is = Value::String(plain(f.is.as_str().unwrap_or_default()));
                }
            }
        }
        let mut l = Layouts::new(&self, &decomp);
        let (text, wrong) = l.text(sha);
        let bad = l.bad;
        self.wrong.extend(wrong);
        self.all.retain(|k, _| !bad.contains(k));
        let texts: Vec<&str> = names.iter().copied().chain([text.as_str()]).collect();
        let map = SourceMap::from_texts(sha, &texts)?;
        self.check(|k, f| match k {
            Key::Type(_) if f.is.as_str() != Some(NOT_KNOWN) => {
                read_type(&map, f.text()?).map(|_| ())
            }
            _ => Ok(()),
        });
        self.disagreements();
        for (k, fs) in &self.all {
            for f in fs {
                let text = || f.is.as_str().unwrap_or_default();
                let n = || f.is.as_integer().unwrap_or_default();
                let name = || match text() {
                    UNKNOWN => None,
                    n => Some(n.to_string()),
                };
                match k {
                    Key::Type(s) => {
                        let mut t = match text() {
                            NOT_KNOWN => None,
                            c => read_type(&map, c).ok(),
                        };
                        // A pointer to anything still has a size there.
                        if let (Spot::Stack(..), Some(t @ Type { ty: None, .. })) = (s, &mut t) {
                            t.ty = Some(Ty::U32);
                        }
                        to.say_type(s.clone(), f.said(t))
                    }
                    Key::Name(t) => to.say_name(t.clone(), f.said(name())),
                    Key::About(t) => to.say_about(t.clone(), f.said(Some(text().into()))),
                    Key::Takes(k) => to.say_takes(*k, f.said(Some(n() as usize))),
                    Key::Passes(a) => to.say_passes(*a, f.said(Some(n() as usize))),
                    Key::Size(s) => to.say_size(s, f.said(Some(n() as u32))),
                };
            }
        }
        self.wrong.sort();
        Ok((map, self.wrong))
    }
}

/// Lays out the structs, unions and enums the files speak of, over what
/// the decompilation has.
struct Layouts<'a> {
    d: &'a Doc,
    decomp: &'a SourceMap,
    /// The structs and unions, each with the keys of its parts.
    parts: BTreeMap<String, Vec<&'a Spot>>,
    enums: BTreeSet<String>,
    /// Facts that can't be so.
    bad: BTreeSet<Key>,
    wrong: Vec<String>,
}

/// Bytes, or the bits of some.
struct Span(u64, u64);

impl Span {
    fn of(f: &Field) -> Span {
        let at = 8 * u64::from(f.off);
        match f.bits {
            Some((lo, n)) => Span(at + u64::from(lo), at + u64::from(lo + n)),
            None => Span(at, at + 8 * u64::from(f.size)),
        }
    }
    fn meets(&self, o: &Span) -> bool {
        self.0 < o.1 && o.0 < self.1
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:#x} to {:#x}", self.0 / 8, self.1.div_ceil(8))
    }
}

impl<'a> Layouts<'a> {
    fn new(d: &'a Doc, decomp: &'a SourceMap) -> Layouts<'a> {
        let mut parts: BTreeMap<String, Vec<&Spot>> = BTreeMap::new();
        let mut enums = BTreeSet::new();
        for k in d.all.keys() {
            match k {
                Key::Type(s) | Key::Name(Thing::Spot(s)) => match s {
                    Spot::Field(t, _) | Spot::Bits(t, ..) | Spot::Member(t, _) => {
                        let p = parts.entry(t.clone()).or_default();
                        if matches!(k, Key::Type(_)) {
                            p.push(s);
                        }
                    }
                    Spot::Enum(e) => {
                        enums.insert(e.clone());
                    }
                    _ => {}
                },
                Key::Size(s) => {
                    parts.entry(s.clone()).or_default();
                }
                Key::Name(Thing::Value(e, _)) => {
                    enums.insert(e.clone());
                }
                _ => {}
            }
        }
        let (bad, wrong) = (BTreeSet::new(), vec![]);
        Layouts {
            d,
            decomp,
            parts,
            enums,
            bad,
            wrong,
        }
    }

    fn best(&self, k: &Key) -> Option<&'a Fact> {
        self.d.all.get(k)?.first()
    }

    /// A type's size; an error if nobody says it, or it holds itself.
    fn size(&self, c: &str, inside: &mut Vec<String>) -> Result<u32, String> {
        let c = plain(c);
        if c.contains("(*)") || c.ends_with('*') {
            return Ok(4);
        }
        if let Some(n) = callbacks(&c) {
            return (n.checked_mul(4).filter(|&n| i64::from(n) < MOST))
                .ok_or(format!("{c}: no array is that long"));
        }
        if let Some((e, dims)) = c.split_once('[') {
            let mut n = self.size(e, inside)?;
            for d in dims.split(['[', ']']).filter(|d| !d.trim().is_empty()) {
                n = number(d.trim())
                    .and_then(|d| n.checked_mul(d))
                    .filter(|&n| i64::from(n) < MOST)
                    .ok_or(format!("{c}: no array is that long"))?;
            }
            return Ok(n);
        }
        if self.enums.contains(&c)
            && let Some(f) = self.best(&Key::Type(Spot::Enum(c.clone())))
        {
            return self.size(f.is.as_str().unwrap_or_default(), inside);
        }
        if self.parts.contains_key(&c) {
            return Ok(self.lay(&c, inside)?.size);
        }
        let t = self
            .decomp
            .typed
            .of_c(&c)
            .map(|t| self.decomp.typed.size(&t));
        t.ok_or(format!("nobody says how big `{c}` is"))
    }

    /// A name for a field: the surest given, if it is one.
    fn name(&self, s: &Spot) -> Option<String> {
        let f = self.best(&Key::Name(Thing::Spot(s.clone())))?;
        let n = f.is.as_str().filter(|n| *n != UNKNOWN && f.sure >= SURE);
        n.map(String::from)
    }

    /// A struct's or union's layout, whether or not its parts fit.
    fn lay(&self, s: &str, inside: &mut Vec<String>) -> Result<TypeDef, String> {
        if inside.iter().any(|x| x == s) {
            return Err(format!("{s} holds itself"));
        }
        inside.push(s.to_string());
        let r = self.lay_out(s, inside);
        inside.pop();
        r
    }

    fn lay_out(&self, s: &str, inside: &mut Vec<String>) -> Result<TypeDef, String> {
        let old = self.decomp.types.get(s);
        let mut fields: Vec<Field> = Vec::new();
        for p in &self.parts[s] {
            let k = Key::Type((*p).clone());
            let Some(f) = self.best(&k).filter(|_| !self.bad.contains(&k)) else {
                continue;
            };
            // Only a person knows better than the decompilation.
            if f.is.as_str() == Some(NOT_KNOWN) || old.is_some() && f.by < By::Person {
                continue;
            }
            let c = plain(f.is.as_str().unwrap_or_default());
            let size = self
                .size(&c, inside)
                .map_err(|e| format!("{}: {e}", f.at))?;
            let (off, bits, or) = match p {
                Spot::Field(_, o) => (*o, None, format!("f{o:x}")),
                Spot::Bits(_, o, lo, n) => (*o, Some((*lo, *n)), format!("f{o:x}_{lo}")),
                Spot::Member(_, m) => (0, None, m.clone()),
                _ => continue,
            };
            let name = self.name(p).unwrap_or(or);
            fields.push(Field {
                name,
                off,
                size,
                ty: c,
                bits,
            });
        }
        let given = self.best(&Key::Size(s.into()));
        let given = given.filter(|f| old.is_none() || f.by == By::Person);
        let given = given.and_then(|f| u32::try_from(f.is.as_integer()?).ok());
        if let Some(old) = old {
            for f in &old.fields {
                if !fields.iter().any(|n| Span::of(n).meets(&Span::of(f))) {
                    let mut f = f.clone();
                    if f.bits.is_none()
                        && let Some(n) = self.name(&Spot::Field(s.into(), f.off))
                    {
                        f.name = n;
                    }
                    fields.push(f);
                }
            }
        }
        fields.sort_by_key(|f| (f.off, f.bits));
        // With no size said, up to the end of the last field known, as far
        // as its widest field aligns.
        let end = fields.iter().map(|f| f.off + f.size).max().unwrap_or(0);
        let wide = fields.iter().map(|f| match f.size % 4 {
            0 => 4,
            2 => 2,
            _ => 1,
        });
        let size = given
            .or(old.map(|o| o.size))
            .unwrap_or(end.next_multiple_of(wide.max().unwrap_or(1)));
        let kind = if s.starts_with("union ") {
            "union"
        } else {
            "struct"
        };
        let kind = kind.into();
        Ok(TypeDef { kind, size, fields })
    }

    /// Finds what can't be so in a struct: parts that lie over each other
    /// or past its end, or share a name. Those are left out.
    fn faults(&mut self, s: &str) {
        let parts = self.parts[s].clone();
        for p in &parts {
            let k = Key::Type((*p).clone());
            let Some(f) = self.best(&k) else { continue };
            let c = f.is.as_str().unwrap_or_default();
            if c == NOT_KNOWN {
                continue;
            }
            let fault = match self.size(c, &mut vec![s.to_string()]) {
                Err(e) => Some(e),
                Ok(size) => match p {
                    Spot::Bits(_, _, lo, n) if size > 4 || lo + n > 8 * size => {
                        Some(format!("{c} has no bits {lo} to {}", lo + n))
                    }
                    _ => None,
                },
            };
            if let Some(e) = fault {
                self.wrong.push(format!("{}: {e}", f.at));
                self.bad.insert(k);
            }
        }
        let Ok(l) = self.lay(s, &mut vec![]) else {
            return;
        };
        if s.starts_with("union ") {
            for p in &parts {
                let Spot::Member(_, m) = p else { continue };
                let f = l
                    .fields
                    .iter()
                    .find(|f| self.name(p).as_ref().unwrap_or(m) == &f.name);
                if let Some(f) = f.filter(|f| f.size > l.size) {
                    let (n, all) = (f.size, l.size);
                    let e = format!("{p}: {n:#x} bytes, more than the union's {all:#x}");
                    self.wrong.push(e);
                    self.bad.insert(Key::Type((*p).clone()));
                }
            }
            return;
        }
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for (i, f) in l.fields.iter().enumerate() {
            let p = match f.bits {
                None => Spot::Field(s.into(), f.off),
                Some((lo, n)) => Spot::Bits(s.into(), f.off, lo, n),
            };
            // `type` is printed `type_`.
            if !names.insert(f.name.trim_end_matches('_')) {
                let (k, n) = (Key::Name(Thing::Spot(p.clone())), &f.name);
                self.wrong.push(format!("{p}: another field is called {n}"));
                self.bad.insert(k);
            }
            let me = Span::of(f);
            let over = l.fields[..i].iter().find(|g| Span::of(g).meets(&me));
            let fault = match over {
                Some(g) => Some(format!("lies over the field at {}", Span::of(g))),
                None if me.1 > 8 * u64::from(l.size) => {
                    Some(format!("ends past the struct's {:#x} bytes", l.size))
                }
                None => None,
            };
            if let Some(e) = fault {
                self.wrong.push(format!("{p}: {me} {e}"));
                self.bad.insert(Key::Type(p));
            }
        }
    }

    /// The layouts as a layer of names file.
    fn text(&mut self, sha: &str) -> (String, Vec<String>) {
        for s in self.parts.keys().cloned().collect::<Vec<_>>() {
            self.faults(&s);
        }
        let q = |s: &str| format!("{s:?}");
        let mut t = format!("[map]\nrom_sha1 = \"{sha}\"\nformat = 1\n");
        for e in &self.enums {
            let Some(f) = self.best(&Key::Type(Spot::Enum(e.clone()))) else {
                if !self.decomp.types.contains_key(e) {
                    self.wrong.push(format!("{e}: has no `type`, so no size"));
                }
                continue;
            };
            if self.decomp.types.contains_key(e) && f.by < By::Person {
                continue;
            }
            let size = self.size(f.is.as_str().unwrap_or_default(), &mut vec![]);
            let size = size.unwrap_or(4);
            let _ = writeln!(t, "[types.{}]\nkind = \"enum\"\nsize = {size}", q(e));
        }
        for s in self.parts.keys() {
            let l = match self.lay(s, &mut vec![]) {
                Ok(l) => l,
                Err(e) => {
                    self.wrong.push(e);
                    continue;
                }
            };
            if l.size == 0 {
                continue;
            }
            let (kind, size) = (&l.kind, l.size);
            let _ = writeln!(
                t,
                "[types.{}]\nkind = \"{kind}\"\nsize = {size}\nfields = [",
                q(s)
            );
            for f in &l.fields {
                // A name that another field has: this one's place.
                let p = Key::Name(Thing::Spot(match f.bits {
                    None => Spot::Field(s.clone(), f.off),
                    Some((lo, n)) => Spot::Bits(s.clone(), f.off, lo, n),
                }));
                let name = match f.bits {
                    None if self.bad.contains(&p) => format!("f{:x}", f.off),
                    Some((lo, _)) if self.bad.contains(&p) => format!("f{:x}_{lo}", f.off),
                    _ => f.name.clone(),
                };
                // What reads names files has no arrays of function pointers.
                let ty = match callbacks(&f.ty) {
                    Some(n) => format!("void *[{n}]"),
                    None => f.ty.clone(),
                };
                let bits = (f.bits).map_or(String::new(), |(l, n)| format!(", bits = [{l}, {n}]"));
                let _ = writeln!(
                    t,
                    "  {{ name = {}, off = {}, size = {}, type = {}{bits} }},",
                    q(&name),
                    f.off,
                    f.size,
                    q(&ty)
                );
            }
            t.push_str("]\n");
        }
        (t, std::mem::take(&mut self.wrong))
    }
}

/// Whether Rust takes `n` as a name.
fn ident(n: &str) -> bool {
    n.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
        && n.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
        && n.chars().any(|c| c != '_')
}

/// `f_08001234`, `D_03001000`: what the print calls things nobody named.
fn stands_for_an_address(n: &str) -> bool {
    let hex = n.strip_prefix("f_").or_else(|| n.strip_prefix("D_"));
    hex.is_some_and(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// How many pointers to functions an array of them has: `void (*[8])(u8)`.
fn callbacks(c: &str) -> Option<u32> {
    let (n, args) = c.split_once("(*[")?.1.split_once("])(")?;
    number(n.trim()).filter(|_| args.ends_with(')'))
}

/// The one name of a number type that has several.
fn scalar(c: &str) -> &str {
    match c {
        "unsigned char" => "u8",
        "signed char" => "s8",
        "unsigned short" | "short unsigned int" => "u16",
        "short" | "short int" | "signed short" | "short signed int" => "s16",
        "unsigned" | "unsigned int" | "unsigned long" | "long unsigned int" => "u32",
        "int" | "signed" | "signed int" | "long" | "long int" | "long signed int" => "s32",
        c => c,
    }
}

/// A C type the one way it is written here: no qualifiers, `u8 **`, its
/// lengths decimal.
fn plain(c: &str) -> String {
    let words = c.split_whitespace();
    let words = words.filter(|w| !matches!(*w, "const" | "volatile" | "static" | "extern"));
    let c = words.collect::<Vec<_>>().join(" ").replace("*const", "*");
    let mut out = String::new();
    for (i, part) in c.split('[').enumerate() {
        match part.split_once(']') {
            Some((n, rest)) if i > 0 => {
                let n = number(n.trim()).map_or(n.to_string(), |n| n.to_string());
                let _ = write!(out, "[{n}]{rest}");
            }
            _ if i > 0 => {
                let _ = write!(out, "[{part}");
            }
            _ => out.push_str(part),
        }
    }
    // A function's arguments are as they are written.
    if out.contains('(') {
        return out;
    }
    let end = out.find(['*', '[']).unwrap_or(out.len());
    let (base, rest) = out.split_at(end);
    let rest: String = rest.split_whitespace().collect();
    let gap = if rest.starts_with('*') { " " } else { "" };
    format!("{}{gap}{rest}", scalar(base.trim()))
}

/// A C type as it is written, without a declarator's name: `u8`, `struct
/// Actor *`, `s16[4]`, `struct Actor (*)[8]`, `void (*)(u8)`, `void`.
pub fn read_type(map: &SourceMap, c: &str) -> Result<Type, String> {
    let c = plain(c);
    let types = &map.typed;
    let said = |ty| Type { c: c.clone(), ty };
    if c.is_empty() {
        return Err("no type".into());
    }
    if crate::proto::wide(&c) {
        return Ok(said(Some(Ty::Bytes(8))));
    }
    let to = c.trim_end_matches(['*', ' ']);
    if to == "void" {
        return Ok(said(None));
    }
    if let Some((e, n)) = c.split_once("(*)[") {
        let n = n.strip_suffix(']').and_then(|n| number(n.trim()));
        let (Some(e), Some(n)) = (types.of_c(e.trim()), n) else {
            return Err(format!("{c}: can't read this pointer to an array"));
        };
        return Ok(said(Some(Ty::Ptr(Box::new(Ty::Array(Box::new(e), n))))));
    }
    if let Some(n) = callbacks(&c) {
        return Ok(said(Some(Ty::Array(Box::new(Ty::U32), n))));
    }
    if c.contains("(*)(") {
        if c.ends_with(']') {
            return Err(format!("{c}: an array of these is `void (*[8])(u8)`"));
        }
        return Ok(said(Some(Ty::U32)));
    }
    // The type under the stars and brackets must be one somebody laid out,
    // or a pointer to it is only an address.
    let base = c.split(['*', '[']).next().unwrap_or("").trim();
    if base != "void" && types.of_c(base).is_none() {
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
