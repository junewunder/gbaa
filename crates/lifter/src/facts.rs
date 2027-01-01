//! What is known about a game beyond its machine code: names, types,
//! layouts, each with who says so.
//!
//! One store, one gate. The names files (a decompilation), the facts files
//! ([`file`], written by people and agents) and the rules
//! ([`crate::infer`]) all put what they know in through [`Facts::say`], and
//! everything else asks [`Facts::ty`] and [`Facts::name`]. So "a rule never
//! overrules a type that was given" is one `match`, here, and not a habit
//! each rule has to keep.

pub mod file;

use codegen::types::Ty;
use std::collections::BTreeMap;
use std::fmt;

/// Who says so, from the least trusted up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum By {
    /// A rule that isn't sure: how wide an access is.
    Width,
    /// One agent alone.
    Guess,
    /// Worked out from the code by a fixed rule.
    Rule,
    /// Agents who worked apart and agreed.
    Agents,
    /// The game's own decompilation.
    Decompilation,
    Person,
}

impl By {
    /// Whether someone gave it: no rule may touch it.
    pub fn given(self) -> bool {
        self > By::Rule
    }
    /// Whether it was written down, and not worked out by a rule: whoever
    /// wrote it hears when it isn't used.
    pub fn written(self) -> bool {
        !matches!(self, By::Width | By::Rule)
    }
    /// Whether it is from the facts files, which someone here can mend.
    pub fn of_ours(self) -> bool {
        self.written() && self != By::Decompilation
    }
}

impl fmt::Display for By {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            By::Width => "an access",
            By::Guess => "a guess",
            By::Rule => "a rule",
            By::Agents => "agents",
            By::Decompilation => "the decompilation",
            By::Person => "a person",
        })
    }
}

/// Where in the machine code a value was first put: what a local of a
/// function is known by, whatever the rules make of the function later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Origin {
    /// The instruction, or for a value that joins several the first of the
    /// block they join at.
    pub at: u32,
    pub join: bool,
    pub home: Home,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Home {
    Reg(u8),
    /// The stack word this far below the stack pointer the function was
    /// called with.
    Stack(u32),
}

/// `08002d60-r4`; `08002d60-join-s24` is what the ways into the block at
/// 08002d60 leave in the stack word 24 (decimal) below the frame's top.
impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "0x{:08x}-", self.at)?;
        if self.join {
            f.write_str("join-")?;
        }
        match self.home {
            Home::Reg(r) => write!(f, "r{r}"),
            Home::Stack(o) => write!(f, "s{o}"),
        }
    }
}

impl std::str::FromStr for Origin {
    type Err = String;
    fn from_str(s: &str) -> Result<Origin, String> {
        let bad = || format!("{s} isn't a local (0x08002d60-r4, 0x08002d60-join-r4)");
        let (at, rest) = s.split_once('-').ok_or_else(bad)?;
        let at = file::number(at).ok_or_else(bad)?;
        let (join, home) = match rest.strip_prefix("join-") {
            Some(h) => (true, h),
            None => (false, rest),
        };
        let n = |h: &str| h.parse::<u32>().map_err(|_| bad());
        let home = match home.split_at_checked(1).ok_or_else(bad)? {
            ("r", h) => Home::Reg(n(h)?.try_into().map_err(|_| bad())?),
            ("s", h) => Home::Stack(n(h)?),
            _ => return Err(bad()),
        };
        Ok(Origin { at, join, home })
    }
}

/// A function, by its address without the Thumb bit.
pub type Func = u32;

/// Something that has a type.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Spot {
    Param(Func, usize),
    /// What a function returns.
    Returns(Func),
    /// What it returns where argument `.1` is the constant `.2`: an
    /// allocator by its size, a table of objects by its index.
    Case(Func, usize, u32),
    Global(u32),
    /// A struct's field, by the struct's C name (`struct Actor`) and offset.
    Field(String, u32),
    Local(Func, Origin),
    /// An addressable local, by how far below the frame's top it starts.
    Stack(Func, u32),
    /// Bits of the integer at an offset: offset, lowest bit, width.
    Bits(String, u32, u32, u32),
    /// A union's member, by name: they all start at 0.
    Member(String, String),
    /// The integer an enum is stored as.
    Enum(String),
}

impl fmt::Display for Spot {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Spot::Param(k, n) => write!(f, "function 0x{k:08x} param.{n}"),
            Spot::Returns(k) => write!(f, "function 0x{k:08x} returns"),
            Spot::Case(k, n, c) => write!(f, "function 0x{k:08x} case.{n}.{c:#x}"),
            Spot::Global(a) => write!(f, "global 0x{a:08x}"),
            Spot::Field(s, o) => write!(f, "{s} field.{o:#x}"),
            Spot::Local(k, o) => write!(f, "function 0x{k:08x} local.{o}"),
            Spot::Stack(k, o) => write!(f, "function 0x{k:08x} stack.{o:#x}"),
            Spot::Bits(s, o, lo, n) => write!(f, "{s} field.{o:#x}-{lo}-{n}"),
            Spot::Member(s, m) => write!(f, "{s} member.{m}"),
            Spot::Enum(s) => write!(f, "{s}"),
        }
    }
}

/// A C type: how it is written, and how it is laid out where that is known
/// (`void *` and a pointer to a struct nobody described are not).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    pub c: String,
    pub ty: Option<Ty>,
}

impl Type {
    pub fn is_void(&self) -> bool {
        self.c == "void"
    }
    /// What it points at, if it is a pointer to something laid out.
    pub fn to(&self) -> Option<&Ty> {
        match &self.ty {
            Some(Ty::Ptr(t)) => Some(t),
            _ => None,
        }
    }
    /// How many arguments a function it points at takes.
    pub fn takes(&self) -> Option<usize> {
        let a = self.c.split_once("(*)(")?.1.strip_suffix(')')?.trim();
        if a == "void" {
            return Some(0);
        }
        let mut depth = 0;
        let mut n = 1;
        for c in a.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => n += 1,
                _ => {}
            }
        }
        (!a.is_empty()).then_some(n)
    }
}

/// What someone says something is; `None`: they looked, and the code
/// doesn't show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said<T = Type> {
    pub is: Option<T>,
    pub by: By,
    /// 0 to 100.
    pub sure: u8,
    pub why: String,
}

/// Something one source says that another, as trusted or more, doesn't.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Clash {
    pub about: String,
    pub kept: String,
    pub kept_by: By,
    pub other: String,
    pub other_by: By,
    /// Why the other says so.
    pub why: String,
}

impl fmt::Display for Clash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "{}: {} ({}), but {} says {}",
            self.about, self.kept, self.kept_by, self.other_by, self.other
        )?;
        if !self.why.is_empty() {
            write!(f, ": {}", self.why)?;
        }
        Ok(())
    }
}

/// What came of saying something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    New,
    /// It was known.
    Known,
    /// Someone trusted as much or more says otherwise; that stays.
    Refused,
}

/// Something with a name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Thing {
    Func(Func),
    /// The source file a function belongs in.
    Module(Func),
    Spot(Spot),
    /// A struct, union or enum, by the name its uses give it.
    Type(String),
    /// A value of an enum.
    Value(String, u32),
}

impl Thing {
    /// Whether its name is seen all over the game.
    fn wide(&self) -> bool {
        use Thing::*;
        matches!(
            self,
            Func(_) | Spot(self::Spot::Global(_)) | Type(_) | Value(..)
        )
    }
}

impl fmt::Display for Thing {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Thing::Func(k) => write!(f, "function 0x{k:08x}"),
            Thing::Module(k) => write!(f, "function 0x{k:08x} module"),
            Thing::Spot(s) => write!(f, "{s}"),
            Thing::Type(s) => write!(f, "{s}"),
            Thing::Value(s, v) => write!(f, "{s} value.{v}"),
        }
    }
}

/// Below this a name is a remark beside the code, not a name in it.
pub const SURE: u8 = 60;

type Shelf<K, T> = BTreeMap<K, Said<T>>;
type Clashes = BTreeMap<(String, By, String), Clash>;

/// Everything said of a game, each kind on its shelf. [`put`] is the one
/// way onto any of them.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    types: Shelf<Spot, Type>,
    names: Shelf<Thing, String>,
    /// A sentence on what something is for.
    about: Shelf<Thing, String>,
    /// How many arguments a function takes, where someone gave it.
    takes: Shelf<Func, usize>,
    /// How many the call through a pointer at this address passes.
    passes: Shelf<u32, usize>,
    /// The sizes of structs and unions.
    sizes: Shelf<String, u32>,
    clashes: Clashes,
}

/// Whoever is trusted more is kept. Of two trusted alike the first is, and
/// what the other says is listed. Two who agree are as sure as the surer.
fn put<K: Ord, T: PartialEq>(
    shelf: &mut Shelf<K, T>,
    clashes: &mut Clashes,
    (at, about): (K, String),
    new: Said<T>,
    show: impl Fn(&T) -> String,
) -> Heard {
    let Some(old) = shelf.get_mut(&at) else {
        shelf.insert(at, new);
        return Heard::New;
    };
    if old.is == new.is {
        if (new.by, new.sure) > (old.by, old.sure) {
            *old = new;
        }
        return Heard::Known;
    }
    let (heard, lost) = if new.by > old.by {
        (Heard::New, std::mem::replace(old, new))
    } else {
        (Heard::Refused, new)
    };
    // Two rules that see different things leave it open; that is no news
    // to anyone.
    if old.by.written() || lost.by.written() {
        let text = |s: &Said<T>| s.is.as_ref().map_or("not known".into(), &show);
        let c = Clash {
            about,
            kept: text(old),
            kept_by: old.by,
            other: text(&lost),
            other_by: lost.by,
            why: lost.why,
        };
        clashes.insert((c.about.clone(), c.other_by, c.other.clone()), c);
    }
    heard
}

impl Facts {
    /// A type. What a rule says it says like this.
    pub fn say(&mut self, at: Spot, is: Option<Type>, by: By, why: &str) -> Heard {
        let why = why.to_string();
        let said = Said {
            is,
            by,
            sure: 100,
            why,
        };
        self.say_type(at, said)
    }
    pub fn say_type(&mut self, at: Spot, said: Said) -> Heard {
        let key = (at.clone(), format!("{at} type"));
        put(&mut self.types, &mut self.clashes, key, said, |t| {
            t.c.clone()
        })
    }
    pub fn say_name(&mut self, at: Thing, said: Said<String>) -> Heard {
        let key = (at.clone(), format!("{at} name"));
        put(&mut self.names, &mut self.clashes, key, said, String::clone)
    }
    pub fn say_about(&mut self, at: Thing, said: Said<String>) -> Heard {
        let key = (at.clone(), format!("{at} about"));
        put(&mut self.about, &mut self.clashes, key, said, String::clone)
    }
    pub fn say_takes(&mut self, at: Func, said: Said<usize>) -> Heard {
        let key = (at, format!("function 0x{at:08x} takes"));
        put(
            &mut self.takes,
            &mut self.clashes,
            key,
            said,
            usize::to_string,
        )
    }
    pub fn say_passes(&mut self, at: u32, said: Said<usize>) -> Heard {
        let key = (at, format!("call.0x{at:08x} passes"));
        put(
            &mut self.passes,
            &mut self.clashes,
            key,
            said,
            usize::to_string,
        )
    }
    pub fn say_size(&mut self, at: &str, said: Said<u32>) -> Heard {
        let key = (at.to_string(), format!("{at} size"));
        put(&mut self.sizes, &mut self.clashes, key, said, |n| {
            format!("{n:#x}")
        })
    }

    /// The type of something, if anyone says.
    pub fn ty(&self, at: &Spot) -> Option<&Type> {
        self.types.get(at)?.is.as_ref()
    }

    pub fn said(&self, at: &Spot) -> Option<&Said> {
        self.types.get(at)
    }

    /// Whether someone has settled it, if only as not known: nothing to
    /// ask about, and nothing for a rule to fill.
    pub fn settled(&self, at: &Spot) -> bool {
        self.types.get(at).is_some_and(|s| s.by.given())
    }

    pub fn types(&self) -> impl Iterator<Item = (&Spot, &Said)> {
        self.types.iter()
    }

    /// The last global with a type at or before `a`.
    pub fn global_under(&self, a: u32) -> Option<(u32, &Type)> {
        let at = self.types.range(Spot::Global(0)..=Spot::Global(a));
        at.rev().find_map(|(s, t)| match s {
            Spot::Global(g) => Some((*g, t.is.as_ref()?)),
            _ => None,
        })
    }

    /// The types given for a function's locals.
    pub fn locals(&self, k: Func) -> impl Iterator<Item = (Origin, &Type)> {
        (self.said_locals(k)).filter_map(|(o, t)| Some((o, t.is.as_ref()?)))
    }

    /// Those nobody knows the type of, as someone says.
    pub fn unknown_locals(&self, k: Func) -> impl Iterator<Item = Origin> {
        (self.said_locals(k)).filter_map(|(o, t)| t.is.is_none().then_some(o))
    }

    fn said_locals(&self, k: Func) -> impl Iterator<Item = (Origin, &Said<Type>)> {
        let zero = Origin {
            at: 0,
            join: false,
            home: Home::Reg(0),
        };
        let all = (self.types).range(Spot::Local(k, zero)..Spot::Local(k + 1, zero));
        all.filter_map(|(s, t)| match s {
            Spot::Local(_, o) => Some((*o, t)),
            _ => None,
        })
    }

    /// The cases known for a function's result, as (argument, value, type).
    pub fn cases(&self, k: Func) -> impl Iterator<Item = (usize, u32, &Type)> {
        self.types
            .range(Spot::Case(k, 0, 0)..=Spot::Case(k, usize::MAX, u32::MAX))
            .filter_map(|(s, t)| match s {
                Spot::Case(_, n, c) => Some((*n, *c, t.is.as_ref()?)),
                _ => None,
            })
    }

    /// The sizes given for a function's addressable locals.
    pub fn stack(&self, k: Func) -> impl Iterator<Item = (u32, &Type)> {
        self.types
            .range(Spot::Stack(k, 0)..=Spot::Stack(k, u32::MAX))
            .filter_map(|(s, t)| match s {
                Spot::Stack(_, o) => Some((*o, t.is.as_ref()?)),
                _ => None,
            })
    }

    /// How many arguments a function takes, if someone said.
    pub fn takes(&self, k: Func) -> Option<usize> {
        self.takes.get(&k)?.is
    }

    /// Who says so.
    pub fn takes_by(&self, k: Func) -> Option<By> {
        Some(self.takes.get(&k)?.by)
    }

    /// How many the call through a pointer at `at` passes, if someone said.
    /// A Thumb `bl` is two halves and makes its call in the second; a
    /// disassembly shows the first.
    pub fn passes(&self, at: u32) -> Option<usize> {
        self.passing(at)?.is
    }

    /// Who says so.
    pub fn passes_by(&self, at: u32) -> Option<By> {
        Some(self.passing(at)?.by)
    }

    fn passing(&self, at: u32) -> Option<&Said<usize>> {
        let n = self.passes.get(&at);
        n.or_else(|| self.passes.get(&(at - 2)))
    }

    /// The functions whose count of arguments someone here wrote.
    pub fn counted(&self) -> impl Iterator<Item = Func> {
        let ours = self.takes.iter().filter(|t| t.1.by.of_ours());
        ours.map(|t| *t.0)
    }

    /// The calls whose count someone gave.
    pub fn calls(&self) -> impl Iterator<Item = u32> {
        self.passes.keys().copied()
    }

    /// Its name, if someone is sure enough of one.
    pub fn name(&self, at: &Thing) -> Option<&str> {
        let n = self.names.get(at).filter(|n| n.sure >= SURE)?;
        n.is.as_deref()
    }

    /// A name nobody is sure enough of, for a remark.
    pub fn maybe(&self, at: &Thing) -> Option<&str> {
        let n = self.names.get(at).filter(|n| n.sure < SURE)?;
        n.is.as_deref()
    }

    pub fn said_name(&self, at: &Thing) -> Option<&Said<String>> {
        self.names.get(at)
    }

    /// Gives no two things of the game one name: of two the less trusted
    /// gets its place added. What was written of them is told. Types are
    /// apart, as in Rust; `tags` are those nobody renamed.
    pub fn one_name_each(&mut self, tags: impl Iterator<Item = String>) -> Vec<String> {
        let mut seen: BTreeMap<(bool, String), Thing> = BTreeMap::new();
        for t in tags {
            let (_, tag) = t.split_once(' ').unwrap_or(("", &t));
            let tag = tag.to_string();
            let at = Thing::Type(t);
            if self.name(&at).is_none_or(|n| n == tag) {
                seen.insert((true, tag), at);
            }
        }
        let mut all: Vec<(By, u8, Thing, String)> = (self.names.iter())
            .filter(|(t, n)| n.sure >= SURE && t.wide())
            .filter_map(|(t, n)| Some((n.by, n.sure, t.clone(), n.is.clone()?)))
            .collect();
        all.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)).then(a.2.cmp(&b.2)));
        let mut out = vec![];
        for (by, _, at, name) in all {
            let ty = matches!(at, Thing::Type(_));
            let free = |n: &String| seen.get(&(ty, n.clone())).is_none_or(|t| *t == at);
            let new = if free(&name) {
                name
            } else {
                // A library's own name twice is nobody's mistake.
                if by != By::Decompilation {
                    let other = &seen[&(ty, name.clone())];
                    out.push(format!("{at} name: {other} is called {name} too"));
                }
                let place = match &at {
                    Thing::Func(a) | Thing::Spot(Spot::Global(a)) => format!("{a:08x}"),
                    Thing::Value(_, v) => v.to_string(),
                    _ => "2".into(),
                };
                let first = format!("{name}_{place}");
                let more = (2..).map(|i| format!("{first}_{i}"));
                let mut tries = std::iter::once(first.clone()).chain(more);
                let new = tries.find(free).unwrap();
                self.names.get_mut(&at).unwrap().is = Some(new.clone());
                new
            };
            seen.insert((ty, new), at);
        }
        out
    }

    pub fn names(&self) -> impl Iterator<Item = (&Thing, &Said<String>)> {
        self.names.iter()
    }

    /// What something is for, in a sentence.
    pub fn about(&self, at: &Thing) -> Option<&str> {
        self.about.get(at)?.is.as_deref()
    }

    /// The structs and unions someone wrote a size of.
    pub fn sized(&self) -> impl Iterator<Item = &str> {
        let some = self.sizes.iter().filter(|s| s.1.by.of_ours());
        some.map(|s| s.0.as_str())
    }

    /// What someone wrote a sentence on.
    pub fn abouts(&self) -> impl Iterator<Item = &Thing> {
        self.about.keys()
    }

    /// Where what was given and what something else says don't agree.
    pub fn clashes(&self) -> impl Iterator<Item = &Clash> {
        self.clashes.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(c: &str, ty: Ty) -> Option<Type> {
        Some(Type {
            c: c.into(),
            ty: Some(ty),
        })
    }
    fn spots() -> Vec<Spot> {
        let at = "0x08000010-join-r4".parse().unwrap();
        vec![
            Spot::Param(8, 0),
            Spot::Returns(8),
            Spot::Case(8, 1, 5),
            Spot::Global(0x0200_0000),
            Spot::Field("struct A".into(), 4),
            Spot::Local(8, at),
            Spot::Stack(8, 0x18),
            Spot::Bits("struct A".into(), 4, 3, 2),
            Spot::Member("union U".into(), "x".into()),
            Spot::Enum("enum E".into()),
        ]
    }

    /// The failure that asked for this module: three agents rightly called
    /// a counter `u32`, and a rule made it a pointer because 10 is added.
    #[test]
    fn a_rule_never_replaces_what_was_given() {
        let ptr = || t("u8 *", Ty::Ptr(Box::new(Ty::U8)));
        for by in [By::Agents, By::Decompilation, By::Person] {
            for s in spots() {
                for given in [t("u32", Ty::U32), None] {
                    let mut f = Facts::default();
                    f.say(s.clone(), given.clone(), by, "");
                    for rule in [By::Rule, By::Width] {
                        assert_eq!(f.say(s.clone(), ptr(), rule, "10 is added"), Heard::Refused);
                    }
                    assert_eq!(f.said(&s).unwrap().is, given);
                    assert_eq!(f.said(&s).unwrap().by, by);
                    assert_eq!(f.clashes().count(), 2, "{s}");
                }
            }
        }
    }

    #[test]
    fn what_is_given_replaces_a_rule_whichever_came_first() {
        for s in spots() {
            let mut f = Facts::default();
            f.say(s.clone(), t("u8", Ty::U8), By::Rule, "");
            assert_eq!(
                f.say(s.clone(), t("s8", Ty::I8), By::Agents, ""),
                Heard::New
            );
            assert_eq!(f.ty(&s).unwrap().c, "s8");
            assert_eq!(f.clashes().count(), 1);
            // A lone agent is told that a rule sees something else.
            let mut f = Facts::default();
            f.say(s.clone(), t("u8", Ty::U8), By::Width, "");
            f.say(s.clone(), t("u32", Ty::U32), By::Guess, "");
            assert_eq!(f.ty(&s).unwrap().c, "u32");
            f.say(s.clone(), t("s8", Ty::I8), By::Rule, "");
            assert_eq!(f.ty(&s).unwrap().c, "s8");
            assert_eq!(f.clashes().count(), 2);
        }
    }

    fn name(n: Option<&str>, by: By, sure: u8) -> Said<String> {
        let (is, why) = (n.map(String::from), String::new());
        Said { is, by, sure, why }
    }

    #[test]
    fn a_name_below_the_bar_is_a_remark() {
        let mut f = Facts::default();
        let at = || Thing::Func(8);
        f.say_name(at(), name(Some("jump"), By::Agents, 59));
        assert_eq!((f.name(&at()), f.maybe(&at())), (None, Some("jump")));
        // Someone who agrees and is surer makes it a name.
        f.say_name(at(), name(Some("jump"), By::Agents, 70));
        assert_eq!(f.name(&at()), Some("jump"));
        f.say_name(at(), name(Some("leap"), By::Person, 100));
        f.say_name(at(), name(Some("hop"), By::Agents, 100));
        assert_eq!(f.name(&at()), Some("leap"));
    }

    #[test]
    fn no_two_things_of_the_game_have_one_name() {
        let mut f = Facts::default();
        let global = |a| Thing::Spot(Spot::Global(a));
        let value = |v| Thing::Value("enum E".into(), v);
        let ty = |s: &str| Thing::Type(format!("struct {s}"));
        f.say_name(Thing::Func(8), name(Some("state"), By::Guess, 90));
        f.say_name(global(0x0300_0000), name(Some("state"), By::Agents, 90));
        f.say_name(global(0x0300_0004), name(Some("state"), By::Agents, 80));
        f.say_name(value(0), name(Some("GO"), By::Agents, 90));
        f.say_name(value(1), name(Some("GO"), By::Agents, 90));
        // A remark takes no name from anyone, and types are apart.
        f.say_name(value(2), name(Some("GO"), By::Agents, 50));
        f.say_name(ty("S_1"), name(Some("state"), By::Agents, 90));
        f.say_name(ty("S_2"), name(Some("Actor"), By::Agents, 90));
        let tags = ["struct Actor", "struct S_1"].map(String::from);
        assert_eq!(f.one_name_each(tags.into_iter()).len(), 4);
        let n = |t: &Thing| f.name(t).unwrap().to_string();
        assert_eq!(n(&global(0x0300_0000)), "state");
        assert_eq!(n(&global(0x0300_0004)), "state_03000004");
        assert_eq!(n(&Thing::Func(8)), "state_00000008");
        assert_eq!((n(&value(0)), n(&value(1))), ("GO".into(), "GO_1".into()));
        assert_eq!(
            (n(&ty("S_1")), n(&ty("S_2"))),
            ("state".into(), "Actor_2".into())
        );
    }

    /// Names, remarks and counts go the way types do: given stays, an
    /// "unknown" too, and who agrees raises the trust.
    #[test]
    fn every_kind_of_fact_is_kept_from_a_rule() {
        let mut f = Facts::default();
        let n = |is, by| Said {
            is,
            by,
            sure: 90,
            why: String::new(),
        };
        let t = |s: Option<&str>, by| name(s, by, 90);
        for is in [Some("x"), None] {
            let at = || Thing::Value("enum E".into(), is.is_some() as u32);
            f.say_name(at(), t(is, By::Agents));
            f.say_about(at(), t(is, By::Agents));
            for by in [By::Rule, By::Guess] {
                assert_eq!(f.say_name(at(), t(Some("y"), by)), Heard::Refused);
                assert_eq!(f.say_about(at(), t(Some("y"), by)), Heard::Refused);
            }
            assert_eq!((f.name(&at()), f.about(&at())), (is, is));
        }
        f.say_takes(8, n(Some(2), By::Guess));
        assert_eq!(f.say_takes(8, n(Some(2), By::Agents)), Heard::Known);
        assert_eq!(f.say_takes(8, n(Some(3), By::Rule)), Heard::Refused);
        f.say_passes(8, n(Some(1), By::Person));
        assert_eq!(f.say_passes(8, n(Some(4), By::Rule)), Heard::Refused);
        assert_eq!((f.takes(8), f.passes(8)), (Some(2), Some(1)));
        let size = |is, by| Said {
            is: Some(is),
            by,
            sure: 90,
            why: String::new(),
        };
        f.say_size("struct A", size(8, By::Agents));
        assert_eq!(f.say_size("struct A", size(12, By::Rule)), Heard::Refused);
    }

    #[test]
    fn origins_read_back() {
        for s in [
            "0x08002d60-r4",
            "0x08002d60-join-r11",
            "0x08002d60-join-s24",
        ] {
            assert_eq!(s.parse::<Origin>().unwrap().to_string(), s);
        }
        assert!("0x08002d60".parse::<Origin>().is_err());
        assert!("0x08002d60-é".parse::<Origin>().is_err());
    }

    #[test]
    fn a_function_pointers_arguments_are_counted() {
        let n = |c: &str| {
            Type {
                c: c.into(),
                ty: None,
            }
            .takes()
        };
        assert_eq!(n("void (*)(void)"), Some(0));
        assert_eq!(n("u8 (*)(u8, void (*)(u8, u8))"), Some(2));
        assert_eq!(n("void (*)()"), None);
        assert_eq!(n("u8 *"), None);
    }
}
